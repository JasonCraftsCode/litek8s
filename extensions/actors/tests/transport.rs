//! Real loopback TLS with disposable trust roots. No ambient proxies, cluster
//! credentials or system CA roots are used.
use std::{
    collections::HashMap,
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, ensure};
use litek8s_actors::api::{self, Caller};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair,
};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{net::TcpListener, task::JoinHandle};

const ORIGIN: &str = "https://agent.example";
const ACCEPT: &str = "application/json, text/event-stream";

fn authority() -> Result<(Certificate, Issuer<'static, KeyPair>)> {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate()?;
    Ok((params.self_signed(&key)?, Issuer::new(params, key)))
}

fn leaf(issuer: &Issuer<'_, KeyPair>, server: bool) -> Result<(Certificate, KeyPair)> {
    // Deliberately identical subject names. Only the pinned leaf identifies a user.
    let mut params = CertificateParams::new(vec!["127.0.0.1".into()])?;
    params.extended_key_usages.push(if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    });
    let key = KeyPair::generate()?;
    Ok((params.signed_by(&key, issuer)?, key))
}

struct Site {
    files: tempfile::TempDir,
    base: String,
    clients: HashMap<&'static str, Client>,
    server: JoinHandle<Result<()>>,
    calls: Arc<AtomicUsize>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Site {
    async fn start(purpose: &str) -> Result<Self> {
        Self::with_handler(purpose, |caller, method, path, body| {
            ensure!(body["fail"] != true, "private diagnostic containing credentials");
            let call = json!({
                "tenant":caller.tenant, "subject":caller.subject, "role":caller.role, "fresh":caller.fresh,
                "method":method,"path":path,"body":body,
            });
            Ok((if path == "/v1alpha1/operations" {202} else {200}, call))
        }).await
    }

    async fn with_handler(
        purpose: &str,
        handler: impl Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::with_profile(purpose, None, handler).await
    }

    async fn with_profile(
        purpose: &str,
        profile: Option<&str>,
        handler: impl Fn(Caller, &str, &str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
    ) -> Result<Self> {
        let files = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (ca, issuer) = authority()?;
        let (_, cluster) = authority()?;
        let (server, key) = leaf(&issuer, true)?;
        fs::write(files.path().join("ca.pem"), ca.pem())?;
        fs::write(files.path().join("server.pem"), server.pem())?;
        fs::write(files.path().join("key.pem"), key.serialize_pem())?;
        let config = files.path().join("transport.json");
        let mut identities = Vec::new();
        let mut clients = HashMap::new();
        let client = || -> Result<_> {
            Ok(Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .https_only(true)
                .tls_certs_only([reqwest::Certificate::from_der(ca.der())?]))
        };
        clients.insert("anonymous", client()?.build()?);
        for (who, role) in [
            ("ana", "requester"),
            ("lee", "reviewer"),
            ("stale", "reviewer"),
            ("mira", "owner"),
            ("other", "owner"),
            ("ops", "operator"),
            ("unassigned", "human"),
            ("runner", "runner"),
            ("connector", "connector"),
            ("gateway", "gateway"),
            ("recovery", "recovery"),
            ("unmapped", "requester"),
            ("cluster", "operator"),
        ] {
            let (cert, key) = leaf(if who == "cluster" { &cluster } else { &issuer }, false)?;
            let pem = cert.pem() + &key.serialize_pem();
            if profile.is_some() && who == "ops" {
                fs::write(files.path().join("ops.pem"), &pem)?;
            }
            clients.insert(
                who,
                client()?
                    .identity(reqwest::Identity::from_pem(pem.as_bytes())?)
                    .build()?,
            );
            if who == "unmapped" {
                continue;
            }
            let mut mapping = json!({
                "sha256":hex::encode(Sha256::digest(cert.der())),
                "tenant":if who == "other" { "other-shop" } else { "shop-8" },
                "subject":if who == "other" { "user/mira".into() } else { format!("user/{who}") },
                "role":role
            });
            if matches!(who, "lee" | "mira" | "ops" | "ana") {
                mapping["verifiedAt"] = SystemTime::now()
                    .duration_since(UNIX_EPOCH)?
                    .as_secs()
                    .into();
            }
            identities.push(mapping);
        }
        let mut settings = json!({
            "purpose":purpose, "listen":addr, "serverCert":"server.pem","serverKey":"key.pem",
            "clientCa":"ca.pem","allowedHosts":[addr.to_string()],"allowedOrigins":[],
            "identities":identities
        });
        if let Some(profile) = profile {
            settings["tlsProfile"] = json!(profile);
        }
        if purpose == "management" {
            settings["enrollmentDb"] = "enrollment.sqlite".into();
            settings["allowedOrigins"] = json!([ORIGIN]);
        }
        fs::write(&config, serde_json::to_vec(&settings)?)?;
        let calls = Arc::new(AtomicUsize::new(0));
        let record = calls.clone();
        let server = tokio::spawn(async move {
            api::serve_on(
                listener,
                &config,
                move |caller: Caller, method, path, body| {
                    let reply = handler(caller, method, path, body)?;
                    record.fetch_add(1, Ordering::Relaxed);
                    Ok(reply)
                },
            )
            .await
        });
        Ok(Self {
            files,
            base: format!("https://{addr}"),
            clients,
            server,
            calls,
        })
    }

    fn post(&self, who: &str, path: &str) -> RequestBuilder {
        self.clients[who].post(format!("{}/v1alpha1/{path}", self.base))
    }

    fn get(&self, who: &str, path: &str) -> RequestBuilder {
        self.clients[who].get(format!("{}/v1alpha1/{path}", self.base))
    }

    fn mcp(&self, who: &str) -> RequestBuilder {
        self.clients[who]
            .post(format!("{}/mcp", self.base))
            .header("accept", ACCEPT)
            .header("mcp-protocol-version", "2025-06-18")
    }

    fn modern(&self, who: &str, method: &str, mut params: Value, version: &str) -> RequestBuilder {
        let mut request = self.clients[who]
            .post(format!("{}/mcp", self.base))
            .header("origin", ORIGIN)
            .header("accept", ACCEPT)
            .header("mcp-protocol-version", version)
            .header("mcp-method", method);
        if let Some(name) = params["name"].as_str() {
            request = request.header("mcp-name", name);
        }
        params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":version,
            "io.modelcontextprotocol/clientInfo":{"name":"user/lee","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":{}});
        request.json(&json!({"jsonrpc":"2.0","id":"mc","method":method,"params":params}))
    }

    async fn rpc(&self, who: &str, method: &str, params: Value) -> Result<Value> {
        let result = self
            .mcp(who)
            .header("origin", ORIGIN)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()
            .await?
            .error_for_status()?;
        assert!(result.headers().get("mcp-session-id").is_none());
        assert_eq!(result.headers()["cache-control"], "no-store");
        Ok(result.json().await?)
    }

    async fn invitation(&self) -> Result<Value> {
        let res = self
            .post("ops", "invitations")
            .json(&json!({"subject":"user/mira"}))
            .send()
            .await?
            .error_for_status()?;
        let body: Value = res.json().await?;
        assert_eq!(body["token"].as_str().unwrap().len(), 64);
        Ok(json!({"token":body["token"]}))
    }

    async fn activate(&self) -> Result<()> {
        let token = self.invitation().await?;
        self.post("mira", "invitations/accept")
            .json(&token)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}

#[tokio::test]
async fn certificate_and_single_use_enrollment_are_independent() -> Result<()> {
    let site = Site::start("management").await?;
    for who in ["anonymous", "cluster"] {
        // Even an explicitly pinned leaf from the cluster CA must fail TLS.
        assert!(site.get(who, "integrations").send().await.is_err());
        assert!(
            site.mcp(who)
                .header("origin", ORIGIN)
                .json(&json!({}))
                .send()
                .await
                .is_err()
        );
    }
    for who in ["unmapped", "unassigned", "ana", "mira"] {
        assert_eq!(site.get(who, "requests").send().await?.status(), 403);
        assert_eq!(
            site.mcp(who)
                .header("origin", ORIGIN)
                .json(&json!({}))
                .send()
                .await?
                .status(),
            403
        );
    }
    let token = site.invitation().await?;
    for who in ["ops", "other", "ana", "connector"] {
        assert_eq!(
            site.post(who, "invitations/accept")
                .json(&token)
                .send()
                .await?
                .status(),
            403
        );
    }
    let accept = || site.post("mira", "invitations/accept").json(&token).send();
    let (a, b) = tokio::try_join!(accept(), accept())?;
    let mut codes = [a.status().as_u16(), b.status().as_u16()];
    codes.sort();
    assert_eq!(codes, [200, 403]);
    assert_eq!(accept().await?.status(), 403);
    assert_eq!(site.get("other", "requests").send().await?.status(), 403);
    assert_eq!(
        site.get("unassigned", "requests").send().await?.status(),
        403
    );
    assert_eq!(site.calls.load(Ordering::Relaxed), 0);
    assert_eq!(site.get("ana", "requests").send().await?.status(), 200);
    assert_eq!(
        site.post("mira", "ownership/support/accept")
            .json(&json!({}))
            .send()
            .await?
            .status(),
        200
    );
    Ok(())
}

const MODERN: &str = "2026-07-28";

#[tokio::test]
async fn sessionless_mcp_checks_each_request_version_method_and_tool() -> Result<()> {
    let site = Site::start("management").await?;
    site.activate().await?;
    let discover = site
        .modern("ana", "server/discover", json!({}), MODERN)
        .send()
        .await?
        .error_for_status()?;
    assert!(discover.headers().get("mcp-session-id").is_none());
    let value = discover.json::<Value>().await?;
    assert_eq!(value["result"]["resultType"], "complete");
    assert_eq!(value["result"]["supportedVersions"][0], MODERN);
    let reviewer = site
        .modern("lee", "tools/list", json!({}), MODERN)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(reviewer["result"]["tools"].as_array().unwrap().len(), 2);
    let args = json!({"name":"request_get","arguments":{"id":"q1"}});
    for (request, status, code) in [
        (
            site.modern("ana", "runner/approve", json!({}), MODERN),
            404,
            -32601,
        ),
        (
            site.modern("ana", "tools/list", json!({}), "2099-01-01"),
            400,
            -32022,
        ),
        (
            site.modern("ana", "tools/call", args.clone(), MODERN)
                .header("mcp-name", "other"),
            400,
            -32020,
        ),
        (
            site.modern("ana", "tools/list", json!({}), MODERN)
                .header("mcp-method", "tools/call"),
            400,
            -32020,
        ),
        (
            site.modern("ana", "tools/list", json!({}), "2025-06-18"),
            400,
            -32020,
        ),
        (
            site.modern(
                "ana",
                "tools/call",
                json!({"name":"claim","arguments":{}}),
                MODERN,
            ),
            400,
            -32602,
        ),
        (
            site.modern(
                "lee",
                "tools/call",
                json!({"name":"operation_propose","arguments":{}}),
                MODERN,
            ),
            400,
            -32602,
        ),
        (
            site.modern(
                "ana",
                "tools/call",
                json!({"name":"request_get","task":{},"arguments":{"id":"q1"}}),
                MODERN,
            ),
            400,
            -32602,
        ),
    ] {
        let reply = request.send().await?;
        assert_eq!(reply.status(), status);
        assert_eq!(reply.json::<Value>().await?["error"]["code"], code);
    }
    Ok(())
}

#[tokio::test]
async fn streamable_http_and_api_call_the_same_scoped_handler() -> Result<()> {
    let site = Site::start("management").await?;
    site.activate().await?;
    let init = site.rpc("ana","initialize", json!({
        "protocolVersion":"2025-06-18", "capabilities":{}, "clientInfo":{"name":"test","version":"1"}
    })).await?;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let ready = site
        .mcp("ana")
        .header("origin", ORIGIN)
        .json(&json!({
            "jsonrpc":"2.0", "method":"notifications/initialized"
        }))
        .send()
        .await?;
    assert_eq!(ready.status(), 202);
    let catalog = site.rpc("ana", "tools/list", json!({})).await?;
    assert_eq!(
        catalog["result"]["tools"][0]["inputSchema"]["oneOf"][1]["properties"]["profile"]["enum"],
        json!(["action", "review", "test", "plugin"])
    );
    let review = &catalog["result"]["tools"][0]["inputSchema"]["oneOf"][2]["properties"];
    assert_eq!(
        review["harness"]["enum"],
        json!(["rig@1", "pi@1", "goose-managed@1"])
    );
    assert_eq!(
        review["tools"]["items"]["enum"],
        json!(["read_file", "propose_patch", "request_test", "load_skill"])
    );
    assert_eq!(review["skills"]["maxItems"], 8);
    assert_eq!(review["skills"]["uniqueItems"], true);
    let names = |catalog: Value| {
        catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(catalog),
        [
            "access_preview",
            "operation_propose",
            "request_get",
            "operation_get"
        ]
    );
    assert_eq!(
        names(site.rpc("lee", "tools/list", json!({})).await?),
        ["request_get", "operation_get"]
    );
    let proposal = json!({
        "requestKey":"r1","action":"inventory.reserve@1",
        "target":{"order":"R-17","revision":6,"warehouse":"West"},
        "arguments":{"sku":"SKU-42","quantity":3},"purpose":{"id":"fulfil-R-17","revision":1}
    });
    for (tool, path) in [
        ("operation_propose", "operations"),
        ("access_preview", "access/preview"),
        ("request_get", "requests/q1"),
        ("operation_get", "operations/op1"),
    ] {
        let (api, args) = if path.ends_with('1') {
            (
                site.get("ana", path),
                json!({"id":path.split('/').next_back().unwrap()}),
            )
        } else {
            (site.post("ana", path).json(&proposal), proposal.clone())
        };
        let api: Value = api.send().await?.error_for_status()?.json().await?;
        let result = site
            .rpc("ana", "tools/call", json!({"name":tool,"arguments":args}))
            .await?;
        let modern = site
            .modern(
                "ana",
                "tools/call",
                json!({"name":tool,"arguments":args}),
                MODERN,
            )
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(modern["result"]["resultType"], "complete");
        assert_eq!(modern["result"]["structuredContent"], api);
        assert_eq!(api["subject"], "user/ana");
        assert_eq!(api["tenant"], "shop-8");
        assert_eq!(result["result"]["structuredContent"], api);
        assert_eq!(
            serde_json::from_str::<Value>(
                result["result"]["content"][0]["text"].as_str().unwrap()
            )?,
            api
        );
    }
    let vote = json!({"decision":"approve","digest":"a".repeat(64),"revision":1});
    for who in ["ana", "runner", "stale", "unassigned", "connector", "ops"] {
        assert_eq!(
            site.post(who, "requests/q1/decisions")
                .json(&vote)
                .send()
                .await?
                .status(),
            403
        );
    }
    let mut forged = vote.clone();
    forged["reviewer"] = "user/ana".into();
    assert_eq!(
        site.post("lee", "requests/q1/decisions")
            .json(&forged)
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(site.calls.load(Ordering::Relaxed), 12); // Four calls over each of three bindings.
    let review: Value = site
        .post("lee", "requests/q1/decisions")
        .json(&vote)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(review["subject"], "user/lee");
    assert_eq!(review["fresh"], true);
    Ok(())
}

#[tokio::test]
async fn exact_origins_credentials_hosts_and_tool_boundaries_are_checked_per_call() -> Result<()> {
    let site = Site::start("management").await?;
    site.activate().await?;
    let message = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    for bad in [
        site.mcp("ana"),
        site.mcp("ana").header("origin", "null"),
        site.mcp("ana")
            .header("origin", "https://agent.example:443"),
        site.mcp("ana")
            .header("origin", "https://agent.example.attacker.invalid"),
        site.mcp("ana")
            .header("origin", "https://agent.example/path"),
        site.mcp("ana")
            .header("origin", ORIGIN)
            .header("origin", ORIGIN),
        site.mcp("ana")
            .header("origin", ORIGIN)
            .header("host", "127.0.0.1:7"),
        site.mcp("ana")
            .header("origin", ORIGIN)
            .header("authorization", "Bearer stolen"),
        site.mcp("ana")
            .header("origin", ORIGIN)
            .header("mcp-session-id", "stolen"),
        site.mcp("unmapped").header("origin", ORIGIN),
        site.mcp("runner").header("origin", ORIGIN),
        site.mcp("ops").header("origin", ORIGIN),
    ] {
        let res = bad.json(&message).send().await?;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        let error: Value = res.json().await?;
        assert!(error["correlationId"].is_string());
        assert!(!error.to_string().contains("stolen"));
    }
    for (who, name, arguments) in [
        ("lee", "operation_propose", json!({})),
        ("ana", "approve", json!({})),
        ("ana", "operation_claim", json!({})),
        ("ana", "assignments", json!({})),
        (
            "ana",
            "request_get",
            json!({"id":"../operations/op1/claim"}),
        ),
        (
            "ana",
            "operation_get",
            json!({"id":"valid","role":"operator"}),
        ),
    ] {
        let rpc = site
            .rpc(
                who,
                "tools/call",
                json!({"name":name,"arguments":arguments}),
            )
            .await?;
        assert!(rpc["error"].is_object(), "{rpc}");
    }
    assert_eq!(site.calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[tokio::test]
async fn ambiguous_inputs_and_overlong_bodies_fail_before_the_handler() -> Result<()> {
    let site = Site::start("management").await?;
    site.activate().await?;
    for (builder, body, code) in [
        (
            site.mcp("ana").header("origin", ORIGIN),
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"operation_propose","arguments":{"target":{"id":1,"\u0069d":2}}}}"#,
            400,
        ),
        (
            site.post("ana", "operations"),
            r#"{"target":{"quantity":1,"quantity":2}}"#,
            400,
        ),
        (site.post("ana", "operations"), r#"{"key":"one"}{}"#, 400),
        (
            site.post("ana", "operations"),
            r#"{"tenant":"other-shop"}"#,
            403,
        ),
        (
            site.post("ana", "operations")
                .header("x-forwarded-client-cert", "forged"),
            "{}",
            403,
        ),
        (
            site.post("ana", "operations")
                .header("x-actor-role", "reviewer"),
            "{}",
            403,
        ),
        (
            site.post("ana", "operations")
                .header("authorization", "Bearer cluster"),
            "{}",
            403,
        ),
        (
            site.post("ana", "operations")
                .header("origin", "https://other.example"),
            "{}",
            403,
        ),
        (site.get("ana", "requests/q1"), "{}", 400),
        (site.post("ana", "operations?tenant=other"), "{}", 400),
        (site.post("ana", "operations%2Fop1%2Fclaim"), "{}", 403),
    ] {
        let res = builder
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await?;
        assert_eq!(res.status(), code, "{body}");
    }
    let too_large = json!({"padding":"a".repeat(64*1024)});
    assert_eq!(
        site.post("ana", "operations")
            .json(&too_large)
            .send()
            .await?
            .status(),
        413
    );
    assert_eq!(
        site.mcp("ana")
            .header("origin", ORIGIN)
            .json(&too_large)
            .send()
            .await?
            .status(),
        413
    );
    assert_eq!(
        site.post("ana", "operations")
            .body("{}")
            .send()
            .await?
            .status(),
        415
    );
    let failure = site
        .post("ana", "operations")
        .json(&json!({"fail":true}))
        .send()
        .await?;
    assert_eq!(failure.status(), 503);
    assert!(!failure.text().await?.contains("private diagnostic"));
    assert_eq!(site.calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[tokio::test]
async fn standalone_listeners_never_expose_management_or_other_services() -> Result<()> {
    for (purpose, who, path) in [
        ("connector", "gateway", "operations"),
        ("connector", "recovery", "operations/op1/close"),
        ("inventory", "connector", "inventory/deliver"),
    ] {
        let site = Site::start(purpose).await?;
        let accepted = site.post(who, path).json(&json!({})).send().await?;
        assert!(accepted.status().is_success());
        for bad in [
            site.post("ana", path),
            site.post("ops", "invitations"),
            site.post("connector", "operations/op1/claim"),
            site.post("lee", "requests/q1/decisions"),
            site.mcp(who).header("origin", ORIGIN),
        ] {
            assert_eq!(bad.json(&json!({})).send().await?.status(), 403);
        }
        assert_eq!(site.calls.load(Ordering::Relaxed), 1);
    }
    let site = Site::start("management").await?;
    site.activate().await?;
    for bad in [
        site.post("gateway", "operations"),
        site.post("connector", "operations/op1/claim"),
        site.post("connector", "inventory/deliver"),
        site.post("connector", "operations/op1/receipts"),
        site.get("runner", "assignments"),
        site.get("recovery", "requests"),
        site.post("runner", "attempts/a1/observations"),
    ] {
        assert_eq!(bad.send().await?.status(), 403);
    }
    assert_eq!(site.calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[tokio::test]
async fn stalled_requests_have_a_hard_limit_and_leave_room_for_cancellation() -> Result<()> {
    use std::sync::{Condvar, Mutex};
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let blocked = gate.clone();
    let (entered, mut entered_rx) = tokio::sync::mpsc::channel(16);
    let site = Site::with_handler("management", move |_, _, path, _| {
        if path == "/v1alpha1/requests/hold" {
            entered.try_send(())?;
            let (released, signal) = &*blocked;
            let (_guard, timeout) = signal
                .wait_timeout_while(released.lock().unwrap(), Duration::from_secs(6), |open| {
                    !*open
                })
                .unwrap();
            ensure!(!timeout.timed_out(), "barrier deadline");
        }
        Ok((200, json!({})))
    })
    .await?;
    site.activate().await?;
    let mut stalled = tokio::task::JoinSet::new();
    for _ in 0..16 {
        stalled.spawn(site.get("ana", "requests/hold").send());
    }
    tokio::time::timeout(Duration::from_secs(4), async {
        for _ in 0..16 {
            assert!(entered_rx.recv().await.is_some());
        }
    })
    .await?;
    let busy = site.get("ana", "requests/q1").send().await?;
    let cancel = site
        .post("ops", "runs/run1/cancel")
        .json(&json!({}))
        .send()
        .await?;
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert_eq!(busy.status(), 429);
    assert_eq!(cancel.status(), 200);
    while let Some(response) = stalled.join_next().await {
        assert_eq!(response??.status(), 200);
    }
    assert_eq!(site.get("ana", "requests/q1").send().await?.status(), 200);
    Ok(())
}

impl Site {
    async fn api_json(&self, request: RequestBuilder, status: u16) -> Result<Value> {
        let response = request.send().await?;
        let actual = response.status();
        let body: Value = response.json().await?;
        assert_eq!(actual, status, "{body}");
        Ok(body)
    }

    async fn tool(&self, name: &str, args: Value) -> Result<Value> {
        let mut rpc = self
            .rpc("ana", "tools/call", json!({"name":name,"arguments":args}))
            .await?;
        assert!(
            rpc.get("error").is_none() && rpc["result"]["isError"] != true,
            "{rpc}"
        );
        Ok(rpc["result"]["structuredContent"].take())
    }
}

#[tokio::test]
async fn coordinator_rehearsal_enroll_propose_correct_review_track_and_export() -> Result<()> {
    use litek8s_actors::{contract, coordinator::Coordinator, rehearsal};
    let db = tempfile::tempdir()?;
    let coordinator = Coordinator::management(&db.path().join("journal.db"), "shop-8")?;
    let site = Site::with_handler("management", move |c, m, p, b| {
        coordinator.handle(c, m, p, b)
    })
    .await?;
    site.activate().await?;
    let mut ownership = Value::Null;
    for (key, actor) in [
        ("support", "agent/support"),
        ("stock", "service/stock"),
        ("inventory", "service/inventory"),
    ] {
        let change = site
            .api_json(
                site.post("ops", "actors").json(&json!({
                    "actor":actor,"owner":"user/mira","requestKey":key
                })),
                202,
            )
            .await?;
        let accept = format!("ownership/{}/accept", change["id"].as_str().unwrap());
        ownership = site
            .api_json(
                site.post("mira", &accept)
                    .json(&json!({"revision":change["revision"]})),
                200,
            )
            .await?;
        assert_eq!(ownership["accepted"], true);
    }
    let settings = site.api_json(site.get("ops", "integrations"), 200).await?;
    assert_eq!(settings["dispatch"], false);
    let fixture: Value = serde_json::from_str(contract::CASES)?;
    let mut proposal = serde_json::to_value(rehearsal::proposal(&fixture["fixture"])?)?;
    let preview = site.tool("access_preview", proposal.clone()).await?;
    assert_eq!(preview["dispatch"], false);
    assert_eq!(preview["intent"]["payer"], fixture["fixture"]["payer"]);
    assert!(preview["intent"]["authority"].is_object());
    assert_eq!(preview["intent"]["proposal"], proposal);
    let env = site
        .tool("access_preview", json!({"profile":"action"}))
        .await?;
    assert_eq!(env["decision"], "unavailable");
    assert!(env.get("binding").is_none());

    let pending = site.tool("operation_propose", proposal.clone()).await?;
    assert_eq!(pending["status"], "pending");
    let id = pending["operationId"].as_str().unwrap();
    let retry = site
        .api_json(site.post("ana", "operations").json(&proposal), 202)
        .await?;
    assert_eq!(retry["operationId"], id);
    assert_eq!(retry["digest"], pending["digest"]);
    assert_eq!(
        site.tool("request_get", json!({"id":id})).await?["status"],
        "pending"
    );
    let request = format!("requests/{id}");
    let decisions = format!("{request}/decisions");
    let old = site.api_json(site.get("lee", &request), 200).await?;
    proposal["arguments"]["quantity"] = json!(2);
    let corrected = site
        .api_json(
            site.post("ana", &format!("{request}/correct"))
                .json(&json!({
                    "proposal":proposal,"revision":old["revision"]
                })),
            202,
        )
        .await?;
    assert_ne!(corrected["digest"], old["digest"]);
    let decision = |review: &Value| json!({"revision":review["revision"],"digest":review["digest"],"decision":"approve"});
    site.api_json(site.post("lee", &decisions).json(&decision(&old)), 409)
        .await?;
    let review = site.api_json(site.get("lee", &request), 200).await?;
    assert_eq!(review["intent"]["proposal"], proposal);
    assert_eq!(review["digest"], corrected["digest"]);
    let vote = decision(&review);
    let mut stale_digest = vote.clone();
    stale_digest["digest"] = old["digest"].clone();
    site.api_json(site.post("lee", &decisions).json(&stale_digest), 409)
        .await?;
    site.api_json(site.post("ana", &decisions).json(&vote), 403)
        .await?;
    let approved = site
        .api_json(site.post("lee", &decisions).json(&vote), 200)
        .await?;
    assert_eq!(approved["status"], "approved");
    assert!(
        site.post("lee", &decisions)
            .json(&vote)
            .send()
            .await?
            .status()
            .is_client_error()
    );
    let tracked = site.tool("operation_get", json!({"id":id})).await?;
    assert_eq!(tracked["status"], "approved");
    assert_eq!(tracked["digest"], review["digest"]);
    let cancelled = site
        .api_json(
            site.post("ana", &format!("runs/{id}/cancel")).json(&json!({
                "revision":tracked["revision"]
            })),
            200,
        )
        .await?;
    assert_eq!(cancelled["status"], "cancelled");
    proposal["requestKey"] = "second-request".into();
    let second = site.tool("operation_propose", proposal).await?;
    let second_id = second["requestId"].as_str().unwrap();
    let mut refusal = decision(&second);
    refusal["decision"] = "refuse".into();
    site.api_json(
        site.post("lee", &format!("requests/{second_id}/decisions"))
            .json(&refusal),
        200,
    )
    .await?;
    let refused = site.tool("request_get", json!({"id":second_id})).await?;
    assert_eq!(refused["status"], "refused");
    let revoked = site
        .api_json(
            site.post("ops", "actors/support/changes").json(&json!({
                "change":"revoke","revision":ownership["revision"]
            })),
            200,
        )
        .await?;
    assert_eq!(revoked["status"], "suspended");
    let events = site
        .api_json(site.get("ops", "events?cursor=0"), 200)
        .await?;
    assert!(!events["items"].as_array().unwrap().is_empty());
    let next = site
        .api_json(
            site.get("ops", &format!("events?cursor={}", events["cursor"])),
            200,
        )
        .await?;
    assert_eq!(next["items"], json!([]));
    Ok(())
}

#[tokio::test]
async fn router_requires_a_verified_leaf_and_rejects_ambiguous_configuration() -> Result<()> {
    use hyper::service::Service;
    use hyper_util::service::TowerToHyperService;

    let root = tempfile::tempdir()?;
    let path = root.path().join("transport.json");
    let base = json!({
        "listen":"127.0.0.1:9443", "serverCert":"unused","serverKey":"unused","clientCa":"unused",
        "allowedHosts":["actors.example"],"allowedOrigins":[ORIGIN],"enrollmentDb":"owners.db",
        "identities":[{"sha256":"aa".repeat(32),"tenant":"shop-8","subject":"ops","role":"operator"}]
    });
    let make = |config: &Value| -> Result<_> {
        fs::write(&path, serde_json::to_vec(config)?)?;
        api::router(&path, |_, _, _, _| anyhow::bail!("unexpected handler call"))
    };
    let service = TowerToHyperService::new(make(&base)?);
    let request = http::Request::get("/v1alpha1/integrations")
        .header("host", "actors.example")
        .body(axum::body::Body::empty())?;
    assert_eq!(service.call(request).await?.status(), 403);
    for (field, value) in [
        ("allowedOrigins", json!(["https://*.example"])),
        ("allowedOrigins", json!(["https://app.example/path"])),
        ("allowedOrigins", json!(["https://name@app.example"])),
        ("allowedHosts", json!([])),
        ("internalListen", base["listen"].clone()),
        ("purpose", json!("internal")),
        ("allowAnonymous", json!(true)),
        ("tlsProfile", json!("hybridOnly")),
        ("tlsProfile", json!("hybridIfPossible")),
        ("tlsProfile", Value::Null),
    ] {
        let mut config = base.clone();
        config[field] = value;
        assert!(make(&config).is_err(), "{field}");
    }
    Ok(())
}

// Restrict the real client to a chosen offer. Independently compare its
// handshake observation to the server-side group on the same connection.
async fn probe_group(
    site: &Site,
    groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
    expected: Option<rustls::NamedGroup>,
) -> Result<()> {
    use rustls::{
        ClientConfig, RootCertStore,
        crypto::aws_lc_rs,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let dir = site.files.path();
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(dir.join("ca.pem"))?)?;
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = groups;
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_client_auth_cert(
            vec![CertificateDer::from_pem_file(dir.join("ops.pem"))?],
            PrivateKeyDer::from_pem_file(dir.join("ops.pem"))?,
        )?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let address = site.base.trim_start_matches("https://");
    let tcp = tokio::net::TcpStream::connect(address).await?;
    let handshake = connector.connect("127.0.0.1".try_into()?, tcp).await;
    let Some(expected) = expected else {
        return require_handshake_failure(handshake);
    };
    let mut stream = handshake?;
    let connection = stream.get_ref().1;
    assert_eq!(
        connection.protocol_version(),
        Some(rustls::ProtocolVersion::TLSv1_3)
    );
    let actual = connection.negotiated_key_exchange_group().unwrap().name();
    assert_eq!(actual, expected);
    let request = format!("GET /v1alpha1/integrations HTTP/1.1\r\nHost: {address}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut lines = BufReader::new(stream).lines();
    assert_eq!(lines.next_line().await?.as_deref(), Some("HTTP/1.1 200 OK"));
    let mut server = vec![];
    while let Some(line) = lines.next_line().await? {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("x-actor-tls-group")
        {
            server.push(value.trim().to_string());
        }
    }
    assert_eq!(server, [actual.as_str().unwrap()]);
    eprintln!("Negotiated TLS 1.3 group {actual:?} on both client and server");
    Ok(())
}

#[tokio::test]
async fn hybrid_only_requires_the_negotiated_group_before_http() -> Result<()> {
    use rustls::{
        NamedGroup,
        crypto::aws_lc_rs::kx_group::{X25519, X25519MLKEM768},
    };
    let setup = |profile| {
        Site::with_profile("management", Some(profile), |_, _, _, _| {
            Ok((200, json!({})))
        })
    };
    let standard = setup("standard").await?;
    standard.activate().await?;
    probe_group(&standard, vec![X25519], Some(NamedGroup::X25519)).await?;
    let site = setup("hybridOnly").await?;
    let path = site.files.path().join("coordinator.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({"tenant":"shop-8","profile":"management",
        "database":"trial.sqlite","tlsConfig":"transport.json"}))?,
    )?;
    let report = litek8s_actors::coordinator::preflight(&path)?;
    let tls = &report["transport"];
    assert_eq!(tls["tlsVersion"], "1.3");
    assert_eq!(tls["tlsProfile"], "hybridOnly");
    assert_eq!(tls["keyExchangeGroups"], json!(["X25519MLKEM768"]));
    eprintln!(
        "Configured {} with {}",
        tls["tlsProfile"], tls["keyExchangeGroups"]
    );
    probe_group(&site, vec![X25519], None).await?;
    assert_eq!(site.calls.load(Ordering::Relaxed), 0);
    site.activate().await?;
    for groups in [vec![X25519MLKEM768], vec![X25519, X25519MLKEM768]] {
        probe_group(&site, groups, Some(NamedGroup::X25519MLKEM768)).await?;
    }
    let api = site.get("ops", "integrations");
    let mcp = site
        .mcp("ana")
        .header("origin", ORIGIN)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}));
    for request in [api, mcp] {
        let response = request.send().await?.error_for_status()?;
        assert_eq!(response.headers()["x-actor-tls-group"], "X25519MLKEM768");
    }
    assert!(site.get("cluster", "integrations").send().await.is_err());
    assert_eq!(
        site.get("ops", "integrations")
            .header("x-actor-tls-group", "X25519")
            .send()
            .await?
            .status(),
        403
    );
    Ok(())
}

#[tokio::test]
async fn hybrid_client_refuses_a_classical_only_listener() -> Result<()> {
    use rustls::{
        ServerConfig,
        crypto::aws_lc_rs,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    };
    let site = Site::with_profile("management", Some("hybridOnly"), |_, _, _, _| {
        Ok((200, json!({})))
    })
    .await?;
    site.activate().await?;
    let dir = site.files.path();
    let config = api::hybrid_client_config(
        &dir.join("ca.pem"),
        &dir.join("ops.pem"),
        &dir.join("ops.pem"),
    )?;
    assert_eq!(config.crypto_provider().kx_groups.len(), 1);
    let client = Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .tls_backend_preconfigured(config.clone())
        .build()?;
    let response = client
        .get(format!("{}/v1alpha1/integrations", site.base))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(response.headers()["x-actor-tls-group"], "X25519MLKEM768");

    // Same trusted server certificate, but this server has only X25519.
    // The client must refuse during TLS, before any credentials or HTTP.
    let mut classical = aws_lc_rs::default_provider();
    classical.kx_groups = vec![aws_lc_rs::kx_group::X25519];
    let server = ServerConfig::builder_with_provider(Arc::new(classical))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from_pem_file(dir.join("server.pem"))?],
            PrivateKeyDer::from_pem_file(dir.join("key.pem"))?,
        )?;
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let socket = tokio::net::TcpStream::connect(listener.local_addr()?).await?;
    let (server, client) = tokio::join!(
        acceptor.accept(listener.accept().await?.0),
        connector.connect("127.0.0.1".try_into()?, socket),
    );
    assert!(server.is_err());
    require_handshake_failure(client)
}

fn require_handshake_failure<T>(handshake: std::io::Result<T>) -> Result<()> {
    let Err(error) = handshake else {
        anyhow::bail!("unexpected classical fallback")
    };
    assert!(
        matches!(
            error
                .get_ref()
                .and_then(|e| e.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::AlertReceived(
                rustls::AlertDescription::HandshakeFailure
            ))
        ),
        "{error}"
    );
    Ok(())
}
