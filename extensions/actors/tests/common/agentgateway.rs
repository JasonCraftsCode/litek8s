//! Requires the exact upstream release. Only loopback listeners and temporary
//! credentials are used. Never resolve a gateway from PATH or a cluster.
use super::*;
#[path = "direct_gateway.rs"]
mod direct;
#[path = "gateway_measurements.rs"]
mod measurements;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Agentgateway,
    Direct,
}
pub(super) static SITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

use std::{
    path::Path,
    process::{Child, Command, Stdio},
};

pub(super) struct Listener(pub(super) Child);
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) async fn launch(
    dir: &Path,
    proxy: SocketAddr,
    signer: SocketAddr,
    limited_probe: bool,
) -> Result<Listener> {
    let binary = PathBuf::from(
        std::env::var_os("ACTORS_AGENTGATEWAY")
            .context("set ACTORS_AGENTGATEWAY to a pinned release")?,
    )
    .canonicalize()?;
    let expected = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "90351959e1d9ebf8f78eec915ea15100ef1d90eac2cbae5bb764e55aba5ce945",
        ("linux", "x86_64") => "69ed119d794b772eaeab84e7384043a8557c3b336c7a1988284ad682549bb191",
        ("linux", "aarch64") => "c80655859647440468679f93644503860ac232016ebda57364db57cfc22c4a5e",
        _ => anyhow::bail!("unqualified gateway platform"),
    };
    ensure!(
        hex::encode(Sha256::digest(fs::read(&binary)?)) == expected,
        "unverified binary"
    );
    let gateway = Path::new(env!("CARGO_MANIFEST_DIR")).join("gateway");
    let config = dir.join("agentgateway.json");
    let script = r#"
from configure import listener, verify, render, main
from pathlib import Path
import contextlib,io,json,sys
binary,digest,folder,port,signer,limited=sys.argv[1:]
verify(Path(binary),digest)
site=json.loads(Path('../deploy/site.example.json').read_bytes())
site['placement'].update(clusterUid='cluster',namespaceUid='jobs')
site['executionMcp']=True
site['existingBridge']=render(site,'bridge')['startupConfig']
plan=Path(folder)/'site.json'
plan.write_text(json.dumps(site))
sys.argv=['configure.py','--site',str(plan),'--keys',folder,'--binary',binary,'--sha256',digest]
with contextlib.redirect_stdout(io.StringIO()) as output:
    main()
checked=json.loads(output.getvalue())
assert checked['gateways']['actors']['bindAddress']=='0.0.0.0'
assert checked['routes'][0]['backends'][0]['host']=='actors-gateway.actors-system.svc:19444'
assert len(checked['routes'])==2
cfg=listener(Path(folder),'127.0.0.1',int(port),int(signer),'inventory','actors-jobs',execution_mcp=True)
# A long refill interval makes the denial deterministic under slow test hosts.
if limited == 'true':
    cfg['routes'][0]['policies']['localRateLimit']=[dict(maxTokens=12,tokensPerFill=1,fillInterval='60s')]
print(json.dumps(cfg))
"#;
    let output = Command::new("python3")
        .current_dir(gateway)
        .args(["-B", "-c", script])
        .arg(&binary)
        .arg(expected)
        .arg(dir)
        .arg(proxy.port().to_string())
        .arg(signer.port().to_string())
        .arg(limited_probe.to_string())
        .output()?;
    ensure!(
        output.status.success(),
        "gateway renderer failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(&config, &output.stdout)?;
    let mut run = Command::new(binary);
    run.current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .arg("-f")
        .arg(config);
    let checked = run.arg("--validate-only").output()?;
    ensure!(
        checked.status.success(),
        "validation failed: {} {}",
        String::from_utf8_lossy(&checked.stderr),
        String::from_utf8_lossy(&checked.stdout)
    );
    let log = fs::File::create(dir.join("gateway.log"))?;
    let child = Command::new(run.get_program())
        .env_clear()
        .env("HOME", dir)
        .current_dir(dir)
        .args(["-f", "agentgateway.json"])
        .stdin(Stdio::null())
        .stderr(log.try_clone()?)
        .stdout(log)
        .spawn()?;
    ready(Listener(child), proxy).await
}

async fn ready(mut gateway: Listener, proxy: SocketAddr) -> Result<Listener> {
    timeout(Duration::from_secs(5), async {
        loop {
            ensure!(gateway.0.try_wait()?.is_none(), "gateway exited at startup");
            if TcpStream::connect(proxy).await.is_ok() {
                return Ok(gateway);
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("gateway did not bind")?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_gateway_to_private_inventory() -> Result<()> {
    let _serial = SITES.lock().await;
    exercise(false, Mode::Agentgateway, false).await?;
    exercise(true, Mode::Agentgateway, false).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compare_gateway_routes() -> Result<()> {
    ensure!(
        cfg!(all(actors_optimized_release, not(debug_assertions))),
        "measurements require an optimized --release build"
    );
    if std::env::var_os(direct::CHILD).is_some() {
        return direct::run().await;
    }
    let _serial = SITES.lock().await;
    let mut records = Vec::new();
    // Each exercise disposes the listener, its issuer and its entire site
    // before the other mode starts. Alternate ordering between pairs.
    for pair in 0..3 {
        let mut modes = [Mode::Agentgateway, Mode::Direct];
        if pair % 2 == 1 {
            modes.reverse();
        }
        for mode in modes {
            records.push(
                exercise(false, mode, true)
                    .await?
                    .context("missing route measurements")?,
            );
        }
    }
    for mode in [Mode::Agentgateway, Mode::Direct] {
        exercise(true, mode, false).await?;
    }
    println!(
        "ACTORS_GATEWAY_COMPARISON={}",
        measurements::report(records)?
    );
    Ok(())
}

#[path = "gateway_denials.rs"]
mod denials;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn compare_gateway_denials() -> Result<()> {
    let _serial = SITES.lock().await;
    let upstream = denials::exercise(Mode::Agentgateway).await?;
    let direct = denials::exercise(Mode::Direct).await?;
    ensure!(upstream == direct, "ingress denial coverage differs");
    println!("ACTORS_GATEWAY_DENIALS={upstream}");
    Ok(())
}

pub(super) fn configure_signing(site: &Site, bridge: &mut Bridge) -> Result<()> {
    let dir = site.dir.path();
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?.serialize_pem();
    fs::write(dir.join("signing.pem"), &key)?;
    bridge.signer = EncodingKey::from_ec_pem(key.as_bytes())?;
    let mut jwk = json!(Jwk::from_encoding_key(&bridge.signer, Algorithm::ES256)?);
    jwk["kid"] = json!("bridge");
    bridge.keys = json!({"keys":[jwk]});
    site.config("cluster-jwks.json", bridge.cluster.clone())?;
    Ok(())
}

pub(super) async fn start_signer(
    site: &Site,
    bridge: &Bridge,
    url: &str,
    signer: SocketAddr,
) -> Result<tokio::task::AbortHandle> {
    let dir = site.dir.path();
    let internal: Value = serde_json::from_slice(&fs::read(dir.join("coordinator-tls.json"))?)?;
    let endpoint = |url: &str, client: &str| json!({"url":url,"ca":"ca.pem","identity":format!("{client}.pem")});
    let mut leaf = site.enroll("agentgateway", "gateway")?;
    leaf["subject"] = json!("service/agentgateway");
    let tls = site.tls("bridge", signer, json!([leaf]))?;
    let pem = fs::read_to_string(dir.join("agentgateway.pem"))?;
    let (cert, key) = pem
        .split_once("-----BEGIN PRIVATE KEY-----")
        .context("expected PKCS#8")?;
    fs::write(dir.join("agentgateway.pem"), cert)?;
    fs::write(
        dir.join("agentgateway.key"),
        format!("-----BEGIN PRIVATE KEY-----{key}"),
    )?;
    for (input, output) in [
        ("ca.pem", "signer-ca.pem"),
        ("server.pem", "listener.pem"),
        ("key.pem", "listener.key"),
    ] {
        fs::copy(dir.join(input), dir.join(output))?;
    }
    let cfg=site.config("adapter.json",json!({"tlsConfig":tls,"tenant":"shop-8","gateway":"service/agentgateway",
        "executionMcp":true,"placement":bridge.assignment.placement,"clusterKeys":"cluster-jwks.json","signingKey":"signing.pem","keyId":"bridge",
        "coordinator":endpoint(&format!("https://{}",internal["internalListen"].as_str().unwrap()),"ready"),
        "connector":endpoint(url.strip_suffix(OP).context("expected connector route")?,"gateway")}))?;
    let adapter = tokio::spawn(async move { gateway::run(&cfg).await });
    let stop = adapter.abort_handle();
    wait_ready(signer, adapter).await?;
    Ok(stop)
}

pub(super) fn listener_directory(dir: &Path) -> Result<PathBuf> {
    let listener_dir = dir.join("listener");
    fs::create_dir(&listener_dir)?;
    for name in [
        "listener.pem",
        "listener.key",
        "agentgateway.pem",
        "agentgateway.key",
        "signer-ca.pem",
        "cluster-jwks.json",
    ] {
        fs::hard_link(dir.join(name), listener_dir.join(name))?;
    }
    Ok(listener_dir)
}

pub(super) async fn launch_direct(
    dir: &Path,
    proxy: SocketAddr,
    signer: SocketAddr,
    limited_probe: bool,
) -> Result<Listener> {
    ready(direct::spawn(dir, proxy, signer, limited_probe)?, proxy).await
}

/// Invalid but correctly signed tokens must fail even when the credential
/// used for the authorized request has just succeeded on this connection.
fn projection_probes(bridge: &mut Bridge) -> Result<Vec<String>> {
    let (key, keys) = super::key("cluster")?;
    let mut h = Header::new(Algorithm::ES256);
    h.kid = Some("cluster".into());
    let t = now();
    let c = json!({"iss":"https://kubernetes.default.svc.cluster.local",
        "aud":["litek8s.dev/agentgateway"],"nbf":t,"iat":t,"exp":t+600,
        "sub":"system:serviceaccount:actors-jobs:agent-a",
        "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":"agent-a","uid":"sa"},
            "pod":{"name":"agent-a-123","uid":"p"}},
        "litek8s.dev":{"route":"inventory","run":"r","attempt":"a","jobUid":"j"}});
    bridge.cluster = keys;
    bridge.projection = encode(&h, &c, &key)?;
    let mut probes = Vec::new();
    for (pointer, value) in [
        (
            "/aud",
            json!(["litek8s.dev/agentgateway", "another-audience"]),
        ),
        ("/litek8s.dev/route", json!("another-route")),
        ("/kubernetes.io/pod/uid", json!("another-pod")),
    ] {
        let mut claims = c.clone();
        *claims
            .pointer_mut(pointer)
            .context("projection fixture changed")? = value;
        probes.push(encode(&h, &claims, &key)?);
    }
    Ok(probes)
}

async fn exercise(withdraw: bool, mode: Mode, measure: bool) -> Result<Option<Value>> {
    let site = Site::new()?;
    let dir = site.dir.path();
    let inventory = site.inventory().await?;
    let proxy = free_port()?;
    let signer = free_port()?;
    let mut bridge = Bridge::new()?;
    let invalid = projection_probes(&mut bridge)?;
    configure_signing(&site, &mut bridge)?;
    let journal = Journal::open(&dir.join("orders.db"))?;
    let mut authority = Authority::fixture(
        &serde_json::from_str::<Value>(CASES)?["fixture"],
        Engine::Cel,
    )?;
    if withdraw {
        authority.users.remove("user/ana");
        authority
            .groups
            .insert("group/trial".into(), ["user/ana".into()].into());
        authority.shared.insert("group/trial".into());
        ensure!(authority.can_invoke("user/ana"), "missing group membership");
    }
    journal.enroll(&authority)?;
    let writer = Arc::new(Mutex::new(journal));
    let db = writer.clone();
    let url = site
        .protected(&bridge, &inventory, move |path, body| {
            db.lock().unwrap().write("shop-8", now(), |s| {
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
                ensure!(
                    path.ends_with("/receipts") && s.receipt(&mut op, &body)?,
                    "unexpected receipt"
                );
                Ok((200, op.status()))
            })
        })
        .await?;
    let stop = start_signer(&site, &bridge, &url, signer).await?;
    let listener_dir = listener_directory(dir)?;
    let started = Instant::now();
    let listener = match mode {
        Mode::Agentgateway => launch(&listener_dir, proxy, signer, true).await?,
        Mode::Direct => launch_direct(&listener_dir, proxy, signer, true).await?,
    };
    let startup = started.elapsed();
    let sample = if measure {
        sleep(Duration::from_millis(120)).await;
        Some(measurements::sample(listener.0.id())?)
    } else {
        None
    };
    let client = site.client("ready")?;
    let target = format!("https://{proxy}{OP}");
    let submit = || client.post(&target).bearer_auth(&bridge.projection);
    let status = json!({"attempt":"a"});
    for call in [
        client.post(&target),
        client.post(&target).bearer_auth("wrong"),
    ] {
        let response = call.json(&status).send().await?;
        ensure!(
            matches!(response.status().as_u16(), 401 | 403),
            "missing token accepted: {}",
            response.status()
        );
    }
    let first = Instant::now();
    let ready = submit()
        .header("x-actor", "fake")
        .header("impersonate-user", "untrusted")
        .json(&status)
        .send()
        .await?;
    ensure!(
        ready.status() == 200,
        "gateway readiness status {}",
        ready.status()
    );
    assert_eq!(ready.json::<Value>().await?, json!({"ready":true}));
    let readiness = first.elapsed();
    if withdraw {
        for token in invalid {
            let code = client
                .post(&target)
                .bearer_auth(token)
                .json(&status)
                .send()
                .await?
                .status();
            ensure!(
                matches!(code.as_u16(), 401 | 403),
                "invalid signed projection accepted or throttled: {code}"
            );
        }
        let old_tls = Client::builder()
            .tls_certs_only([Certificate::from_pem(&fs::read(dir.join("ca.pem"))?)?])
            .tls_version_max(reqwest::tls::Version::TLS_1_2)
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(3))
            .build()?;
        ensure!(
            old_tls.post(&target).json(&status).send().await.is_err(),
            "listener accepted TLS 1.2"
        );
        for request in [
            client.get(&target),
            client.post(format!("https://{proxy}/unapproved")),
        ] {
            ensure!(
                request
                    .bearer_auth(&bridge.projection)
                    .json(&status)
                    .send()
                    .await?
                    .status()
                    .is_client_error(),
                "unapproved route or method"
            );
        }
    }
    let forged = json!({"attempt":"a","projection":bridge.projection,"request":status});
    assert_eq!(submit().json(&forged).send().await?.status(), 403);
    let direct = client
        .post(format!("https://{signer}{OP}"))
        .bearer_auth(&bridge.projection)
        .json(&status)
        .send()
        .await?;
    assert!(direct.status().is_client_error());
    let bypass = client
        .post(&url)
        .bearer_auth(&bridge.projection)
        .json(&status)
        .send()
        .await?;
    ensure!(bypass.status().is_client_error(), "direct connector bypass");
    // A valid proxy session and previously accepted JWT cannot survive
    // withdrawal at the independent signer.
    let (_, rotated) = super::key("cluster")?;
    site.config("cluster-jwks.json", rotated)?;
    assert_eq!(submit().json(&status).send().await?.status(), 403);
    site.config("cluster-jwks.json", bridge.cluster.clone())?;
    let mut request = bridge.signed(false)?;
    request.as_object_mut().unwrap().remove("assertion");
    // Withdraw the request-signing key at the connector independently.
    // Restoring the pinned key must be required before the first proposal.
    let (_, replacement) = super::key("bridge")?;
    site.config("gateway.json", replacement)?;
    assert_eq!(submit().json(&request).send().await?.status(), 403);
    site.config("gateway.json", bridge.keys.clone())?;
    let first = Instant::now();
    let proposed = submit().json(&request).send().await?;
    assert_eq!(proposed.status(), 202);
    proposed.bytes().await?;
    let pending_time = first.elapsed();
    let pending = submit()
        .json(&request)
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(pending["operationId"], "op41");
    let rpc_url = format!("https://{proxy}/v1alpha1/mcp");
    let rpc = |method: &str, params: Value| {
        client
            .post(&rpc_url)
            .header("mcp-protocol-version", "2025-06-18")
            .header("accept", "application/json, text/event-stream")
            .bearer_auth(&bridge.projection)
            .json(&json!({"jsonrpc":"2.0","id":37,"method":method,"params":params}))
    };
    let init = rpc(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"private-trial","version":"1"}}),
    )
    .send()
    .await?
    .error_for_status()?
    .json::<Value>()
    .await?;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let tools = rpc("tools/list", json!({}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(
        tools["result"]["tools"][0]["inputSchema"]["properties"]["action"]["enum"],
        json!(["inventory.reserve@1"])
    );
    let call = |args: &Value| {
        rpc(
            "tools/call",
            json!({"name":"inventory_action","arguments":args}),
        )
    };
    let mut args = request["proposal"].clone();
    let replay = call(&args)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let result = &replay["result"];
    assert_eq!(
        result["structuredContent"]["operationId"],
        pending["operationId"]
    );
    assert_eq!(result["structuredContent"]["status"], "pending");
    assert_eq!(result["isError"], false);
    assert_eq!(
        result["content"][0]["text"],
        result["structuredContent"].to_string()
    );
    let current = |id: i64, method: &str, mut params: Value, version: &str| {
        let mut req = client
            .post(&rpc_url)
            .header("mcp-protocol-version", version)
            .header("mcp-method", method)
            .header("accept", "application/json, text/event-stream")
            .bearer_auth(&bridge.projection);
        if let Some(name) = params["name"].as_str() {
            req = req.header("mcp-name", name);
        }
        params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientInfo":{"name":"synthetic","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":{}});
        req.json(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
    };
    const MODERN: &str = "2026-07-28";
    let discover = current(1, "server/discover", json!({}), MODERN)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(
        discover["result"]["supportedVersions"],
        json!([MODERN, "2025-06-18"])
    );
    let current_tools = current(2, "tools/list", json!({}), MODERN)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert!(
        current_tools["result"]["tools"][0]["inputSchema"]["properties"]
            .get("operationId")
            .is_none()
    );
    let mut round = json!({"name":"inventory_action","arguments":args});
    let interrupted = current(3, "tools/call", round.clone(), MODERN)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(interrupted["result"]["resultType"], "input_required");
    round["requestState"] = interrupted["result"]["requestState"].clone();
    assert!(round["requestState"].is_string());
    let mut invalid = round.clone();
    invalid["requestState"] = json!(format!("{}x", round["requestState"].as_str().unwrap()));
    for request in [
        current(4, "tools/call", invalid, MODERN),
        current(3, "tools/call", round.clone(), MODERN),
    ] {
        assert_eq!(
            request.send().await?.json::<Value>().await?["error"]["code"],
            -32602
        );
    }
    assert_eq!(
        current(5, "tools/call", round.clone(), "2025-06-18")
            .send()
            .await?
            .status(),
        400
    );
    // Live permission is checked between rounds. A key trusted when the
    // request started is insufficient for a continuation.
    let (_, revoked) = super::key("cluster")?;
    site.config("cluster-jwks.json", revoked)?;
    assert_eq!(
        current(6, "tools/call", round.clone(), MODERN)
            .send()
            .await?
            .status(),
        403
    );
    site.config("cluster-jwks.json", bridge.cluster.clone())?;
    let mut swapped = args.clone();
    swapped["arguments"]["quantity"] = json!(1);
    assert_eq!(
        call(&swapped).send().await?.json::<Value>().await?["error"]["code"],
        -32602
    );
    assert_eq!(
        rpc("tools/list", json!({}))
            .header("origin", "https://forged.test")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        rpc("tools/list", json!({}))
            .header("mcp-session-id", "unexpected")
            .send()
            .await?
            .status(),
        403
    );
    if withdraw {
        let oversized = client
            .post(&rpc_url)
            .header("mcp-protocol-version", "2025-06-18")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .bearer_auth(&bridge.projection)
            .body(vec![b' '; 65537])
            .send()
            .await?;
        ensure!(
            oversized.status() == 413,
            "oversize request accepted: {}",
            oversized.status()
        );
    }
    writer.lock().unwrap().write("shop-8", now(), |s| {
        let mut op = s.get("op41")?;
        let (rev, digest) = (op.revision, op.digest.clone());
        ensure!(
            s.decide(&mut op, "user/lee", rev, &digest, "approve", true)?,
            "independent approval"
        );
        Ok(())
    })?;
    if withdraw {
        writer.lock().unwrap().write("shop-8", now(), |s| {
            s.a.groups.remove("group/trial");
            s.a.revision_of_grants += 1;
            ensure!(!s.a.can_invoke("user/ana"), "unexpected direct access");
            Ok(())
        })?;
        let denied = current(7, "tools/call", round, MODERN)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        let status = &denied["result"]["structuredContent"]["status"];
        ensure!(
            matches!(
                status.as_str(),
                Some("denied" | "suspended" | "conflict" | "unavailable")
            ),
            "unexpected revoked status {status}"
        );
        writer.lock().unwrap().write("shop-8", now(), |s| {
            assert_eq!(s.balance("op41")?["claims"], 0);
            assert_eq!(s.balance("op41")?["spentMicros"], 0);
            Ok(())
        })?;
        // Neither outer listener can switch to the connector or inventory
        // directly when its mandatory mTLS signer disappears.
        stop.abort();
        timeout(Duration::from_secs(2), async {
            while !stop.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let failed = submit().json(&json!({"attempt":"a"})).send().await?;
        ensure!(
            failed.status().is_server_error(),
            "mandatory signer bypassed: {}",
            failed.status()
        );
        drop(listener);
        ensure!(
            submit().json(&json!({"attempt":"a"})).send().await.is_err(),
            "listener failover"
        );
        return Ok(None);
    }
    let first = Instant::now();
    let done = current(7, "tools/call", round.clone(), MODERN)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let settled_time = first.elapsed();
    assert_eq!(done["result"]["resultType"], "complete");
    assert_eq!(done["result"]["structuredContent"]["status"], "completed");
    let resumed = current(8, "tools/call", round.clone(), MODERN)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(resumed["result"], done["result"]);
    args["operationId"] = json!("op41");
    let issued = call(&args)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(issued["result"]["structuredContent"]["status"], "completed");
    request["operationId"] = json!("op41");
    let settled = submit()
        .json(&request)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(settled["status"], "completed");
    assert_eq!(settled, done["result"]["structuredContent"]);
    assert_eq!(issued["result"]["structuredContent"], settled);
    assert!(settled.get("assertion").is_none());
    writer.lock().unwrap().write("shop-8", now(), |s| {
        assert_eq!(
            s.balance("op41")?,
            json!({"claims":1,"heldMicros":0,"spentMicros":42,"heldUnits":0,"settledUnits":3})
        );
        Ok(())
    })?;
    Queue::cancel(&bridge.db.lock().unwrap(), "shop-8", "r")?;
    assert_eq!(rpc("tools/list", json!({})).send().await?.status(), 403);
    assert_eq!(call(&args).send().await?.status(), 403);
    assert_eq!(
        current(9, "tools/call", round, MODERN)
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(submit().json(&status).send().await?.status(), 403);
    let mut throttled = false;
    // The rotated JWKS file may have reloaded the listener and reset its bucket.
    for _ in 0..40 {
        if submit().json(&status).send().await?.status() == 429 {
            throttled = true;
            break;
        }
    }
    ensure!(throttled, "missing listener rate limit");
    let measured = if let Some(before) = sample {
        Some(measurements::record(
            mode,
            before,
            measurements::sample(listener.0.id())?,
            [startup, readiness, pending_time, settled_time],
        )?)
    } else {
        None
    };
    drop(listener);
    assert!(submit().json(&status).send().await.is_err());
    stop.abort();
    ensure!(
        !fs::read_to_string(listener_dir.join("gateway.log"))?.contains(&bridge.projection),
        "projection in logs"
    );
    Ok(measured)
}
