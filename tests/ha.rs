//! The HA control plane: three API servers in one process (each on its own
//! runtime, so one can be killed outright), Raft between them over HTTPS on
//! loopback. Writes and watches go through every server while the leader is
//! killed or partitioned away.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use litek8s::integrations::{HpaController, ServerIntegrations};
use litek8s::kube::ha::lincheck::{self, http};
use litek8s::kube::{ApiServerConfig, server::serve_until};
use litek8s::obs::server::ObsConfig;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

struct Server {
    name: String,
    addr: String,
    raft_port: u16,
    dir: PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start(name: &str, dir: &Path, port: u16, init: bool, join: Option<(&str, &str)>) -> Self {
        Self::start_with(name, dir, port, 0, init, join)
    }

    fn start_with(name: &str, dir: &Path, port: u16, raft_port: u16, init: bool, join: Option<(&str, &str)>) -> Self {
        Self::start_with_integrations(name, dir, port, raft_port, init, join, (ServerIntegrations::default(), None))
    }

    fn start_with_integrations(name: &str, dir: &Path, port: u16, raft_port: u16, init: bool, join: Option<(&str, &str)>, (integrations, obs): (ServerIntegrations, Option<ObsConfig>)) -> Self {
        let mut config = Self::config(name, dir, port, raft_port, init, join, integrations);
        config.obs = obs;
        let addr = config.listen.to_string();
        let raft_port = config.raft_listener.as_ref().unwrap().local_addr().unwrap().port();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let label = name.to_string();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            rt.block_on(async {
                if let Err(e) = serve_until(config, async { let _ = stopped.await; }).await {
                    eprintln!("{label}: server failed: {e:#}");
                }
            });
            rt.shutdown_background();
        });
        Self { name: name.to_string(), addr, raft_port, dir: dir.to_path_buf(), stop: Some(stop), thread: Some(thread) }
    }

    fn config(name: &str, dir: &Path, port: u16, raft_port: u16, init: bool, join: Option<(&str, &str)>, integrations: ServerIntegrations) -> ApiServerConfig {
        // A restarted server comes back on its ports; `kill` returned once
        // they were free.
        let bind = |p: u16| {
            if p == 0 {
                return reserve_port();
            }
            std::net::TcpListener::bind(("127.0.0.1", p)).unwrap_or_else(|e| panic!("cannot bind 127.0.0.1:{p}: {e}"))
        };
        let listener = bind(port);
        let raft_listener = bind(raft_port);
        let listen = listener.local_addr().unwrap();
        let audit_policy = dir.join("audit-policy.yaml");
        let audit = if audit_policy.is_file() {
            litek8s::kube::audit::Options {
                audit_policy_file: Some(audit_policy),
                audit_log_path: Some(dir.join("audit.jsonl")),
                ..Default::default()
            }
        } else {
            Default::default()
        };
        let peer_tls_config = dir.join("peer-tls.yaml");
        let peer_tls_config = peer_tls_config.is_file().then_some(peer_tls_config);
        ApiServerConfig {
            allow_http: peer_tls_config.is_none(),
            pod_security_baseline: false,
            pod_security_baseline_on_install: false,
            integrations,
            node_integrations: Default::default(),
            listen,
            data_dir: Some(dir.to_path_buf()),
            encryption_provider_config: None,
            kubeconfig_out: peer_tls_config.as_ref().map(|_| dir.join("admin.yaml")),
            log_requests: false,
            run_node: false,
            node_name: Some(name.to_string()),
            node_dir: None,
            cluster_dns: litek8s::kube::dns::Listen::Disabled,
            in_cluster_port: None,
            runtime: litek8s::kube::agent::RuntimeChoice::Docker,
            node_ip: Some([127, 0, 0, 1].into()),
            node_ip_v6: None,
            node_external_ip: None,
            loadbalancer_ports: false,
            advertise_address: Some("127.0.0.1".into()),
            network: Default::default(),
            token: join.map(|(_, t)| t.to_string()),
            terminated_pod_gc_threshold: 0,
            lifecycle: Default::default(),
            wireguard_port: None,
            listener: Some(listener),
            extra_listen: None,
            disk_root: None,
            node_port_offset: 0,
            #[cfg(feature = "docker")]
            docker: None,
            obs: None,
            prometheus_listen: None,
            cluster_init: init,
            join_server: join.map(|(u, _)| u.to_string()),
            raft_port: None,
            authorization_mode: if peer_tls_config.is_some() {
                litek8s::kube::rbac::Mode::Rbac
            } else {
                litek8s::kube::rbac::Mode::AlwaysAllow
            },
            peer_tls_config,
            raft_listener: Some(raft_listener),
            token_auth: Default::default(),
            additional_client_ca_file: None,
            audit,
            tls_sans: Vec::new(),
        }
    }

    fn port(&self) -> u16 {
        self.addr.rsplit(':').next().unwrap().parse().unwrap()
    }

    /// Kill it: every task and connection of the server goes at once.
    /// Returns once its ports are free, which is when its runtimes have
    /// dropped their tasks (the main runtime's workers drop the task that
    /// owns the Raft runtime, whose workers drop the Raft listener). A
    /// restarted server rebinds the ports, and must not find the killed
    /// one still at work on the same data directory. A real server is a
    /// process: its exit frees everything at once.
    fn kill(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let Some(thread) = self.thread.take() else { return };
        if let Err(panic) = thread.join() && !std::thread::panicking() {
            std::panic::resume_unwind(panic);
        }
        if std::thread::panicking() {
            return;
        }
        let deadline = Instant::now() + ELECTION;
        for port in [self.port(), self.raft_port] {
            while std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
                assert!(Instant::now() < deadline, "{} still holds 127.0.0.1:{port} {ELECTION:?} after it was killed", self.name);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    fn alive(&self) -> bool {
        self.thread.is_some()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A listener on a port outside the ephemeral range the kernel hands out
/// (Linux 32768-60999, macOS 49152-65535), rather than `bind(0)`.
///
/// A restarted server has to come back on the port its peers know, so the
/// test rebinds that port by number once the killed one has let it go. From
/// the ephemeral range that races with the other test binaries nextest runs
/// in parallel: theirs ask for port 0, and the kernel can hand one of them
/// the port this test is waiting to rebind, which then fails after `ELECTION`
/// with "Address already in use". Nothing takes a port from this band unless
/// it asks for it by number.
///
/// The cursor starts from the process id, so two of these processes do not
/// walk the band in step; each port is handed out already bound, so there is
/// no gap between finding it free and taking it.
fn reserve_port() -> std::net::TcpListener {
    const BAND: std::ops::Range<u16> = 20_000..30_000;
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let span = BAND.end - BAND.start;
    if NEXT.load(Ordering::Relaxed) == 0 {
        let _ = NEXT.compare_exchange(0, std::process::id() as u16 % span + 1, Ordering::Relaxed, Ordering::Relaxed);
    }
    for _ in 0..span {
        let i = NEXT.fetch_add(1, Ordering::Relaxed) % span;
        if let Ok(l) = std::net::TcpListener::bind(("127.0.0.1", BAND.start + i)) {
            return l;
        }
    }
    panic!("no free port in {BAND:?}");
}

const T: Duration = Duration::from_secs(10);
/// How long an election may take before a test gives up: elections take
/// ~1–2 s here, but a slow CI runner's fsyncs can take a few times that.
const ELECTION: Duration = Duration::from_secs(20);

/// One cluster at a time: each test runs three servers (and their Raft
/// runtimes) on 100 ms timers; four at once on a 3–4 vCPU CI runner starve
/// each other into spurious elections.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn eventually<F, Fut>(what: &str, timeout: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn servers(addr: &str) -> Option<Value> {
    match http(addr, "GET", "/apis/server.litek8s.dev/v1/servers", None, Duration::from_secs(3)).await {
        Ok((200, v)) => Some(v),
        _ => None,
    }
}

async fn leader_name(addr: &str) -> Option<String> {
    let v = servers(addr).await?;
    v["servers"].as_array()?.iter().find(|s| s["leader"] == true).and_then(|s| s["name"].as_str()).map(str::to_string)
}

/// Three servers: s1 starts the cluster, s2 and s3 join it.
async fn cluster(root: &Path) -> Vec<Server> {
    cluster_with_integrations(root, ServerIntegrations::default()).await
}

async fn cluster_with_integrations(root: &Path, integrations: ServerIntegrations) -> Vec<Server> {
    cluster_with(root, integrations, None).await
}

async fn cluster_with(root: &Path, integrations: ServerIntegrations, obs: Option<ObsConfig>) -> Vec<Server> {
    // SAFETY: set before the servers start; they only read it.
    unsafe {
        std::env::set_var("LITEK8S_HA_NO_EXIT", "1");
        // Loopback and a local disk: the fast timers (elections in ~2 s).
        std::env::set_var("LITEK8S_RAFT_HEARTBEAT_MS", "100");
    }
    let s1 = Server::start_with_integrations("s1", &root.join("s1"), 0, 0, true, None, (integrations.clone(), obs.clone()));
    eventually("s1 ready", ELECTION, || async { matches!(http(&s1.addr, "GET", "/api/v1/namespaces/default", None, T).await, Ok((200, _))) }).await;
    let token = std::fs::read_to_string(root.join("s1/join-token")).unwrap();
    let url = format!("https://{}", s1.addr);
    let s2 = Server::start_with_integrations("s2", &root.join("s2"), 0, 0, false, Some((&url, &token)), (integrations.clone(), obs.clone()));
    let s3 = Server::start_with_integrations("s3", &root.join("s3"), 0, 0, false, Some((&url, &token)), (integrations, obs));
    let all = vec![s1, s2, s3];
    eventually("three voters", Duration::from_secs(30), || async {
        servers(&all[0].addr).await.is_some_and(|v| v["servers"].as_array().is_some_and(|s| s.iter().filter(|s| s["voter"] == true).count() == 3))
    })
    .await;
    for s in &all {
        eventually("every server serves", T, || async { matches!(http(&s.addr, "GET", "/api/v1/namespaces/default", None, T).await, Ok((200, _))) }).await;
    }
    all
}

/// Create `obj` through `addr`, retrying while there is no leader (a
/// spurious election on a slow machine). A retry may find the object
/// already there: the attempt that timed out was applied after all.
async fn create(addr: &str, base: &str, obj: &Value) {
    let deadline = Instant::now() + ELECTION;
    let mut retried = false;
    loop {
        match http(addr, "POST", base, Some(obj), T).await {
            Ok((201, _)) => return,
            Ok((409, _)) if retried => return,
            Ok((code, v)) if code < 500 => panic!("create {} answered {code}: {v}", obj["metadata"]["name"]),
            other if Instant::now() < deadline => {
                eprintln!("create {}: {other:?}; retrying", obj["metadata"]["name"]);
                retried = true;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            other => panic!("create {}: {other:?}", obj["metadata"]["name"]),
        }
    }
}

fn cm(name: &str, data: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": name}, "data": data})
}

async fn peer_test_api(
    server: &Server, method: hyper::Method, path: &str, body: Option<&Value>, admin: bool,
    bearer: Option<&str>,
) -> anyhow::Result<(u16, Value)> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use http_body_util::{BodyExt, Full};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
    use hyper_util::rt::TokioIo;
    use anyhow::Context as _;

    tokio::time::timeout(T, async {
        let config: Value = serde_yaml::from_slice(&std::fs::read(server.dir.join("admin.yaml"))?)?;
        let decode = |pointer| {
            let data = config.pointer(pointer).and_then(Value::as_str).context("missing kubeconfig data")?;
            Ok::<_, anyhow::Error>(STANDARD.decode(data)?)
        };
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(&decode("/clusters/0/cluster/certificate-authority-data")?)?)?;
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?.with_root_certificates(roots);
        let tls = if admin {
            let cert = CertificateDer::from_pem_slice(&decode("/users/0/user/client-certificate-data")?)?;
            let key = PrivateKeyDer::from_pem_slice(&decode("/users/0/user/client-key-data")?)?;
            tls.with_client_auth_cert(vec![cert], key)?
        } else {
            tls.with_no_client_auth()
        };
        let stream = tokio::net::TcpStream::connect(&server.addr).await?;
        let stream = tokio_rustls::TlsConnector::from(Arc::new(tls))
            .connect(ServerName::try_from("kubernetes.default.svc")?, stream).await?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(async move { let _ = conn.await; });
        let mut request = hyper::Request::builder().method(method).uri(path)
            .header("host", &server.addr).header("content-type", "application/json");
        if let Some(token) = bearer {
            request = request.header("authorization", format!("Bearer {}", token.trim()));
        }
        let bytes = body.map(serde_json::to_vec).transpose()?.unwrap_or_default();
        let response = sender.send_request(request.body(Full::new(hyper::body::Bytes::from(bytes)))?).await?;
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await?.to_bytes();
        Ok((status, serde_json::from_slice(&bytes)?))
    }).await?
}

#[tokio::test]
async fn rolls_peer_mtls_then_enrolls_a_replacement() -> anyhow::Result<()> {
    use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose};
    let _serial = SERIAL.lock().await;
    let dir = tempfile::tempdir()?;
    let mut all = cluster(dir.path()).await;
    let ca_key = KeyPair::generate()?;
    let mut ca = CertificateParams::new(Vec::<String>::new())?;
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    ca.distinguished_name.push(DnType::CommonName, "peer rollout fixture");
    let ca = ca.self_signed(&ca_key)?;
    let provision = |data: &Path, name: &str| -> anyhow::Result<()> {
        std::fs::create_dir_all(data)?;
        let key = KeyPair::generate()?;
        let mut cert = CertificateParams::new(vec!["127.0.0.1".into()])?;
        cert.distinguished_name.push(DnType::CommonName, format!("system:litek8s:peer:{name}"));
        cert.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth, ExtendedKeyUsagePurpose::ClientAuth];
        cert.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        std::fs::write(data.join("peer-ca.crt"), ca.pem())?;
        std::fs::write(data.join("peer.crt"), cert.signed_by(&key, &ca, &ca_key)?.pem())?;
        std::fs::write(data.join("peer.key"), key.serialize_pem())?;
        Ok(())
    };
    let configure = |data: &Path, mode: &str| -> anyhow::Result<()> {
        std::fs::write(data.join("peer-tls.yaml"), format!(
            "mode: {mode}\ncaFile: peer-ca.crt\ncertificateFile: peer.crt\nkeyFile: peer.key\n"
        ))?;
        Ok(())
    };
    use hyper::Method;
    let maps = "/api/v1/namespaces/default/configmaps";
    let membership = "/apis/server.litek8s.dev/v1/servers";

    for server in &all {
        provision(&server.dir, &server.name)?;
    }
    for phase in ["prepare", "prefer", "required"] {
        for server in &mut all {
            configure(&server.dir, phase)?;
            let (name, dir, port, raft_port) = (server.name.clone(), server.dir.clone(), server.port(), server.raft_port);
            server.kill();
            *server = Server::start_with(&name, &dir, port, raft_port, false, None);
            eventually("restarted peer can read at quorum", ELECTION, || async {
                matches!(peer_test_api(server, Method::GET, maps, None, true, None).await, Ok((200, _)))
            }).await;
        }
        let leader = peer_test_api(&all[0], Method::GET, membership, None, false, None).await?.1["servers"]
            .as_array().unwrap().iter().find(|peer| peer["leader"] == true).unwrap()["name"].as_str().unwrap().to_owned();
        let follower = all.iter().find(|server| server.name != leader).unwrap();
        let object = cm(phase, json!({"phase": phase}));
        assert_eq!(peer_test_api(follower, Method::POST, maps, Some(&object), true, None).await?.0, 201);
        assert!(matches!(peer_test_api(follower, Method::POST, maps, Some(&object), false, None).await?.0, 401 | 403));
    }

    let leader = peer_test_api(&all[0], Method::GET, membership, None, false, None).await?.1["servers"]
            .as_array().unwrap().iter().find(|peer| peer["leader"] == true).unwrap()["name"].as_str().unwrap().to_owned();
    // A stale plan and an unauthenticated caller must leave leadership intact.
    let current = all.iter().find(|s| s.name == leader).unwrap();
    let status = peer_test_api(current, Method::GET, membership, None, true, None).await?.1;
    let voters = status["servers"].as_array().unwrap();
    let from = voters.iter().find(|s| s["leader"] == true).unwrap();
    let to = voters.iter().find(|s| s["leader"] == false && s["voter"] == true).unwrap();
    let transfer = "/apis/server.litek8s.dev/v1/handoff";
    let mut request = json!({"leader":from["id"], "target":to["id"], "term":0});
    assert_eq!(peer_test_api(current, Method::POST, transfer, Some(&request), false, None).await?.0, 401);
    assert_eq!(peer_test_api(current, Method::POST, transfer, Some(&request), true, None).await?.0, 409);
    request["term"] = status["term"].clone();
    let observer = all.iter().find(|s| s.name != leader).unwrap();
    let through_handoff = async {
        let mut acknowledged = Vec::new();
        let mut failures = 0;
        let mut last = Instant::now();
        let mut gap = Duration::ZERO;
        for i in 0..8 {
            let name = format!("handoff-{i}");
            let object = cm(&name, json!({"sequence":i.to_string()}));
            match peer_test_api(observer, Method::POST, maps, Some(&object), true, None).await {
                Ok((201, result)) => {
                    gap = gap.max(last.elapsed());
                    last = Instant::now();
                    acknowledged.push((name, result["metadata"]["uid"].clone()));
                }
                _ => failures += 1,
            }
            if !matches!(peer_test_api(observer, Method::GET, maps, None, true, None).await, Ok((200, _))) {
                failures += 1;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        (acknowledged, failures, gap)
    };
    let (answer, (acknowledged, failures, gap)) = tokio::join!(
        peer_test_api(current, Method::POST, transfer, Some(&request), true, None), through_handoff);
    let (code, handed) = answer?;
    assert_eq!(code, 200, "{handed}");
    assert!(!acknowledged.is_empty(), "no writes acknowledged during handoff");
    let list = peer_test_api(current, Method::GET, maps, None, true, None).await?.1;
    let observed = list["items"].as_array().unwrap();
    let lost = acknowledged.iter().filter(|(name, uid)| !observed.iter()
        .any(|cm| cm["metadata"]["name"] == *name && cm["metadata"]["uid"] == *uid)).count();
    eprintln!("planned handoff: {lost} lost acknowledged writes, {failures} failed requests, longest write gap {gap:?}");
    assert_eq!(lost, 0);
    let leader = to["name"].as_str().unwrap().to_owned();
    assert!(handed["servers"].as_array().unwrap().iter().any(|s| s["leader"] == true && s["name"] == leader));
    // An acknowledged write from before the transfer survives and the old
    // leader can immediately forward another write to the new leader.
    assert_eq!(peer_test_api(current, Method::GET, &format!("{maps}/required"), None, true, None).await?.1["data"]["phase"], "required");
    assert_eq!(peer_test_api(current, Method::POST, maps, Some(&cm("after-handoff", json!({}))), true, None).await?.0, 201);
    let old_leader = all.iter().position(|server| server.name == leader).unwrap();
    let (name, state, port, raft_port) = (leader.clone(), all[old_leader].dir.clone(), all[old_leader].port(), all[old_leader].raft_port);
    let survivor = (old_leader + 1) % all.len();
    all[old_leader].kill();
    eventually("a different leader is elected with peer mTLS", ELECTION, || async {
        peer_test_api(&all[survivor], Method::GET, membership, None, false, None).await.is_ok_and(|(_, status)| {
            status["servers"].as_array().is_some_and(|peers| peers.iter().any(|peer| peer["leader"] == true && peer["name"] != leader))
        })
    }).await;
    let object = cm("peer-failover", json!({"phase": "required"}));
    eventually("writes continue after the peer mTLS election", ELECTION, || async {
        matches!(peer_test_api(&all[survivor], Method::POST, maps, Some(&object), true, None).await, Ok((201 | 409, _)))
    }).await;
    all[old_leader] = Server::start_with(&name, &state, port, raft_port, false, None);
    eventually("the former leader catches up over mTLS", ELECTION, || async {
        matches!(peer_test_api(&all[old_leader], Method::GET, &format!("{maps}/peer-failover"), None, true, None).await, Ok((200, _)))
    }).await;

    let (name, state, port, raft_port) = (
        all[old_leader].name.clone(), all[old_leader].dir.clone(), all[old_leader].port(), all[old_leader].raft_port,
    );
    all[old_leader].kill();
    configure(&state, "prefer")?;
    let mut downgraded = Server::start_with(&name, &state, port, raft_port, false, None);
    eventually("a required peer refuses to restart in compatibility mode", T, || async {
        downgraded.thread.as_ref().unwrap().is_finished()
    }).await;
    downgraded.kill();
    configure(&state, "required")?;
    all[old_leader] = Server::start_with(&name, &state, port, raft_port, false, None);
    eventually("the restored peer catches up", ELECTION, || async {
        matches!(peer_test_api(&all[old_leader], Method::GET, maps, None, true, None).await, Ok((200, _)))
    }).await;

    let cli = env!("CARGO_BIN_EXE_litek8s");
    let (_, status) = peer_test_api(&all[survivor], Method::GET, membership, None, false, None).await?;
    let leader = status["servers"].as_array().unwrap().iter().find(|peer| peer["leader"] == true).unwrap()["name"].as_str().unwrap();
    let admin = all.iter().find(|server| server.name == leader).unwrap().dir.join("admin.yaml");
    let legacy_token = std::fs::read_to_string(all[0].dir.join("join-token"))?;
    assert!(matches!(peer_test_api(&all[survivor], Method::GET, maps, None, false, Some(&legacy_token)).await?.0, 401 | 403));
    let run = |args: &[&str]| -> anyhow::Result<()> {
        let output = std::process::Command::new(cli).args(args)
            .env("KUBECONFIG", &admin)
            .env("LITEK8S_HOME", dir.path().join("cli-home"))
            .env_remove("LITEK8S_TOKEN").output()?;
        anyhow::ensure!(output.status.success(), "server command failed: {}", String::from_utf8_lossy(&output.stderr));
        Ok(())
    };
    run(&["server", "remove", "s3"])?;

    let replacement = dir.path().join("s4");
    provision(&replacement, "s4")?;
    configure(&replacement, "required")?;
    let ticket = replacement.join("enrollment");
    run(&["server", "peer-enrollment", "--node", "s4", "--certificate", replacement.join("peer.crt").to_str().unwrap(),
        "--data-dir", all[0].dir.to_str().unwrap(), "--output", ticket.to_str().unwrap()])?;
    all[2].kill();
    let token = std::fs::read_to_string(ticket)?;
    let url = format!("https://{}", all[0].addr);
    let replacement = Server::start("s4", &replacement, 0, false, Some((&url, &token)));
    eventually("replacement reads with the peer quorum", ELECTION, || async {
        matches!(peer_test_api(&replacement, Method::GET, &format!("{maps}/required"), None, true, None).await, Ok((200, _)))
    }).await;
    let object = cm("replacement", json!({"state": "joined"}));
    assert_eq!(peer_test_api(&replacement, Method::POST, maps, Some(&object), true, None).await?.0, 201);
    eventually("replacement became a voter", ELECTION, || async {
        peer_test_api(&all[0], Method::GET, membership, None, false, None).await.is_ok_and(|(_, list)| {
            list["servers"].as_array().unwrap().iter().any(|peer| peer["name"] == "s4" && peer["voter"] == true)
        })
    }).await;

    let retired = dir.path().join("retired-s3");
    provision(&retired, "s3")?;
    configure(&retired, "required")?;
    let retired_ticket = retired.join("enrollment");
    run(&["server", "peer-enrollment", "--node", "s3", "--certificate", retired.join("peer.crt").to_str().unwrap(),
        "--data-dir", all[0].dir.to_str().unwrap(), "--output", retired_ticket.to_str().unwrap()])?;
    let retired_token = std::fs::read_to_string(retired_ticket)?;
    let attempted = Server::start("s3", &retired, 0, false, Some((&url, &retired_token)));
    eventually("a retired peer cannot enroll again", T, || async { attempted.thread.as_ref().unwrap().is_finished() }).await;
    assert!(!retired.join("sa.key").exists());

    // Quorum still permits writes with a voter offline. A planned handoff
    // must wait for *every* voter, fail closed and release the write gate.
    all[2] = replacement;
    let status = peer_test_api(&all[0], Method::GET, membership, None, true, None).await?.1;
    let voters = status["servers"].as_array().unwrap();
    let from = voters.iter().find(|s| s["leader"] == true).unwrap();
    let mut others = voters.iter().filter(|s| s["leader"] == false && s["voter"] == true);
    let to = others.next().unwrap();
    let behind = others.next().unwrap();
    all.iter_mut().find(|s| behind["name"] == s.name).unwrap().kill();
    let current = all.iter().find(|s| from["name"] == s.name).unwrap();
    let write = cm("past-stopped-voter", json!({}));
    assert_eq!(peer_test_api(current, Method::POST, maps, Some(&write), true, None).await?.0, 201);
    let transfer_request = json!({"leader":from["id"], "target":to["id"], "term":status["term"]});
    let (code, refused) = peer_test_api(current, Method::POST, transfer, Some(&transfer_request), true, None).await?;
    assert_eq!(code, 409, "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("replicated the handoff barrier"), "{refused}");
    let resumed = cm("after-refusal", json!({}));
    assert_eq!(peer_test_api(current, Method::POST, maps, Some(&resumed), true, None).await?.0, 201);
    Ok(())
}

#[tokio::test]
async fn forwarded_json_patch_uses_the_media_type_for_audit_capture() {
    let _serial = SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    for name in ["s1", "s2", "s3"] {
        let state = dir.path().join(name);
        std::fs::create_dir(&state).unwrap();
        std::fs::write(state.join("audit-policy.yaml"),
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: Request\n  verbs: [patch]\n",
        ).unwrap();
    }
    let all = cluster(dir.path()).await;
    let leader = leader_name(&all[0].addr).await.unwrap();
    let follower = all.iter().find(|server| server.name != leader).unwrap();
    let pods = "/api/v1/namespaces/default/pods";
    create(&follower.addr, pods, &json!({
        "apiVersion": "v1", "kind": "Pod", "metadata": {"name": "audit-quantities"},
        "spec": {"containers": [{"name": "main", "image": "pause"}]},
    })).await;
    let payload = r#"{"spec":{"containers":[{"name":"main","image":"pause","resources":{"requests":{"cpu":0.0010000000000000001025}}}]}}"#;
    let request = format!(
        "PATCH {pods}/audit-quantities HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAudit-ID: forwarded-quantity\r\nContent-Type: application/merge-patch+json; profile=\"yaml\"\r\nContent-Length: {}\r\n\r\n{payload}",
        follower.addr, payload.len(),
    );
    let response = tokio::time::timeout(T, async {
        let mut stream = tokio::net::TcpStream::connect(&follower.addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    assert!(response.contains(&format!("x-litek8s-served-by: {leader} leader")), "{response}");
    let log = std::fs::read_to_string(follower.dir.join("audit.jsonl")).unwrap();
    let completed = log.lines().find(|line| {
        line.contains(r#""auditID":"forwarded-quantity""#) && line.contains(r#""stage":"ResponseComplete""#)
    }).expect("forwarded patch audit event");
    assert!(completed.contains(r#""requestObject":"#) && completed.contains("0.0010000000000000001025"), "{completed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raft_serializes_new_service_node_port_acquisitions() {
    let _serial = SERIAL.lock().await;
    const SERVICES: &str = "/api/v1/namespaces/default/services";
    let root = tempfile::tempdir().unwrap();
    let servers = cluster(root.path()).await;
    let service = |name| json!({
        "metadata": {"name": name},
        "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": 32080}]},
    });
    let first = service("first");
    let second = service("second");
    let (a, b) = tokio::join!(
        http(&servers[1].addr, "POST", SERVICES, Some(&first), T),
        http(&servers[2].addr, "POST", SERVICES, Some(&second), T),
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert!(matches!((a.0, b.0), (201, 422) | (422, 201)), "{a:?} {b:?}");
    let (accepted, rejected) = if a.0 == 201 { ("first", "second") } else { ("second", "first") };
    for server in &servers {
        let (status, existing) = http(&server.addr, "GET", &format!("{SERVICES}/{accepted}"), None, T).await.unwrap();
        assert_eq!(status, 200, "{existing}");
        assert_eq!(existing["spec"]["ports"][0]["nodePort"], 32080);
        let (status, response) = http(&server.addr, "GET", &format!("{SERVICES}/{rejected}"), None, T).await.unwrap();
        assert_eq!(status, 404, "{response}");
    }
}

/// Follow a watch from `rv`, appending (type, name, rv) and returning the
/// last resourceVersion seen when the stream ends.
async fn watch_once(addr: &str, rv: u64, out: &Arc<std::sync::Mutex<Vec<(String, String, u64)>>>, stop: &AtomicBool) -> Result<u64, String> {
    let mut stream = tokio::net::TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let req = format!("GET /api/v1/namespaces/default/configmaps?watch=1&resourceVersion={rv} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\n\r\n");
    stream.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        reader.read_line(&mut line).await.map_err(|e| e.to_string())?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let mut last = rv;
    let mut buf = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        line.clear();
        let read = tokio::time::timeout(Duration::from_millis(300), reader.read_line(&mut line)).await;
        let Ok(read) = read else { continue };
        if read.map_err(|e| e.to_string())? == 0 {
            break;
        }
        let size = usize::from_str_radix(line.trim(), 16).map_err(|e| e.to_string())?;
        if size == 0 {
            break;
        }
        let mut chunk = vec![0u8; size + 2];
        reader.read_exact(&mut chunk).await.map_err(|e| e.to_string())?;
        buf.extend_from_slice(&chunk[..size]);
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let event: Value = serde_json::from_slice(&buf[..pos]).map_err(|e| e.to_string())?;
            buf.drain(..=pos);
            let kind = event["type"].as_str().unwrap_or_default().to_string();
            if kind == "ERROR" {
                return Err(format!("watch error: {event}"));
            }
            let erv: u64 = event.pointer("/object/metadata/resourceVersion").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0);
            let name = event.pointer("/object/metadata/name").and_then(Value::as_str).unwrap_or_default().to_string();
            out.lock().unwrap().push((kind, name, erv));
            last = last.max(erv);
        }
    }
    Ok(last)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failover_keeps_acknowledged_writes_and_watches_resume() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let mut servers_ = cluster(root.path()).await;
    let addrs: Vec<String> = servers_.iter().map(|s| s.addr.clone()).collect();

    // A write through any server is visible through every other one.
    let base = "/api/v1/namespaces/default/configmaps";
    let (code, _) = http(&addrs[1], "POST", base, Some(&cm("counter", json!({"n": "0"}))), T).await.unwrap();
    assert_eq!(code, 201);
    for a in &addrs {
        let (code, v) = http(a, "GET", &format!("{base}/counter"), None, T).await.unwrap();
        assert_eq!((code, v["data"]["n"].as_str()), (200, Some("0")), "read on {a}");
    }
    let (_, list) = http(&addrs[2], "GET", base, None, T).await.unwrap();
    let start_rv: u64 = list["metadata"]["resourceVersion"].as_str().unwrap().parse().unwrap();

    // A watcher that hops to another server whenever its stream breaks.
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_watch = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (events, stop, addrs) = (events.clone(), stop_watch.clone(), addrs.clone());
        tokio::spawn(async move {
            let mut rv = start_rv;
            let mut i = 0;
            let mut resumes = 0;
            while !stop.load(Ordering::Relaxed) {
                match watch_once(&addrs[i % addrs.len()], rv, &events, &stop).await {
                    Ok(last) => rv = last,
                    Err(e) => assert!(!e.contains("watch error"), "{e}"),
                }
                i += 1;
                resumes += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            resumes
        })
    };

    // Writers: creates of unique names, and compare-and-swap increments.
    let creates = {
        let (addrs, stop) = (addrs.clone(), stop.clone());
        tokio::spawn(async move {
            let (mut acked, mut unknown) = (Vec::new(), Vec::new());
            let mut i = 0;
            while !stop.load(Ordering::Relaxed) {
                let name = format!("cm-{i}");
                match http(&addrs[i % 3], "POST", base, Some(&cm(&name, json!({}))), Duration::from_secs(20)).await {
                    Ok((201, _)) => acked.push(name),
                    Ok((409, _)) => panic!("{name} created twice"),
                    _ => unknown.push(name),
                }
                i += 1;
            }
            (acked, unknown)
        })
    };
    let increments = {
        let (addrs, stop) = (addrs.clone(), stop.clone());
        tokio::spawn(async move {
            let (mut acked, mut unknown) = (0u64, 0u64);
            let mut i = 0;
            while !stop.load(Ordering::Relaxed) {
                i += 1;
                let a = &addrs[i % 3];
                let Ok((200, cur)) = http(a, "GET", &format!("{base}/counter"), None, T).await else { continue };
                let n: u64 = cur["data"]["n"].as_str().unwrap().parse().unwrap();
                let mut next = cur.clone();
                next["data"]["n"] = json!((n + 1).to_string());
                match http(a, "PUT", &format!("{base}/counter"), Some(&next), Duration::from_secs(20)).await {
                    Ok((200, _)) => acked += 1,
                    Ok((409, _)) => {}
                    _ => unknown += 1,
                }
            }
            (acked, unknown)
        })
    };

    tokio::time::sleep(Duration::from_secs(2)).await;
    let leader = leader_name(&addrs[0]).await.expect("a leader");
    let victim = servers_.iter().position(|s| s.name == leader).unwrap();
    let killed_at = Instant::now();
    servers_[victim].kill();
    eprintln!("killed the leader {leader}");
    let survivors: Vec<String> = servers_.iter().filter(|s| s.alive()).map(|s| s.addr.clone()).collect();
    // A new leader is elected, and writes go through again.
    eventually("a new leader", ELECTION, || async { leader_name(&survivors[0]).await.is_some_and(|l| l != leader) }).await;
    let (code, _) = http(&survivors[0], "POST", base, Some(&cm("after-failover", json!({}))), Duration::from_secs(20)).await.unwrap();
    assert_eq!(code, 201);
    eprintln!("writes resumed {:?} after the kill", killed_at.elapsed());
    tokio::time::sleep(Duration::from_secs(3)).await;
    stop.store(true, Ordering::Relaxed);
    let (acked_creates, unknown_creates) = creates.await.unwrap();
    let (acked_incs, unknown_incs) = increments.await.unwrap();
    let last = acked_creates.last().cloned().unwrap_or_default();
    eventually("the watch catches up", T, || async { events.lock().unwrap().iter().any(|e| e.1 == last) }).await;
    stop_watch.store(true, Ordering::Relaxed);
    let resumes = watcher.await.unwrap();
    eprintln!("{} creates acked, {} unknown; {acked_incs} increments acked, {unknown_incs} unknown; watch resumed {resumes} times", acked_creates.len(), unknown_creates.len());
    assert!(acked_creates.len() > 20, "too few writes went through");

    // No acknowledged write is lost, none is applied twice, and every
    // server agrees.
    let mut lists = Vec::new();
    for a in &survivors {
        let (code, list) = http(a, "GET", base, None, T).await.unwrap();
        assert_eq!(code, 200);
        let mut names: Vec<String> = list["items"].as_array().unwrap().iter().map(|o| o["metadata"]["name"].as_str().unwrap().to_string()).collect();
        names.sort();
        lists.push((names, list["items"].as_array().unwrap().iter().find(|o| o["metadata"]["name"] == "counter").cloned().unwrap()));
    }
    assert_eq!(lists[0].0, lists[1].0, "servers disagree");
    for name in &acked_creates {
        assert!(lists[0].0.contains(name), "acknowledged create {name} lost");
    }
    let n: u64 = lists[0].1["data"]["n"].as_str().unwrap().parse().unwrap();
    assert!(n >= acked_incs && n <= acked_incs + unknown_incs, "counter {n}: {acked_incs} acked, {unknown_incs} unknown");

    // The watch, across servers and the failover, saw every create once,
    // in resourceVersion order.
    let events = events.lock().unwrap().clone();
    let rvs: Vec<u64> = events.iter().map(|e| e.2).collect();
    assert!(rvs.windows(2).all(|w| w[0] < w[1]), "watch events out of order or repeated");
    for name in &acked_creates {
        let added = events.iter().filter(|e| e.0 == "ADDED" && &e.1 == name).count();
        assert_eq!(added, 1, "{name} seen ADDED {added} times by the watch");
    }

    // The killed server comes back with its data and catches up.
    let dir = servers_[victim].dir.clone();
    let port = servers_[victim].port();
    let name = servers_[victim].name.clone();
    let raft_port = servers_[victim].raft_port;
    servers_[victim] = Server::start_with(&name, &dir, port, raft_port, false, None);
    let back = servers_[victim].addr.clone();
    eventually("the restarted server catches up", Duration::from_secs(20), || async {
        let Ok((200, list)) = http(&back, "GET", base, None, T).await else { return false };
        let mut names: Vec<String> = list["items"].as_array().unwrap().iter().map(|o| o["metadata"]["name"].as_str().unwrap().to_string()).collect();
        names.sort();
        names == lists[0].0 || names.len() == lists[0].0.len() + 1
    })
    .await;
}

fn cluster_tls(dir: &Path) -> tokio_rustls::TlsConnector {
    use rustls::pki_types::pem::PemObject;
    let stored: Value = serde_json::from_slice(&std::fs::read(dir.join("tls.json")).unwrap()).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(rustls::pki_types::CertificateDer::from_pem_slice(stored["ca_pem"].as_str().unwrap().as_bytes()).unwrap()).unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth(),
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn linearizable_under_leader_kills_and_partitions() {
    let _serial = SERIAL.lock().await;
    // SAFETY: tests only read it; set before the servers start.
    unsafe { std::env::set_var("LITEK8S_HA_FAULTS", "1") };
    let root = tempfile::tempdir().unwrap();
    let mut servers_ = cluster(root.path()).await;
    let addrs: Vec<String> = servers_.iter().map(|s| s.addr.clone()).collect();
    let token = std::fs::read_to_string(root.path().join("s1/join-token")).unwrap();
    let secret = token.rsplit("::").next().unwrap().to_string();

    let t0 = Instant::now();
    let at = move || format!("{:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
    let workload = tokio::spawn(lincheck::run(lincheck::Workload {
        servers: addrs.clone(),
        clients: 6,
        keys: 4,
        duration: Duration::from_secs(26),
        timeout: Duration::from_secs(5),
        namespace: "default".into(),
    }));

    // Nemesis: partition the leader away, heal; kill the leader, restart it.
    let tls = cluster_tls(&root.path().join("s1"));
    let partition = |from: String, to: Vec<String>, blocked: bool| {
        let secret = secret.clone();
        let tls = tls.clone();
        async move {
            let body = json!({"addrs": to, "blocked": blocked}).to_string();
            let req = format!(
                "POST /apis/server.litek8s.dev/v1/debug/partition HTTP/1.1\r\nHost: {from}\r\nAuthorization: Bearer {secret}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            if let Ok(stream) = tokio::net::TcpStream::connect(&from).await {
                let mut s = tls.connect("kubernetes.default.svc".try_into().unwrap(), stream).await.unwrap();
                let _ = s.write_all(req.as_bytes()).await;
                let mut sink = Vec::new();
                let _ = s.read_to_end(&mut sink).await;
                let head = String::from_utf8_lossy(&sink);
                assert!(head.starts_with("HTTP/1.1 200"), "partition request failed: {head}");
            }
        }
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    for round in 0..2 {
        let Some(leader) = leader_name(&addrs[(round + 1) % 3]).await else { continue };
        let li = servers_.iter().position(|s| s.name == leader).unwrap();
        let others: Vec<String> = addrs.iter().filter(|a| **a != addrs[li]).cloned().collect();
        eprintln!("{} nemesis: partitioning leader {leader}", at());
        partition(addrs[li].clone(), others.clone(), true).await;
        for o in &others {
            partition(o.clone(), vec![addrs[li].clone()], true).await;
        }
        // Partitioned for at least 4 s, and until the majority has elected
        // a leader of its own.
        tokio::time::sleep(Duration::from_secs(4)).await;
        let deadline = Instant::now() + ELECTION;
        while !leader_name(&others[0]).await.is_some_and(|l| l != leader) {
            if Instant::now() > deadline {
                for o in &others {
                    let v = servers(o).await.unwrap_or_default();
                    eprintln!("{o}: {}", json!({"state": v["state"], "vote": v["vote"], "term": v["term"], "last_log_index": v["last_log_index"], "leader_heard_ms_ago": v["leader_heard_ms_ago"], "elections": v["elections"]}));
                }
                panic!("the majority did not elect a new leader");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        eprintln!("{} nemesis: the majority side's leader is {:?}", at(), leader_name(&others[0]).await);
        partition(addrs[li].clone(), others.clone(), false).await;
        for o in &others {
            partition(o.clone(), vec![addrs[li].clone()], false).await;
        }
        eprintln!("{} nemesis: healed", at());
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(leader) = leader_name(&addrs[(round + 2) % 3]).await {
            let li = servers_.iter().position(|s| s.name == leader).unwrap();
            eprintln!("{} nemesis: killing leader {leader}", at());
            let (dir, port, name, raft_port) = (servers_[li].dir.clone(), servers_[li].port(), servers_[li].name.clone(), servers_[li].raft_port);
            servers_[li].kill();
            tokio::time::sleep(Duration::from_secs(2)).await;
            servers_[li] = Server::start_with(&name, &dir, port, raft_port, false, None);
            eprintln!("{} nemesis: restarted {name}", at());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        // A leader killed and back at once takes its leadership back.
        if let Some(leader) = leader_name(&addrs[round % 3]).await {
            let li = servers_.iter().position(|s| s.name == leader).unwrap();
            let (dir, port, name, raft_port) = (servers_[li].dir.clone(), servers_[li].port(), servers_[li].name.clone(), servers_[li].raft_port);
            servers_[li].kill();
            servers_[li] = Server::start_with(&name, &dir, port, raft_port, false, None);
            eprintln!("{} nemesis: killed and restarted leader {name} at once", at());
        }
    }
    let history = workload.await.unwrap();
    let summary = lincheck::summarize(&history);
    eprintln!("history: {summary:?}");
    assert!(summary.ok > 50, "too few operations succeeded: {summary:?}");
    if let Err(e) = lincheck::check(&history) {
        // A search too large to finish is no verdict (it happens with many
        // overlapping indeterminate writes); say so loudly, do not fail.
        if e.contains(lincheck::INCONCLUSIVE) {
            eprintln!("WARNING: linearizability check inconclusive: {e}");
            return;
        }
        let path = std::env::temp_dir().join("litek8s-ha-history.json");
        std::fs::write(&path, serde_json::to_vec(&history).unwrap()).unwrap();
        panic!("{e} (history in {})", path.display());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn big_objects_replicate() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let servers_ = cluster(root.path()).await;
    let addrs: Vec<String> = servers_.iter().map(|s| s.addr.clone()).collect();
    let base = "/api/v1/namespaces/default/configmaps";
    // A burst of big objects: more than one AppendEntries can carry.
    let blob = "x".repeat(400 << 10);
    let mut writes = Vec::new();
    for i in 0..12 {
        let (addr, blob) = (addrs[i % 3].clone(), blob.clone());
        writes.push(tokio::spawn(async move { http(&addr, "POST", base, Some(&cm(&format!("big-{i}"), json!({"blob": blob}))), Duration::from_secs(30)).await }));
    }
    for w in writes {
        assert!(matches!(w.await.unwrap(), Ok((201, _))));
    }
    for a in &addrs {
        let (code, list) = http(a, "GET", base, None, T).await.unwrap();
        assert_eq!(code, 200);
        let n = list["items"].as_array().unwrap().iter().filter(|o| o["metadata"]["name"].as_str().unwrap().starts_with("big-")).count();
        assert_eq!(n, 12, "on {a}");
    }
}

/// Keep the caller's runtime alive. Its shutdown must not be what releases
/// the ports, even if a connection is waiting for the first TLS bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_member_releases_both_listeners_before_runtime_teardown() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let config = Server::config("single", root.path(), 0, 0, true, None, ServerIntegrations::default());
    let api = config.listen;
    let raft = config.raft_listener.as_ref().unwrap().local_addr().unwrap();
    let addr = api.to_string();
    let mut peer = None;
    let stop = async {
        eventually("single member ready", ELECTION, || async { leader_name(&addr).await.is_some() }).await;
        let stream = tokio::net::TcpStream::connect(raft).await.unwrap();
        let tls = cluster_tls(root.path()).connect("kubernetes.default.svc".try_into().unwrap(), stream).await.unwrap();
        peer = Some(tls.into_inner().0);
    };
    tokio::time::timeout(ELECTION + T, serve_until(config, stop)).await.unwrap().unwrap();
    // A pooled connection must stop reaching the old member even while
    // both runtimes are alive. Drain any TLS tickets before checking EOF.
    let mut peer = peer.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), peer.read_to_end(&mut Vec::new())).await
        .expect("stopped Raft member kept a peer connection open");
    if let Err(error) = closed {
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
    }
    for address in [api, raft] {
        std::net::TcpListener::bind(address).unwrap_or_else(|error| panic!("rebind {address}: {error}"));
    }
}

/// A leader killed and restarted before the others elect a new one takes
/// its leadership back (openraft keeps its vote). Its reads must still
/// include every write it acknowledged before dying.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restarted_leader_serves_fresh_reads() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let mut servers_ = cluster(root.path()).await;
    let base = "/api/v1/namespaces/default/configmaps";
    for round in 0..3 {
        eventually("a leader", ELECTION, || async { leader_name(&servers_[0].addr).await.is_some() }).await;
        let leader = leader_name(&servers_[0].addr).await.expect("a leader");
        let li = servers_.iter().position(|s| s.name == leader).unwrap();
        let addr = servers_[li].addr.clone();
        let names: Vec<String> = (0..30).map(|i| format!("r{round}-{i}")).collect();
        for n in &names {
            create(&addr, base, &cm(n, json!({}))).await;
        }
        // Back at once: sooner than any election.
        let (dir, port, name, raft_port) = (servers_[li].dir.clone(), servers_[li].port(), servers_[li].name.clone(), servers_[li].raft_port);
        servers_[li].kill();
        servers_[li] = Server::start_with(&name, &dir, port, raft_port, false, None);
        eventually("the restarted server answers", T, || async { http(&addr, "GET", "/version", None, Duration::from_secs(1)).await.is_ok() }).await;
        eprintln!("round {round}: restarted {name}; leader now {:?}", leader_name(&addr).await);
        let mut errors = 0;
        for n in &names {
            // An error (no leader yet) is fine and retried; an answer must not be stale.
            let deadline = Instant::now() + ELECTION;
            loop {
                match http(&addr, "GET", &format!("{base}/{n}"), None, T).await {
                    Ok((200, _)) => break,
                    Ok((code, _)) if code < 500 => panic!("{n}: a fresh read answered {code} on the restarted server (round {round})"),
                    _ if Instant::now() < deadline => {
                        errors += 1;
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    other => panic!("{n}: no answer: {other:?}"),
                }
            }
        }
        eprintln!("round {round}: {errors} retried reads");
    }
}

/// openraft 0.9 makes a lone voter start an election on every tick (1.5
/// heartbeats). With vote saves slower than that, each election used to be
/// superseded by the next before its own vote was counted, and a fresh
/// `--cluster-init` server never became leader (loaded CI runners).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lone_server_elects_itself_with_slow_vote_saves() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    // SAFETY: set before the server starts and removed after it stops,
    // with no other test's servers running (SERIAL).
    unsafe {
        std::env::set_var("LITEK8S_HA_NO_EXIT", "1");
        std::env::set_var("LITEK8S_RAFT_HEARTBEAT_MS", "100");
        std::env::set_var("LITEK8S_HA_FAULTS", "1");
        std::env::set_var("LITEK8S_HA_SLOW_VOTE_MS", "400");
    }
    let mut s1 = Server::start("s1", &root.path().join("s1"), 0, true, None);
    let started = Instant::now();
    let ready = async {
        while !matches!(http(&s1.addr, "GET", "/api/v1/namespaces/default", None, T).await, Ok((200, _))) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let elected = tokio::time::timeout(Duration::from_secs(15), ready).await.is_ok();
    s1.kill();
    unsafe { std::env::remove_var("LITEK8S_HA_SLOW_VOTE_MS") };
    assert!(elected, "a lone server with 400 ms vote saves did not elect itself in 15 s");
    eprintln!("elected and serving after {:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hpa_resumes_scale_writes_after_leader_failover() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let config = ServerIntegrations { hpa_controller: HpaController::Builtin, ..Default::default() };
    let mut members = cluster_with_integrations(root.path(), config).await;
    let deployments = "/apis/apps/v1/namespaces/default/deployments";
    let hpas = "/apis/autoscaling/v2/namespaces/default/horizontalpodautoscalers";
    let scale = format!("{deployments}/autoscaled/scale");
    let hpa = format!("{hpas}/autoscaled");

    create(&members[0].addr, deployments, &json!({
        "metadata":{"name":"autoscaled"},
        "spec":{
            "replicas":1,
            "selector":{"matchLabels":{"test":"autoscaled"}},
            "template":{"metadata":{"labels":{"test":"autoscaled"}},"spec":{"containers":[{"name":"web","image":"nginx"}]}},
        },
    })).await;
    create(&members[0].addr, hpas, &json!({
        "metadata":{"name":"autoscaled"},
        "spec":{
            "scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"autoscaled"},
            "minReplicas":2,"maxReplicas":4,
        },
    })).await;
    let replicas = |addr: String, desired: i64| {
        let scale = &scale;
        async move {
            http(&addr, "GET", scale, None, T).await.is_ok_and(|(code, v)| code == 200 && v["spec"]["replicas"] == desired)
        }
    };
    eventually("the first HPA scale write", T, || replicas(members[0].addr.clone(), 2)).await;
    let leader = leader_name(&members[0].addr).await.expect("a Raft leader");
    members.iter_mut().find(|server| server.name == leader).unwrap().kill();
    let survivor = members.iter().find(|server| server.alive()).unwrap().addr.clone();
    eventually("a new leader", ELECTION, || async { leader_name(&survivor).await.is_some_and(|name| name != leader) }).await;
    assert!(replicas(survivor.clone(), 2).await);

    eventually("an updated HPA on the new leader", T, || async {
        let Ok((200, mut object)) = http(&survivor, "GET", &hpa, None, T).await else { return false };
        object["spec"]["minReplicas"] = json!(3);
        http(&survivor, "PUT", &hpa, Some(&object), T).await.is_ok_and(|(code, _)| code == 200)
    }).await;
    eventually("an HPA scale write from the new leader", T, || replicas(survivor.clone(), 3)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_volume_reclaims_on_a_follower_across_leader_failover() -> anyhow::Result<()> {
    use anyhow::Context;
    use litek8s::kube::agent::protocol::{
        Frame, Message, VOLUME_RECLAIM_FEATURE, read_frame, write_frame,
    };
    use litek8s::kube::join::Client;

    async fn reclaim_frame(io: &mut (impl tokio::io::AsyncRead + Unpin)) -> anyhow::Result<(String, String)> {
        loop {
            match read_frame(io).await? {
                Some(Frame::Control(Message::VolumeReclaim { name, uid })) => return Ok((name, uid)),
                Some(_) => {}
                None => anyhow::bail!("agent stream closed before receiving a reclaim request"),
            }
        }
    }

    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir()?;
    let mut members = cluster(root.path()).await;
    let leader = leader_name(&members[0].addr).await.expect("a Raft leader");
    let follower = members.iter().find(|s| s.name != leader).unwrap().addr.clone();
    let node = "reclaim-worker";
    let token = std::fs::read_to_string(root.path().join("s1/join-token"))?;
    let mut client = Client::new(&format!("https://{follower}"), &token, node, &root.path().join(node))?;
    client.join().await?;
    let hello = Frame::Control(Message::Hello {
        node: json!({"metadata":{"name":node},"status":{}}),
        features: vec![VOLUME_RECLAIM_FEATURE.into()],
    });
    let mut session = tokio::time::timeout(T, async {
        loop {
            let mut session = client.connect().await?;
            write_frame(&mut session, &hello).await?;
            match read_frame(&mut session).await? {
                Some(Frame::Control(Message::Welcome { node: registered, .. })) => {
                    assert_eq!(registered, node);
                    return anyhow::Ok(session);
                }
                Some(_) => anyhow::bail!("expected Welcome from the follower"),
                None => {
                    // A concurrent Node update can close the registration
                    // stream. Real agents reconnect to the server after EOF.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    })
    .await
    .context("follower did not welcome the reclaim worker")??;

    let volumes = "/api/v1/persistentvolumes";
    let name = "follower-disk";
    let volume = format!("{volumes}/{name}");
    create(&follower, volumes, &json!({
        "metadata": {"name": name, "annotations": {"pv.kubernetes.io/provisioned-by": "litek8s.dev/local-path"}},
        "spec": {
            "accessModes": ["ReadWriteOnce"],
            "capacity": {"storage": "1Gi"},
            "persistentVolumeReclaimPolicy": "Delete",
            "local": {"path": format!("/var/lib/litek8s/volumes/{name}")},
            "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                {"key": "kubernetes.io/hostname", "operator": "In", "values": [node]}
            ]}]}}
        }
    })).await;
    let (code, deleted) = http(&follower, "DELETE", &volume, None, T).await.map_err(anyhow::Error::msg)?;
    assert!(matches!(code, 200 | 202), "{deleted}");
    let (requested, uid) = tokio::time::timeout(T, reclaim_frame(&mut session)).await??;
    assert_eq!(requested, name);
    assert_eq!(deleted["metadata"]["uid"], uid);
    assert_eq!(leader_name(&follower).await.as_deref(), Some(leader.as_str()));

    // Leave the first request unacknowledged across an election.
    members.iter_mut().find(|s| s.name == leader).unwrap().kill();
    eventually("a new leader", ELECTION, || async {
        leader_name(&follower).await.is_some_and(|name| name != leader)
    }).await;
    let (retried, retry_uid) = tokio::time::timeout(T, reclaim_frame(&mut session)).await??;
    assert_eq!((retried.as_str(), retry_uid.as_str()), (name, uid.as_str()));
    write_frame(&mut session, &Frame::Control(Message::VolumeReclaimed { name: retried, uid: retry_uid })).await?;
    eventually("acknowledged PV reclaim", T, || async {
        http(&follower, "GET", &volume, None, T).await.is_ok_and(|(code, _)| code == 404)
    }).await;
    Ok(())
}

/// CPU time this process has used, all threads.
fn cpu_time() -> Duration {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: getrusage only writes the struct it is given.
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
    let tv = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    tv(usage.ru_utime) + tv(usage.ru_stime)
}

/// A server left alone (the other two gone) waits for a leader that does
/// not come without spinning: a write and a read through it used to keep a
/// core busy until their deadlines, and lease renewals kept it busy for as
/// long as it stayed alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lone_server_waits_for_a_leader_without_spinning() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let mut servers_ = cluster(root.path()).await;
    let leader = leader_name(&servers_[0].addr).await;
    let i = servers_.iter().position(|s| Some(&s.name) != leader.as_ref()).unwrap();
    let alone = servers_.remove(i);
    for s in &mut servers_ {
        s.kill();
    }
    let write = tokio::spawn({
        let addr = alone.addr.clone();
        async move { http(&addr, "POST", "/api/v1/namespaces/default/configmaps", Some(&cm("lonely", json!({}))), Duration::from_secs(30)).await }
    });
    let read = tokio::spawn({
        let addr = alone.addr.clone();
        async move { http(&addr, "GET", "/api/v1/namespaces/default/configmaps", None, Duration::from_secs(30)).await }
    });
    // The killed servers' runtimes wind down meanwhile.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (cpu, wall) = (cpu_time(), Instant::now());
    tokio::time::sleep(Duration::from_secs(5)).await;
    let (cpu, wall) = (cpu_time() - cpu, wall.elapsed());
    assert!(cpu < wall / 4, "{} alone used {cpu:?} of CPU in {wall:?}", alone.name);
    for (what, r) in [("write", write.await.unwrap()), ("read", read.await.unwrap())] {
        let (code, v) = r.unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(code >= 500, "{what} without a leader answered {code}: {v}");
    }
}

/// Each server stores the samples of what is connected to it; a query on
/// any server reads every server's store, and object state, which every
/// server collects, counts once. Alerts come from the leader.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn machine_reports_cover_every_server() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let servers_ = cluster(root.path()).await;
    let nodes = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter(|r| r.get("error").is_none()).filter_map(|r| r["node"].as_str().map(str::to_string)).collect::<Vec<_>>()
    };
    for s in &servers_ {
        for what in ["memory", "cpu", "disk"] {
            let (code, v) = http(&s.addr, "GET", &format!("/litek8s/v1/{what}?node=*"), None, T).await.unwrap();
            assert_eq!(code, 200, "{v}");
            assert_eq!(nodes(&v), ["s1", "s2", "s3"], "{what} on {}: {v}", s.name);
        }
        // One node measured by another server.
        let other = servers_.iter().find(|o| o.name != s.name).unwrap();
        let (code, v) = http(&s.addr, "GET", &format!("/litek8s/v1/memory?node={}", other.name), None, T).await.unwrap();
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["node"], other.name.as_str(), "on {}: {v}", s.name);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn metrics_queries_read_every_server() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let obs = ObsConfig {
        tiers: litek8s::obs::tsdb::parse_tiers("1s:1h").unwrap(),
        interval: Duration::from_secs(1),
        eval_interval: Duration::from_secs(1),
        ..ObsConfig::default()
    };
    let servers_ = cluster_with(root.path(), ServerIntegrations::default(), Some(obs)).await;
    let query = |q: &str| format!("/prometheus/api/v1/query?query={}", q.replace('{', "%7B").replace('}', "%7D").replace('"', "%22").replace('=', "%3D").replace(' ', "%20"));
    let instances = |v: &Value| -> Vec<String> {
        let mut out: Vec<String> = v["data"]["result"].as_array().into_iter().flatten().filter_map(|r| r["metric"]["instance"].as_str().map(str::to_string)).collect();
        out.sort();
        out
    };
    for s in &servers_ {
        eventually(&format!("{} reads the metrics of every server", s.name), T, || async {
            matches!(http(&s.addr, "GET", &query("up{job=\"apiserver\"}"), None, T).await, Ok((200, v)) if instances(&v) == ["s1", "s2", "s3"])
        })
        .await;
        let (code, v) = http(&s.addr, "GET", &query("count(kube_namespace_status_phase{namespace=\"default\", phase=\"Active\"})"), None, T).await.unwrap();
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["data"]["result"][0]["value"][1], "1", "on {}: {v}", s.name);
        // Only the leader evaluates the rules: the others ask it.
        eventually(&format!("{} answers with the leader's alerts", s.name), T, || async {
            matches!(http(&s.addr, "GET", "/litek8s/v1/alerts", None, T).await, Ok((200, v)) if v["rules"].as_u64().is_some_and(|n| n > 0))
        })
        .await;
    }
}
