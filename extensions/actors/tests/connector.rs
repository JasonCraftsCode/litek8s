//! Synthetic loopback trial. All keys, listeners and databases belong to the
//! individual test. No installed cluster or ambient certificate is consulted.
#[cfg(feature = "agentgateway-trial")]
#[path = "common/agentgateway.rs"]
mod agentgateway;
#[path = "common/witness.rs"]
mod independent_witness;
#[path = "common/management.rs"]
mod management;
#[path = "common/relay.rs"]
mod relay;
#[cfg(feature = "agentgateway-trial")]
#[path = "common/throughput.rs"]
mod throughput;
use anyhow::{Context, Result, ensure};
use litek8s_actors::{
    contract::CASES,
    domain::Authority,
    inventory::{self, Cursor, Page},
    policy::Engine,
    store::{Gate, Journal},
};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use reqwest::{Certificate, Client, Identity, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};
use tempfile::TempDir;
use tokio::{
    net::TcpStream,
    task::JoinHandle,
    time::{sleep, timeout},
};

struct Site {
    dir: TempDir,
    ca: Issuer<'static, KeyPair>,
}

impl Site {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let root = params.self_signed(&key)?;
        fs::write(dir.path().join("ca.pem"), root.pem())?;
        let ca = Issuer::new(params, key);
        let server_key = KeyPair::generate()?;
        let server = CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()])?
            .signed_by(&server_key, &ca)?;
        fs::write(dir.path().join("server.pem"), server.pem())?;
        fs::write(dir.path().join("key.pem"), server_key.serialize_pem())?;
        Ok(Self { dir, ca })
    }

    fn enroll(&self, name: &str, role: &str) -> Result<Value> {
        let key = KeyPair::generate()?;
        let cert =
            CertificateParams::new(vec![format!("{name}.test")])?.signed_by(&key, &self.ca)?;
        fs::write(
            self.dir.path().join(format!("{name}.pem")),
            cert.pem() + &key.serialize_pem(),
        )?;
        Ok(json!({"sha256":hex::encode(Sha256::digest(cert.der())),
            "tenant":"shop-8","subject":name,"role":role}))
    }

    fn client(&self, name: &str) -> Result<Client> {
        let root = Certificate::from_pem(&fs::read(self.dir.path().join("ca.pem"))?)?;
        let pem = fs::read(self.dir.path().join(format!("{name}.pem")))?;
        Ok(Client::builder()
            .tls_certs_only([root])
            .identity(Identity::from_pem(&pem)?)
            .https_only(true)
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(8))
            .build()?)
    }

    fn config(&self, name: &str, body: Value) -> Result<PathBuf> {
        let path = self.dir.path().join(name);
        fs::write(&path, serde_json::to_vec(&body)?)?;
        Ok(path)
    }

    fn tls(&self, purpose: &str, addr: SocketAddr, identities: Value) -> Result<PathBuf> {
        self.config(
            &format!("{purpose}-tls.json"),
            json!({"purpose":purpose,"listen":addr,
            "serverCert":"server.pem","serverKey":"key.pem","clientCa":"ca.pem",
            "allowedHosts":[addr.to_string()],"allowedOrigins":[],"identities":identities}),
        )
    }

    async fn inventory(&self) -> Result<String> {
        let addr = free_port()?;
        let tls = self.tls(
            "inventory",
            addr,
            json!([
                self.enroll("dispatch", "connector")?,
                self.enroll("reconciler", "connector")?
            ]),
        )?;
        let config = self.config(
            "inventory.json",
            json!({"tlsConfig":tls,"database":"inventory.db",
            "tenant":"shop-8","connector":"dispatch","reconciler":"reconciler","generation":1}),
        )?;
        let task = tokio::spawn(async move { inventory::run(&config).await });
        wait_ready(addr, task).await
    }
}

fn free_port() -> Result<SocketAddr> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?)
}

async fn wait_ready(addr: SocketAddr, task: JoinHandle<Result<()>>) -> Result<String> {
    timeout(Duration::from_secs(3), async {
        loop {
            if task.is_finished() {
                task.await??;
                anyhow::bail!("service stopped during startup");
            }
            if TcpStream::connect(addr).await.is_ok() {
                return Ok(format!("https://{addr}"));
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .context("service startup timed out")?
}

fn order() -> Value {
    json!({"tenant":"shop-8","providerAccount":"inventory/shop-8","operationId":"op41",
        "digest":"c".repeat(64),"order":"R-17","revision":6,"sku":"SKU-42","warehouse":"West",
        "quantity":3,"generation":1})
}

#[tokio::test]
async fn private_inventory_limits_dispatch_and_recovery_to_their_own_credentials() -> Result<()> {
    let site = Site::new()?;
    let base = format!("{}/v1alpha1/inventory", site.inventory().await?);
    let dispatch = site.client("dispatch")?;
    let recover = site.client("reconciler")?;
    site.enroll("unknown", "connector")?;
    let stranger = site.client("unknown")?;
    let deliver = format!("{base}/deliver");
    for request in [
        stranger.post(&deliver),
        recover.post(&deliver),
        recover.post(format!("{base}/stock")),
        dispatch.post(&deliver).header("x-actor-id", "dispatch"),
        dispatch.post(format!("{base}/close")),
    ] {
        assert_eq!(
            request.json(&order()).send().await?.status(),
            StatusCode::FORBIDDEN
        );
    }
    let mut stale = order();
    stale["revision"] = json!(5);
    assert_eq!(
        dispatch.post(&deliver).json(&stale).send().await?.status(),
        StatusCode::CONFLICT
    );
    let lookup = format!("{base}/lookup");
    assert_eq!(
        dispatch.post(&lookup).json(&order()).send().await?.status(),
        StatusCode::NOT_FOUND
    );
    let receipt: Value = dispatch
        .post(&deliver)
        .json(&order())
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(receipt["micros"], 42);
    let start: Cursor = recover
        .post(format!("{base}/snapshot"))
        .json(&json!({}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let page: Page = recover
        .post(format!("{base}/list"))
        .json(&json!({"cursor":start}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    page.verify(&start)?;
    ensure!(page.cursor.complete(), "incomplete recovery");
    assert_eq!(page.receipts, vec![receipt]);
    Ok(())
}

use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use litek8s_actors::{
    api, connector,
    inventory::Inventory,
    runner::{Assignment, Queue, gateway},
};
use rusqlite::Connection;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};

const OP: &str = "/v1alpha1/operations";

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn key(kid: &str) -> Result<(EncodingKey, Value)> {
    let key = EncodingKey::from_ec_pem(
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?
            .serialize_pem()
            .as_bytes(),
    )?;
    let mut jwk = serde_json::to_value(Jwk::from_encoding_key(&key, Algorithm::ES256)?)?;
    jwk["kid"] = json!(kid);
    Ok((key, json!({"keys":[jwk]})))
}

struct Bridge {
    db: Arc<Mutex<Connection>>,
    assignment: Assignment,
    projection: String,
    cluster: Value,
    signer: EncodingKey,
    keys: Value,
}

impl Bridge {
    fn new() -> Result<Self> {
        Self::with_assignment(Connection::open_in_memory()?)
    }

    fn with_assignment(db: Connection) -> Result<Self> {
        let time = now();
        Queue::migrate(&db)?;
        let mut a = Queue::enqueue(
            &db,
            "shop-8",
            json!({"run":"r","attempt":"a","generation":1,
            "deadline":time+600,"placement":{"clusterUid":"cluster-1","namespace":"actors-jobs",
            "namespaceUid":"ns-1","image":format!("registry.test/job@sha256:{}","b".repeat(64)),
            "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"}}),
            time,
        )?;
        for event in [
            json!({"type":"registered","jobUid":"j","accountUid":"sa"}),
            json!({"type":"starting"}),
            json!({"type":"running","podUid":"p","podName":"agent-a-123","guardExpiry":time+10,"grantRevision":1,"access":"fullControl"}),
        ] {
            a = Queue::observe(
                &db,
                "shop-8",
                "a",
                json!({"generation":1,"revision":a["revision"],
                "observedAt":time,"event":event}),
                time,
            )?;
        }
        let (cluster_signer, cluster) = key("cluster")?;
        let (signer, keys) = key("bridge")?;
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some("cluster".into());
        let projection = encode(
            &header,
            &json!({
                "iss":"https://kubernetes.default.svc.cluster.local","aud":["litek8s.dev/agentgateway"],
                "nbf":time,"iat":time,"exp":time+600,"sub":"system:serviceaccount:actors-jobs:agent-a",
                "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":"agent-a","uid":"sa"},
                    "pod":{"name":"agent-a-123","uid":"p"}},
                "litek8s.dev":{"route":"inventory","run":"r","attempt":"a","jobUid":"j"}
            }),
            &cluster_signer,
        )?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            assignment: serde_json::from_value(a)?,
            projection,
            cluster,
            signer,
            keys,
        })
    }

    fn signed(&self, continuation: bool) -> Result<Value> {
        self.action("inventory.reserve@1", continuation)
    }

    fn action(&self, action: &str, continuation: bool) -> Result<Value> {
        let mut body = json!({"attempt":"a","proposal":{"requestKey":"original","action":action,
            "target":{"order":"R-17","revision":6,"warehouse":"West"},
            "arguments":{"sku":"SKU-42","quantity":3},"purpose":{"id":"fulfil-R-17","revision":1}}});
        if continuation {
            body["operationId"] = json!("op41");
        }
        body["assertion"] = json!(gateway::sign(
            &self.assignment,
            &self.projection,
            &self.cluster,
            &self.signer,
            "bridge",
            "POST",
            &body,
            now()
        )?);
        Ok(body)
    }
}

impl Site {
    fn coordinator_tls(&self) -> Result<(SocketAddr, SocketAddr, PathBuf)> {
        let mgmt = free_port()?;
        let internal = free_port()?;
        let mut verifier = self.enroll("verifier", "verifier")?;
        verifier["subject"] = json!("service/verifier");
        let cfg=self.config("coordinator-tls.json",json!({
            "listen":mgmt,"internalListen":internal,"allowedHosts":[mgmt.to_string(),internal.to_string()],
            "allowedOrigins":[],"enrollmentDb":"owners.db","serverCert":"server.pem","serverKey":"key.pem",
            "clientCa":"ca.pem","identities":[self.enroll("operator","operator")?,self.enroll("owner","owner")?,
                self.enroll("claims","connector")?,self.enroll("close","recovery")?,
                self.enroll("ready","gateway")?,self.enroll("jobs","runner")?,verifier]}))?;
        Ok((mgmt, internal, cfg))
    }

    /// The coordinator double injects responses at the claim boundary. Use the
    /// real enrollment, private listener, live assignment and nonce verifier.
    async fn protected(
        &self,
        bridge: &Bridge,
        inventory: &str,
        respond: impl Fn(&str, Value) -> Result<(u16, Value)> + Send + Sync + 'static,
    ) -> Result<String> {
        let (mgmt, internal, cfg) = self.coordinator_tls()?;
        let db = bridge.db.clone();
        let keys = bridge.keys.clone();
        let approved = bridge.signed(false)?["proposal"].clone();
        let task = tokio::spawn(async move {
            api::serve(&cfg, move |caller, method, path, mut body| {
                if path == "/v1alpha1/attempts/a/readiness" && caller.subject == "ready" {
                    let result = gateway::readiness(
                        &db.lock().unwrap(),
                        "shop-8",
                        "a",
                        body["projection"]
                            .as_str()
                            .context("missing readiness assertion")?,
                        &keys,
                        now(),
                    );
                    return Ok(match result {
                        Ok(Some(assignment))
                            if matches!(
                                body["toolScope"].as_str(),
                                Some("2025-06-18" | "2026-07-28")
                            ) =>
                        {
                            (
                                200,
                                json!({
                            "assignment":assignment,"action":approved["action"],
                            "proposalDigest":litek8s_actors::contract::digest(&approved)?}),
                            )
                        }
                        Ok(Some(assignment)) => (200, json!(assignment)),
                        Ok(None) => (503, json!({"reason":"unready"})),
                        Err(_) => (403, json!({"reason":"invalid_projection"})),
                    });
                }
                if path == OP || path.ends_with("/claim") {
                    let assertion = body
                        .as_object_mut()
                        .unwrap()
                        .remove("assertion")
                        .context("missing assertion")?;
                    if gateway::verify(
                        &db.lock().unwrap(),
                        &caller.tenant,
                        assertion.as_str().unwrap(),
                        &keys,
                        method,
                        &body,
                        now(),
                    )
                    .is_err()
                    {
                        return Ok((403, json!({"reason":"inactive_attempt"})));
                    }
                }
                respond(path, body)
            })
            .await
        });
        self.connector(bridge, inventory, mgmt, internal, task)
            .await
    }

    async fn activate_owner(&self, management: &str) -> Result<()> {
        let invite = format!("{management}/v1alpha1/invitations");
        let token: Value = self
            .client("operator")?
            .post(&invite)
            .json(&json!({"subject":"owner"}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.client("owner")?
            .post(format!("{invite}/accept"))
            .json(&json!({"token":token["token"]}))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
    async fn connector(
        &self,
        bridge: &Bridge,
        inventory: &str,
        mgmt: SocketAddr,
        internal: SocketAddr,
        task: JoinHandle<Result<()>>,
    ) -> Result<String> {
        let management = wait_ready(mgmt, task).await?;
        self.activate_owner(&management).await?;
        let addr = free_port()?;
        let tls = self.tls(
            "connector",
            addr,
            json!([
                self.enroll("gateway", "gateway")?,
                self.enroll("other", "gateway")?,
                self.enroll("recovery", "recovery")?
            ]),
        )?;
        let endpoint = |url: &str, name: &str| json!({"url":url,"ca":"ca.pem","identity":format!("{name}.pem")});
        self.config("gateway.json", bridge.keys.clone())?;
        let config = self.config(
            "connector.json",
            json!({"tlsConfig":tls,"tenant":"shop-8","gateway":"gateway",
            "gatewayKeys":"gateway.json","route":"inventory","generation":1,
            "coordinator":endpoint(&format!("https://{internal}"),"claims"),
            "inventory":endpoint(inventory,"dispatch"),
            "recovery":{"subject":"recovery","coordinator":endpoint(&management,"close"),
                "inventory":endpoint(inventory,"reconciler")}}),
        )?;
        let task = tokio::spawn(async move { connector::run(&config).await });
        Ok(format!("{}{OP}", wait_ready(addr, task).await?))
    }
}

fn summary(status: &str) -> Value {
    json!({"operationId":"op41","status":status,"digest":"c".repeat(64),"intent":{"private":"redacted"}})
}

#[tokio::test]
async fn signed_proposal_race_and_lost_provider_reply_issue_one_write() -> Result<()> {
    let site = Site::new()?;
    let bridge = Bridge::new()?;
    let addr = free_port()?;
    let tls = site.tls(
        "inventory",
        addr,
        json!([
            site.enroll("dispatch", "connector")?,
            site.enroll("reconciler", "connector")?
        ]),
    )?;
    let db = Arc::new(Inventory::open(&site.dir.path().join("provider.db"))?);
    let writes = Arc::new(AtomicUsize::new(0));
    let lookups = Arc::new(AtomicUsize::new(0));
    let (provider, sends, reads) = (db.clone(), writes.clone(), lookups.clone());
    let provider = wait_ready(
        addr,
        tokio::spawn(async move {
            api::serve(&tls, move |caller, _, path, body| {
                ensure!(
                    caller.subject == "dispatch" && body["operationId"] == "op41",
                    "unexpected provider request"
                );
                if path.ends_with("/deliver") {
                    sends.fetch_add(1, SeqCst);
                    provider.deliver(&body)?;
                    // The effect commits, but only a subsequent read can see it.
                    std::thread::sleep(Duration::from_millis(1600));
                    return Ok((503, json!({"reason":"lost_reply"})));
                }
                ensure!(path.ends_with("/lookup"), "unexpected provider path");
                reads.fetch_add(1, SeqCst);
                Ok((200, provider.lookup(&body)?.context("missing outcome")?))
            })
            .await
        }),
    )
    .await?;
    let journal = Journal::open(&site.dir.path().join("coordinator.db"))?;
    let fixture = &serde_json::from_str::<Value>(CASES)?["fixture"];
    journal.enroll(&Authority::fixture(fixture, Engine::Cel)?)?;
    let journal = Arc::new(Mutex::new(journal));
    let writer = journal.clone();
    let url = site
        .protected(&bridge, &provider, move |path, body| {
            writer.lock().unwrap().write("shop-8", now(), |s| {
                if path == OP {
                    let op = s.propose(
                        "op41",
                        "user/ana",
                        serde_json::from_value(body["proposal"].clone())?,
                        "a",
                    )?;
                    return Ok((if op.status == "pending" { 202 } else { 200 }, op.preview()));
                }
                let mut op = s.get("op41")?;
                if path.ends_with("/claim") {
                    let proposal = serde_json::from_value(body["proposal"].clone())?;
                    if s.claim(&mut op, &proposal, "a", Gate::Immediate)? {
                        return Ok((200, json!({"issued":true,"order":op.order()})));
                    }
                    return Ok((200, op.status()));
                }
                ensure!(path == format!("{OP}/op41/receipts"), "unexpected route");
                ensure!(s.receipt(&mut op, &body)?, "receipt refused");
                Ok((200, op.status()))
            })
        })
        .await?;
    let client = site.client("gateway")?;
    let first = bridge.signed(false)?;
    // Discard the initial 202 and recover with a new assertion and the same key.
    assert_eq!(client.post(&url).json(&first).send().await?.status(), 202);
    assert_eq!(client.post(&url).json(&first).send().await?.status(), 403);
    let pending: Value = client
        .post(&url)
        .json(&bridge.signed(false)?)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(pending["operationId"], "op41");
    assert_eq!(pending["status"], "pending");
    assert!(pending.get("intent").is_none());
    let original = journal.lock().unwrap().write("shop-8", now(), |s| {
        let mut op = s.get("op41")?;
        let digest = op.digest.clone();
        let revision = op.revision;
        ensure!(
            s.decide(&mut op, "user/lee", revision, &digest, "approve", true)?,
            "review refused"
        );
        Ok(op.order())
    })?;
    assert_eq!(
        client
            .post(&url)
            .json(&bridge.signed(false)?)
            .send()
            .await?
            .status(),
        200
    );
    assert_eq!(writes.load(SeqCst), 0);
    let a = client.post(&url).json(&bridge.signed(true)?).send();
    let b = client.post(&url).json(&bridge.signed(true)?).send();
    let (a, b) = tokio::try_join!(a, b)?;
    let mut statuses = vec![];
    for result in [a, b] {
        let reply: Value = result.error_for_status()?.json().await?;
        statuses.push(
            reply["status"]
                .as_str()
                .context("missing status")?
                .to_owned(),
        );
    }
    statuses.sort();
    assert_eq!(statuses, ["completed", "unknown"]);
    assert_eq!(writes.load(SeqCst), 1);
    assert_eq!(lookups.load(SeqCst), 1);
    assert_eq!(db.counts("shop-8", "inventory/shop-8")?, (1, 0));
    assert_eq!(db.lookup(&original)?.unwrap()["micros"], 42);
    let balance = journal
        .lock()
        .unwrap()
        .write("shop-8", now(), |s| s.balance("op41"))?;
    assert_eq!(
        balance,
        json!({"claims":1,"heldUnits":0,"heldMicros":0,"settledUnits":3,"spentMicros":42})
    );
    Ok(())
}

#[tokio::test]
async fn lost_issue_reply_never_resends_and_only_separate_recovery_can_close() -> Result<()> {
    let site = Site::new()?;
    let bridge = Bridge::new()?;
    let provider = site.inventory().await?;
    let receipts = Arc::new(Mutex::new(Vec::new()));
    let settled = receipts.clone();
    let issued = AtomicBool::new(false);
    let url = site
        .protected(&bridge, &provider, move |path, body| {
            if path.ends_with("/claim") {
                if issued.swap(true, SeqCst) {
                    return Ok((200, summary("unknown")));
                }
                // A valid permission hidden inside an oversized reply is unusable.
                return Ok((
                    200,
                    json!({"issued":true,"order":order(),"padding":"x".repeat(65536)}),
                ));
            }
            if path.ends_with("/close") {
                ensure!(issued.load(SeqCst), "no outstanding claim");
                if body != json!({"revision":3}) {
                    return Ok((409, json!({"reason":"stale_revision"})));
                }
                return Ok((200, json!({"order":order()})));
            }
            ensure!(path.ends_with("/receipts"), "unexpected callback");
            settled.lock().unwrap().push(body);
            Ok((200, summary("closed")))
        })
        .await?;
    let client = site.client("gateway")?;
    for _ in 0..2 {
        let status: Value = client
            .post(&url)
            .json(&bridge.signed(true)?)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(status["status"], "unknown");
    }
    let db = Inventory::open(&site.dir.path().join("inventory.db"))?;
    assert!(db.lookup(&order())?.is_none());
    let close = format!("{url}/op41/close");
    let revision = json!({"revision":3});
    assert_eq!(
        client.post(&close).json(&revision).send().await?.status(),
        403
    );
    let recovery = site.client("recovery")?;
    assert_eq!(
        recovery
            .post(&close)
            .json(&json!({"revision":2}))
            .send()
            .await?
            .status(),
        409
    );
    assert_eq!(
        recovery
            .post(&close)
            .json(&json!({"revision":3,"order":order()}))
            .send()
            .await?
            .status(),
        403
    );
    assert!(receipts.lock().unwrap().is_empty());
    assert_eq!(db.counts("shop-8", "inventory/shop-8")?, (0, 0));
    let status: Value = recovery
        .post(&close)
        .json(&revision)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(status["status"], "closed");
    assert!(db.deliver(&order()).is_err());
    assert_eq!(db.counts("shop-8", "inventory/shop-8")?, (0, 1));
    let marker = db.lookup(&order())?.unwrap();
    assert_eq!(marker["micros"], 0);
    assert_eq!(*receipts.lock().unwrap(), vec![marker]);
    Ok(())
}

#[tokio::test]
async fn forged_identity_stale_attempt_and_rotated_gateway_key_never_reach_dispatch() -> Result<()>
{
    let site = Site::new()?;
    let bridge = Bridge::new()?;
    let provider = site.inventory().await?;
    let forwarded = Arc::new(AtomicUsize::new(0));
    let calls = forwarded.clone();
    let url = site
        .protected(&bridge, &provider, move |_, _| {
            calls.fetch_add(1, SeqCst);
            Ok((200, json!({"issued":true,"order":order()})))
        })
        .await?;
    let client = site.client("gateway")?;
    let signed = bridge.signed(true)?;
    for req in [
        site.client("other")?.post(&url),
        client.post(&url).header("x-tenant", "shop-8"),
        client.post(&url).header("authorization", "Bearer x"),
        client.post(format!("{provider}/v1alpha1/inventory/deliver")),
    ] {
        assert_eq!(req.json(&signed).send().await?.status(), 403);
    }
    for (pointer, change) in [
        ("/attempt", json!("stale")),
        ("/operationId", json!("op42")),
        ("/proposal/target/warehouse", json!("East")),
        ("/proposal/arguments/quantity", json!(4)),
        ("/assertion", Value::Null),
    ] {
        let mut changed = signed.clone();
        *changed.pointer_mut(pointer).unwrap() = change;
        assert_eq!(client.post(&url).json(&changed).send().await?.status(), 403);
    }
    site.config("gateway.json", key("bridge")?.1)?;
    assert_eq!(client.post(&url).json(&signed).send().await?.status(), 403);
    site.config("gateway.json", bridge.keys.clone())?;
    Queue::cancel(&bridge.db.lock().unwrap(), "shop-8", "r")?;
    assert_eq!(client.post(&url).json(&signed).send().await?.status(), 403);
    assert_eq!(forwarded.load(SeqCst), 0);
    let db = Inventory::open(&site.dir.path().join("inventory.db"))?;
    assert_eq!(db.counts("shop-8", "inventory/shop-8")?, (0, 0));
    Ok(())
}

#[tokio::test]
async fn only_a_current_issued_claim_for_the_exact_order_can_send() -> Result<()> {
    let site = Site::new()?;
    let bridge = Bridge::new()?;
    let provider = site.inventory().await?;
    let mut invalid = vec![
        (202, json!({"issued":true,"order":order()})),
        (200, json!({"issued":false,"order":order()})),
        (200, json!({"issued":"true","order":order()})),
        (
            200,
            json!({"issued":true,"digest":"a".repeat(64),"order":order()}),
        ),
    ];
    for (field, replacement) in [
        ("warehouse", json!("East")),
        ("quantity", json!(2)),
        ("operationId", json!("op42")),
        ("revision", json!(5)),
        ("generation", json!(2)),
        ("providerAccount", json!("inventory/other")),
        ("url", json!("https://other")),
    ] {
        let mut changed = order();
        changed[field] = replacement;
        invalid.push((200, json!({"issued":true,"order":changed})));
    }
    let count = invalid.len();
    let replies = Arc::new(Mutex::new(invalid));
    let pending = replies.clone();
    let keys = site.dir.path().join("gateway.json");
    let url = site
        .protected(&bridge, &provider, move |path, _| {
            ensure!(path.ends_with("/claim"), "unexpected receipt");
            if let Some(reply) = pending.lock().unwrap().pop() {
                return Ok(reply);
            }
            // The assertion was fresh at ingress. Withdraw it before permission
            // comes back and verify the connector checks it again before sending.
            fs::write(&keys, b"{\"keys\":[]}")?;
            Ok((200, json!({"issued":true,"order":order()})))
        })
        .await?;
    let client = site.client("gateway")?;
    for _ in 0..=count {
        let response = client.post(&url).json(&bridge.signed(true)?).send().await?;
        assert_ne!(response.status(), 200);
    }
    assert!(replies.lock().unwrap().is_empty());
    assert_eq!(
        fs::read(site.dir.path().join("gateway.json"))?,
        b"{\"keys\":[]}"
    );
    let db = Inventory::open(&site.dir.path().join("inventory.db"))?;
    assert!(db.lookup(&order())?.is_none());
    Ok(())
}

#[test]
fn quantity_only_then_duplicate_final_usage_and_reordered_evidence_settle_once() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("coordinator.db");
    let mut journal = Journal::open(&path)?;
    let fixture = &serde_json::from_str::<Value>(CASES)?["fixture"];
    journal.enroll(&Authority::fixture(fixture, Engine::Cel)?)?;
    let provider = Inventory::open(&tmp.path().join("inventory.db"))?;
    let proposal = litek8s_actors::rehearsal::proposal(fixture)?;
    let original = journal.write("shop-8", now(), |s| {
        let mut op = s.propose("op41", "user/ana", proposal.clone(), "a")?;
        let (revision, digest) = (op.revision, op.digest.clone());
        ensure!(
            s.decide(&mut op, "user/lee", revision, &digest, "approve", true)?,
            "review refused"
        );
        ensure!(
            s.claim(&mut op, &proposal, "a", Gate::Immediate)?,
            "claim refused"
        );
        Ok(op.order())
    })?;
    let final_usage = provider.deliver(&original)?;
    let mut effect = final_usage.clone();
    effect["receiptId"] = json!("quantity-only");
    effect["micros"] = Value::Null;
    let settle = |db: &mut Journal, receipt: &Value| {
        db.write("shop-8", now(), |s| {
            let mut op = s.get("op41")?;
            ensure!(s.receipt(&mut op, receipt)?, "receipt refused");
            Ok((op.status, s.balance("op41")?))
        })
    };
    let (status, balances) = settle(&mut journal, &effect)?;
    assert_eq!(status, "billing_pending");
    assert_eq!(
        balances,
        json!({"claims":1,"heldUnits":0,"settledUnits":3,"heldMicros":100,"spentMicros":0})
    );
    drop(journal);
    let mut reopened = Journal::open(&path)?;
    for receipt in [&final_usage, &effect, &final_usage] {
        let (status, balances) = settle(&mut reopened, receipt)?;
        assert_eq!(status, "completed");
        assert_eq!(
            balances,
            json!({"claims":1,"heldUnits":0,"settledUnits":3,"heldMicros":0,"spentMicros":42})
        );
    }
    assert_eq!(provider.counts("shop-8", "inventory/shop-8")?, (1, 0));
    Ok(())
}

#[tokio::test]
async fn protected_stock_read_requires_a_committed_attempt_source() -> Result<()> {
    use litek8s_actors::{
        contract::{Proposal, digest},
        coordinator,
    };

    let site = Site::new()?;
    let inventory = site.inventory().await?;
    let path = site.dir.path().join("journal.db");
    let mut journal = Journal::open(&path)?;
    let fixture = &serde_json::from_str::<Value>(CASES)?["fixture"];
    journal.enroll(&Authority::fixture(fixture, Engine::Cel)?)?;
    let bridge = Bridge::with_assignment(Connection::open(&path)?)?;
    let lookup = |continuation| bridge.action("inventory.lookup@1", continuation);
    // Seed an approved lookup launch and verified Pod. All subsequent requests
    // traverse the three real mTLS listeners, including coordinator policy.
    journal.write("shop-8", now(), |s| {
        let original = lookup(false)?["proposal"].clone();
        let mut launch: Proposal = serde_json::from_value(original.clone())?;
        launch.request_key = "launch".into();
        let mut op = s.propose("r", "user/ana", launch, "a")?;
        op.intent["approvedInput"] = original;
        op.digest = digest(&op.intent)?;
        let expected = op.digest.clone();
        ensure!(
            s.decide(&mut op, "user/lee", 1, &expected, "approve", true)?,
            "launch review refused"
        );
        Ok(())
    })?;
    drop(journal);
    let (mgmt, internal, tls) = site.coordinator_tls()?;
    let keys = site.config("gateway.json", bridge.keys.clone())?;
    let (verifier, verifier_keys) = key("verifier")?;
    let verifier_keys = site.config("verifier.json", verifier_keys)?;
    let evidence = site.config(
        "proofs.json",
        management::signed_snapshot(&json!(bridge.assignment), 1, now(), &verifier)?,
    )?;
    let cfg = site.config(
        "coordinator.json",
        json!({"tenant":"shop-8","profile":"trusted-http","database":path,
            "tlsConfig":tls,"gatewayKeys":keys,"placement":bridge.assignment.placement,
            "verifierKeys":verifier_keys,"evidence":evidence}),
    )?;
    let task = tokio::spawn(async move { coordinator::run(&cfg).await });
    let url = site
        .connector(&bridge, &inventory, mgmt, internal, task)
        .await?;
    let client = site.client("gateway")?;
    assert_eq!(
        client
            .post(&url)
            .json(&lookup(true)?)
            .send()
            .await?
            .status(),
        403
    );

    // Even a valid signed request cannot release stock if its source fails to persist.
    let fault = Connection::open(&path)?;
    fault.execute_batch(
        "CREATE TRIGGER fail_source BEFORE INSERT ON sources
        BEGIN SELECT RAISE(ABORT,'source storage unavailable'); END;",
    )?;
    let failed = client.post(&url).json(&lookup(false)?).send().await?;
    assert_eq!(failed.status(), 503);
    assert!(failed.json::<Value>().await?.get("stock").is_none());
    assert_eq!(
        fault.query_row("SELECT count(*) FROM sources", [], |r| r.get::<_, i64>(0))?,
        0
    );
    fault.execute_batch("DROP TRIGGER fail_source")?;
    drop(fault);

    let signed = lookup(false)?;
    let response: Value = client
        .post(&url)
        .json(&signed)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let id = response["operationId"]
        .as_str()
        .context("no operation ID")?;
    let mut reopened = Journal::open(&path)?;
    reopened.write("shop-8", now(), |s| {
        assert!(s.sources("a")?.contains("catalog"));
        assert!(s.sources("other-attempt")?.is_empty());
        let op = s.get(id)?;
        assert_eq!(op.status, "read_authorized");
        assert_eq!(
            response,
            json!({"operationId":id,"digest":op.digest,"status":"completed",
            "stock":{"order":"R-17","revision":6,"sku":"SKU-42","warehouse":"West","available":3}})
        );
        assert_eq!(
            s.balance(id)?,
            json!({"claims":0,"heldUnits":0,"settledUnits":0,"heldMicros":0,"spentMicros":0})
        );
        Ok(())
    })?;
    assert_eq!(client.post(&url).json(&signed).send().await?.status(), 403);
    let provider = Inventory::open(&site.dir.path().join("inventory.db"))?;
    assert_eq!(provider.counts("shop-8", "inventory/shop-8")?, (0, 0));

    // A fresh assertion for the same authorized read observes current stock.
    let mut sibling = order();
    sibling["quantity"] = json!(1);
    provider.deliver(&sibling)?;
    let updated: Value = client
        .post(&url)
        .json(&lookup(false)?)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(updated["operationId"], id);
    assert_eq!(updated["stock"]["available"], 2);
    assert_eq!(provider.counts("shop-8", "inventory/shop-8")?, (1, 0));
    Ok(())
}

#[tokio::test]
async fn stock_rejects_substituted_orders_and_mismatched_provider_results() -> Result<()> {
    let site = Site::new()?;
    let bridge = Bridge::new()?;
    let addr = free_port()?;
    let tls = site.tls(
        "inventory",
        addr,
        json!([
            site.enroll("dispatch", "connector")?,
            site.enroll("reconciler", "connector")?
        ]),
    )?;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let provider = wait_ready(
        addr,
        tokio::spawn(async move {
            api::serve(&tls, move |_, _, path, mut body| {
                let n = observed.fetch_add(1, SeqCst);
                ensure!(
                    path == "/v1alpha1/inventory/stock",
                    "unexpected provider route"
                );
                body["available"] = json!(3);
                match n {
                    0 => body["warehouse"] = json!("East"),
                    1 => body["available"] = json!(4),
                    _ => body["unreviewed"] = json!("private"),
                }
                Ok((200, body))
            })
            .await
        }),
    )
    .await?;
    let authorized = json!({"operationId":"op41","digest":"c".repeat(64),
        "status":"read_authorized","lookup":order()});
    let mut bad = vec![(202, authorized.clone())];
    for (field, value) in [
        ("/status", json!("pending")),
        ("/operationId", json!("op42")),
        ("/digest", json!("f".repeat(64))),
        ("/lookup/generation", json!(2)),
        ("/lookup/warehouse", json!("East")),
        ("/lookup/quantity", json!(1)),
        ("/lookup/providerAccount", json!("inventory/other")),
    ] {
        let mut changed = authorized.clone();
        *changed.pointer_mut(field).unwrap() = value;
        bad.push((200, changed));
    }
    let count = bad.len();
    let replies = Mutex::new(bad);
    let url = site
        .protected(&bridge, &provider, move |path, _| {
            ensure!(path == OP, "unexpected claim or settlement");
            Ok(replies
                .lock()
                .unwrap()
                .pop()
                .unwrap_or_else(|| (200, authorized.clone())))
        })
        .await?;
    let client = site.client("gateway")?;
    for expected_calls in std::iter::repeat_n(0, count).chain(1..=3) {
        let response = client
            .post(&url)
            .json(&bridge.action("inventory.lookup@1", false)?)
            .send()
            .await?;
        assert!(matches!(response.status().as_u16(), 403 | 503));
        assert!(response.json::<Value>().await?.get("stock").is_none());
        assert_eq!(calls.load(SeqCst), expected_calls);
    }
    Ok(())
}

#[tokio::test]
async fn preflight_matches_the_served_trust_profile_without_creating_databases() -> Result<()> {
    use litek8s_actors::coordinator;
    let site = Site::new()?;
    let (addr, _, tls) = site.coordinator_tls()?;
    let mut transport: Value = serde_json::from_slice(&fs::read(&tls)?)?;
    let settings = site.config(
        "startup.json",
        json!({"profile":"management",
        "tenant":"shop-8","tlsConfig":tls,"database":"journal.db"}),
    )?;
    assert!(coordinator::preflight(&settings).is_err());
    transport.as_object_mut().unwrap().remove("internalListen");
    transport["enrollmentDb"] = json!("./journal.db");
    fs::write(&tls, transport.to_string())?;
    assert!(coordinator::preflight(&settings).is_err());
    transport["enrollmentDb"] = json!("owners.db");
    transport["serverKey"] = json!("operator.pem");
    fs::write(&tls, transport.to_string())?;
    assert!(coordinator::preflight(&settings).is_err());
    transport["serverKey"] = json!("key.pem");
    fs::write(&tls, transport.to_string())?;
    let preview = coordinator::preflight(&settings)?;
    assert_eq!(preview["transport"]["internalListener"], false);
    assert!(preview["transport"]["clientCaSha256"].is_string());
    for name in ["journal.db", "owners.db"] {
        assert!(!site.dir.path().join(name).exists());
    }
    let server = tokio::spawn(async move { coordinator::run(&settings).await });
    let stop = server.abort_handle();
    wait_ready(addr, server).await?;
    let mut view: Value = site
        .client("operator")?
        .get(format!("https://{addr}/v1alpha1/integrations"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    stop.abort();
    view.as_object_mut().unwrap().remove("locked");
    view.as_object_mut().unwrap().remove("owners");
    assert_eq!(preview, view);
    Ok(())
}
