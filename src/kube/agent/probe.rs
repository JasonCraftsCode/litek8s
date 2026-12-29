//! Container probes (startup, readiness, liveness): exec, httpGet,
//! tcpSocket and gRPC health checks.

mod grpc;

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use url::Url;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

use super::pod::PodMsg;
use super::runtime::PodRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ProbeKind {
    Startup,
    Readiness,
    Liveness,
}

#[derive(Debug)]
pub(crate) struct ProbeResult {
    pub container: String,
    /// Which container instance this was for (stale results are ignored).
    pub container_id: String,
    pub kind: ProbeKind,
    pub outcome: Outcome,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Success,
    Warning(String),
    Failure,
}

impl Outcome {
    pub(super) fn ok(&self) -> bool {
        !matches!(self, Self::Failure)
    }
}

impl From<bool> for Outcome {
    fn from(ok: bool) -> Self {
        if ok { Self::Success } else { Self::Failure }
    }
}

pub(crate) struct ProbeTarget {
    pub container: String,
    pub container_id: String,
    /// The pod's sandbox (busybox, owns the network namespace).
    pub sandbox_id: Option<String>,
    pub host_network: bool,
    /// Where network probes connect (the pod IP, or loopback for hostNetwork).
    pub host: String,
    /// The container's named ports.
    pub ports: Vec<(String, u16)>,
}

fn secs(probe: &Value, field: &str, default: u64) -> u64 {
    probe.get(field).and_then(Value::as_u64).unwrap_or(default)
}

fn resolve_port(port: Option<&Value>, target: &ProbeTarget) -> Option<u16> {
    match port? {
        Value::Number(n) => n.as_u64().map(|p| p as u16),
        Value::String(name) => name
            .parse()
            .ok()
            .or_else(|| target.ports.iter().find(|(n, _)| n == name).map(|(_, p)| *p)),
        _ => None,
    }
}

impl ProbeKind {
    pub(crate) fn title(self) -> &'static str {
        match self {
            ProbeKind::Startup => "Startup",
            ProbeKind::Readiness => "Readiness",
            ProbeKind::Liveness => "Liveness",
        }
    }
}

/// What a probe checks, for its failure event.
pub(crate) fn describe(probe: &Value) -> String {
    let port = |v: Option<&Value>| match v {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => "?".into(),
    };
    if let Some(command) = probe.pointer("/exec/command").and_then(Value::as_array) {
        let command: Vec<&str> = command.iter().filter_map(Value::as_str).collect();
        return format!("command {command:?} failed or timed out");
    }
    if let Some(http) = probe.get("httpGet") {
        let scheme = http.get("scheme").and_then(Value::as_str).unwrap_or("HTTP");
        let path = http.get("path").and_then(Value::as_str).unwrap_or("/");
        return format!("{scheme} GET on port {}{path} failed or timed out", port(http.get("port")));
    }
    if let Some(tcp) = probe.get("tcpSocket") {
        return format!("TCP connect to port {} failed", port(tcp.get("port")));
    }
    if let Some(grpc) = probe.get("grpc") {
        return format!("gRPC health check on port {} failed", port(grpc.get("port")));
    }
    "no handler".into()
}

/// Whether a failed probe is worth an `Unhealthy` event. Startup and
/// liveness failures always are. Readiness ones are not while the container
/// is still coming up (it was never ready and has run less than the time
/// the probe gets to succeed): readiness is checked fast until its first
/// success, which would be a burst of failures for any app that takes a
/// moment to listen.
pub(crate) fn report_failure(kind: ProbeKind, was_ready: bool, failure_threshold: u32, running_for: Duration, probe: &Value) -> bool {
    if kind != ProbeKind::Readiness || was_ready {
        return true;
    }
    let grace = secs(probe, "initialDelaySeconds", 0) + secs(probe, "periodSeconds", 10).max(1) * u64::from(failure_threshold.max(1));
    running_for >= Duration::from_secs(grace)
}

/// Run one probe for the life of a container instance, reporting each
/// result. Readiness and liveness wait for `started` (the startup probe).
pub(crate) async fn run<R: PodRuntime>(
    rt: Arc<R>,
    kind: ProbeKind,
    probe: Value,
    target: ProbeTarget,
    mut started: watch::Receiver<bool>,
    tx: mpsc::UnboundedSender<PodMsg>,
) {
    if kind != ProbeKind::Startup {
        while !*started.borrow() {
            if started.changed().await.is_err() {
                return;
            }
        }
    }
    tokio::time::sleep(Duration::from_secs(secs(&probe, "initialDelaySeconds", 0))).await;
    let period = Duration::from_secs(secs(&probe, "periodSeconds", 10).max(1));
    let timeout = Duration::from_secs(secs(&probe, "timeoutSeconds", 1).max(1));
    // Readiness checks start fast (25 ms, doubling up to the period) until
    // the first success, so a pod turns Ready as soon as its process listens
    // instead of one full period later. A readiness failure before the first
    // success changes nothing (the container is not ready yet). Startup and
    // liveness failures count toward a restart, so they keep the period.
    let mut fast = kind == ProbeKind::Readiness;
    let mut wait = Duration::from_millis(25).min(period);
    let mut first = true;
    loop {
        if !first {
            tokio::time::sleep(if fast { wait } else { period }).await;
            wait = (wait * 2).min(period);
        }
        first = false;
        if tx.is_closed() {
            return;
        }
        let Some(outcome) = sample(&*rt, &probe, &target, timeout).await else {
            // A runtime error tells us nothing about the container's health.
            continue;
        };
        if outcome.ok() {
            fast = false;
        }
        let result = ProbeResult { container: target.container.clone(), container_id: target.container_id.clone(), kind, outcome };
        if tx.send(PodMsg::Probe(result)).is_err() {
            return;
        }
    }
}

async fn sample<R: PodRuntime>(rt: &R, probe: &Value, target: &ProbeTarget, timeout: Duration) -> Option<Outcome> {
    let Some(command) = exec_command(probe) else {
        return Some(tokio::time::timeout(timeout, check_network(rt, probe, target, timeout)).await.unwrap_or(Outcome::Failure));
    };
    // Let the runtime enforce the command deadline. CRI needs additional
    // time for process setup and to deliver the result after command exit.
    for _ in 0..3 {
        if let Ok(ok) = rt.exec_check(&target.container_id, command.clone(), timeout).await {
            return Some(ok.into());
        }
    }
    None
}

fn exec_command(handler: &Value) -> Option<Vec<String>> {
    Some(handler.pointer("/exec/command")?.as_array()?.iter().filter_map(Value::as_str).map(str::to_string).collect())
}

/// Run a lifecycle hook handler (`postStart`/`preStop`: exec, httpGet,
/// tcpSocket or sleep); true when it succeeded.
pub(crate) async fn run_handler<R: PodRuntime>(rt: &R, handler: &Value, target: &ProbeTarget, timeout: Duration) -> bool {
    if let Some(command) = exec_command(handler) {
        return rt.exec_check(&target.container_id, command, timeout).await.unwrap_or(false);
    }
    tokio::time::timeout(timeout, async {
        if let Some(seconds) = handler.pointer("/sleep/seconds").and_then(Value::as_u64) {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            return true;
        }
        check_network(rt, handler, target, timeout).await.ok()
    }).await.unwrap_or(false)
}

async fn check_network<R: PodRuntime>(rt: &R, probe: &Value, target: &ProbeTarget, timeout: Duration) -> Outcome {
    if let Some(http) = probe.get("httpGet") {
        let Some(port) = resolve_port(http.get("port"), target) else { return Outcome::Failure };
        let host = http.get("host").and_then(Value::as_str).filter(|h| !h.is_empty()).unwrap_or(&target.host);
        let path = http.get("path").and_then(Value::as_str).unwrap_or("/");
        let headers: Vec<(String, String)> = http
            .get("httpHeaders")
            .and_then(Value::as_array)
            .map(|hs| {
                hs.iter()
                    .map(|h| {
                        (
                            h.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                            h.get("value").and_then(Value::as_str).unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let https = http.get("scheme").and_then(Value::as_str) == Some("HTTPS");
        return match dial(host, port, target).await {
            Dial::Direct(tcp) => http_get(tcp, host, port, path, &headers, https).await.unwrap_or(Outcome::Failure),
            Dial::Refused => Outcome::Failure,
            Dial::InPod(sandbox, remember) => {
                let scheme = if https { "https" } else { "http" };
                let mut command = vec!["wget".to_string(), "-q".into(), "-O".into(), "/dev/null".into(), "-T".into(), "1".into()];
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("User-Agent")) {
                    command.push("--header".into());
                    command.push("User-Agent: kube-probe/1.33".into());
                }
                for (k, v) in &headers {
                    command.push("--header".into());
                    command.push(format!("{k}: {v}"));
                }
                if https {
                    command.push("--no-check-certificate".into());
                }
                command.push(format!("{scheme}://{}{path}", host_port(host, port)));
                in_pod_ok(rt, &sandbox, command, timeout, remember).await.into()
            }
        };
    }
    if let Some(action) = probe.get("grpc").filter(|v| v.is_object()) {
        return grpc::check(rt, action, target, timeout).await.unwrap_or(false).into();
    }
    let port = probe.pointer("/tcpSocket/port");
    if let Some(port) = resolve_port(port, target) {
        let host = probe.pointer("/tcpSocket/host").and_then(Value::as_str).filter(|h| !h.is_empty()).unwrap_or(&target.host);
        return match dial(host, port, target).await {
            Dial::Direct(_) => Outcome::Success,
            Dial::Refused => Outcome::Failure,
            // `-e true`: connect, then exit at once with success.
            Dial::InPod(sandbox, remember) => {
                in_pod_ok(rt, &sandbox, vec!["nc".into(), host.into(), port.to_string(), "-e".into(), "true".into()], timeout, remember).await.into()
            }
        };
    }
    Outcome::Failure
}

enum Dial {
    Direct(TcpStream),
    Refused,
    /// The node has no working path to the pod address: probe from inside
    /// the pod's network namespace, through its sandbox. If the second
    /// field is set, remember it as unroutable once that works.
    InPod(String, Option<String>),
}

/// Pod addresses (or `address:port`s) the node could not reach directly.
/// With Docker in a VM the host's path to a container address can be
/// missing (Docker Desktop) or stay stale for a new address (OrbStack)
/// although the pod is fine, and a hostNetwork pod's loopback is the VM's,
/// not the node's; probes to these go through the pod's sandbox instead of
/// failing or waiting for a timeout each period.
static UNROUTABLE: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

/// How long a direct connect may take before the address counts as
/// unroutable. A listening socket on a local bridge answers in well under a
/// millisecond; a missing route never answers.
const DIRECT_CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

/// Whether the node failed to reach `addr` (an address, or `address:port`).
pub(crate) fn is_unroutable(addr: &str) -> bool {
    UNROUTABLE.lock().unwrap().as_ref().is_some_and(|s| s.contains(addr))
}

pub(crate) fn mark_unroutable(addr: &str) {
    UNROUTABLE.lock().unwrap().get_or_insert_default().insert(addr.to_string());
}

async fn dial(host: &str, port: u16, target: &ProbeTarget) -> Dial {
    let Some(sandbox) = target.sandbox_id.clone() else {
        return TcpStream::connect((host, port)).await.map_or(Dial::Refused, Dial::Direct);
    };
    let host_port = host_port(host, port);
    if is_unroutable(host) || is_unroutable(&host_port) {
        return Dial::InPod(sandbox, None);
    }
    match tokio::time::timeout(DIRECT_CONNECT_TIMEOUT, TcpStream::connect((host, port))).await {
        Ok(Ok(tcp)) => Dial::Direct(tcp),
        // On a hostNetwork pod, a refusal may only mean the process listens
        // on a loopback the node does not share (Docker in a VM).
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused && target.host_network => Dial::InPod(sandbox, Some(host_port)),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => Dial::Refused,
        _ => {
            mark_unroutable(host);
            Dial::InPod(sandbox, None)
        }
    }
}

async fn in_pod_ok<R: PodRuntime>(rt: &R, sandbox: &str, command: Vec<String>, timeout: Duration, remember: Option<String>) -> bool {
    let ok = rt.exec_check(sandbox, command, timeout).await.unwrap_or(false);
    if let Some(key) = remember.filter(|_| ok) {
        mark_unroutable(&key);
    }
    ok
}

fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

enum HttpStep {
    Follow(Url),
    Done(Outcome),
}

/// The caller times out the entire probe, including every connect, TLS
/// handshake and response. Never resolve or connect to a redirect's host.
async fn http_get(tcp: TcpStream, host: &str, port: u16, path: &str, headers: &[(String, String)], https: bool) -> anyhow::Result<Outcome> {
    let scheme = if https { "https" } else { "http" };
    let mut url = Url::parse(&format!("{scheme}://{}/{}", host_port(host, port), path.strip_prefix('/').unwrap_or(path)))?;
    let mut peer = tcp.peer_addr()?;
    let mut tcp = tcp;
    for attempt in 1..=10 {
        let mut req = hyper::Request::get(&url[url::Position::BeforePath..url::Position::AfterQuery]);
        let defaults = [
            ("Host", host_port(host, peer.port())),
            ("User-Agent", "kube-probe/1.33".into()),
            ("Accept", "*/*".into()),
        ];
        for (name, value) in defaults {
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
                req = req.header(name, value);
            }
        }
        for (name, value) in headers {
            req = req.header(name, value);
        }
        let req = req.header("Connection", "close").body(Empty::<Bytes>::new())?;
        let step = match url.scheme() {
            "https" => http_step(tls_connect_any(tcp, host).await?, req, &url).await?,
            "http" => http_step(tcp, req, &url).await?,
            _ => return Ok(Outcome::Failure),
        };
        match step {
            HttpStep::Done(result) => return Ok(result),
            HttpStep::Follow(next) => url = next,
        }
        // The kubelet rejects the tenth same-host redirect.
        if attempt == 10 {
            break;
        }
        let Some(port) = url.port_or_known_default() else { return Ok(Outcome::Failure) };
        peer.set_port(port);
        tcp = TcpStream::connect(peer).await?;
    }
    Ok(Outcome::Failure)
}

async fn http_step<S>(stream: S, req: hyper::Request<Empty<Bytes>>, url: &Url) -> anyhow::Result<HttpStep>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream)).await?;
    let exchange = async {
        let mut response = sender.send_request(req).await?;
        let status = response.status();
        if !status.is_success() && !status.is_redirection() {
            return Ok(HttpStep::Done(Outcome::Failure));
        }
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
            && let Some(location) = response.headers().get(hyper::header::LOCATION).filter(|v| !v.is_empty())
        {
            let next = url.join(location.to_str()?)?;
            if url.host() == next.host() {
                anyhow::ensure!(matches!(next.scheme(), "http" | "https"), "unsupported probe scheme");
                return Ok(HttpStep::Follow(next));
            }
        }
        // Like kubelet, read at most 10 KiB and include the body only for
        // a terminated redirect. Never expose a failure body in an event.
        let mut body = Vec::new();
        while body.len() < 10 * 1024 {
            let Some(frame) = response.body_mut().frame().await else { break };
            if let Ok(data) = frame?.into_data() {
                body.extend_from_slice(&data[..data.len().min(10 * 1024 - body.len())]);
            }
        }
        Ok(HttpStep::Done(if status.is_redirection() {
            Outcome::Warning(format!("Probe terminated redirects, Response body: {}", String::from_utf8_lossy(&body)))
        } else {
            Outcome::Success
        }))
    };
    // Poll the connection in this task so a timeout drops the socket too.
    tokio::pin!(exchange);
    tokio::select! {
        result = &mut exchange => result,
        result = conn => { result?; exchange.await }
    }
}

/// TLS over any stream without verifying the peer (probes, the API
/// server's `https:` pod proxy).
pub(crate) async fn tls_connect_any<IO>(tcp: IO, host: &str) -> std::io::Result<tokio_rustls::client::TlsStream<IO>>
where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    probe_tls(tcp, host, vec![]).await
}

async fn probe_tls<IO>(tcp: IO, host: &str, alpn: Vec<Vec<u8>>) -> std::io::Result<tokio_rustls::client::TlsStream<IO>>
where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, SignatureScheme};

    #[derive(Debug)]
    struct AnyCert(Arc<rustls::crypto::CryptoProvider>);
    impl ServerCertVerifier for AnyCert {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(std::io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
        .with_no_client_auth();
    config.alpn_protocols = alpn;
    let name = ServerName::try_from(host.to_string()).map_err(std::io::Error::other)?;
    tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn grpc_probe_requires_a_health_response_even_on_an_open_port() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let rt = super::super::podcert_e2e::FakeRuntime::default();
        let target = ProbeTarget {
            container: "app".into(), container_id: "id".into(), sandbox_id: None,
            host_network: false, host: addr.ip().to_string(), ports: vec![],
        };
        let timeout = Duration::from_millis(200);
        let tcp = json!({"tcpSocket":{"port":addr.port()}});
        assert_eq!(sample(&rt, &tcp, &target, timeout).await, Some(Outcome::Success));
        let grpc = json!({"grpc":{"port":addr.port()}});
        assert_eq!(sample(&rt, &grpc, &target, timeout).await, Some(Outcome::Failure));
    }

    async fn probe_listener(listener: &TcpListener, timeout: Duration) -> Outcome {
        let addr = listener.local_addr().unwrap();
        let rt = super::super::podcert_e2e::FakeRuntime::default();
        let target = ProbeTarget {
            container: "app".into(), container_id: "id".into(), sandbox_id: None,
            host_network: false, host: addr.ip().to_string(), ports: vec![],
        };
        let probe = json!({"httpGet": {
            "port": addr.port(), "path": "/start/probe?first",
            "httpHeaders": [{"name": "X-Probe", "value": "test"}]
        }});
        sample(&rt, &probe, &target, timeout).await.unwrap()
    }

    async fn reply(listener: &TcpListener, path: &str, status: &str, delay: Duration) {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut lines = BufReader::new(&mut tcp).lines();
        assert_eq!(lines.next_line().await.unwrap().unwrap(), format!("GET {path} HTTP/1.1"));
        let mut headers = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            if line.is_empty() {
                break;
            }
            headers.push(line);
        }
        assert!(headers.iter().any(|h| h.eq_ignore_ascii_case("x-probe: test")));
        tokio::time::sleep(delay).await;
        tcp.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn same_host_redirects_follow_relative_paths_and_final_status() {
        for (ip, status, expected) in [
            ("127.0.0.1", "500 Unhealthy", Outcome::Failure),
            ("::1", "200 OK", Outcome::Success),
        ] {
            let listener = TcpListener::bind((ip, 0)).await.unwrap();
            let other_port = TcpListener::bind((ip, 0)).await.unwrap();
            let serve = async {
                reply(&listener, "/start/probe?first", "302 Found\r\nLocation: ../healthz?a=b#ignored", Duration::ZERO).await;
                let redirect = format!("307 Temporary Redirect\r\nLocation: http://{}/final", other_port.local_addr().unwrap());
                reply(&listener, "/healthz?a=b", &redirect, Duration::ZERO).await;
                reply(&other_port, "/final", status, Duration::ZERO).await;
            };
            let run = async { tokio::join!(probe_listener(&listener, Duration::from_secs(3)), serve) };
            let (got, ()) = tokio::time::timeout(Duration::from_secs(4), run).await.unwrap();
            assert_eq!(got, expected);
        }
    }

    #[tokio::test]
    async fn redirect_loops_stop_after_ten_requests() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let serve = async {
            for _ in 0..10 {
                reply(&listener, "/start/probe?first", "301 Moved\r\nLocation: ?first", Duration::ZERO).await;
            }
        };
        let run = async { tokio::join!(probe_listener(&listener, Duration::from_secs(3)), serve) };
        let (got, ()) = tokio::time::timeout(Duration::from_secs(4), run).await.unwrap();
        assert_eq!(got, Outcome::Failure);
        assert!(tokio::time::timeout(Duration::from_millis(50), listener.accept()).await.is_err());
    }

    #[tokio::test]
    async fn redirect_chain_shares_one_timeout() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let serve = async {
            reply(&listener, "/start/probe?first", "308 Moved\r\nLocation: /ready", Duration::from_millis(300)).await;
            let (_tcp, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let start = tokio::time::Instant::now();
        tokio::select! {
            got = probe_listener(&listener, Duration::from_millis(600)) => assert_eq!(got, Outcome::Failure),
            _ = serve => panic!("the second request received a fresh timeout"),
        }
        assert!(start.elapsed() >= Duration::from_millis(600));
    }

    #[test]
    fn failures_described_by_what_the_probe_checks() {
        assert_eq!(describe(&json!({"httpGet": {"path": "/healthz", "port": 8080}})), "HTTP GET on port 8080/healthz failed or timed out");
        assert_eq!(describe(&json!({"httpGet": {"port": "web", "scheme": "HTTPS"}})), "HTTPS GET on port web/ failed or timed out");
        assert_eq!(describe(&json!({"tcpSocket": {"port": 5432}})), "TCP connect to port 5432 failed");
        assert_eq!(describe(&json!({"exec": {"command": ["cat", "/tmp/ok"]}})), r#"command ["cat", "/tmp/ok"] failed or timed out"#);
        assert_eq!(describe(&json!({"grpc": {"port": 9000}})), "gRPC health check on port 9000 failed");
    }

    #[test]
    fn readiness_failures_while_starting_are_not_reported() {
        let probe = json!({"periodSeconds": 5, "initialDelaySeconds": 2});
        let s = Duration::from_secs;
        // Never ready, within 2 + 5 * 3 s: still starting.
        assert!(!report_failure(ProbeKind::Readiness, false, 3, s(16), &probe));
        assert!(report_failure(ProbeKind::Readiness, false, 3, s(17), &probe));
        // It was ready and now fails: always.
        assert!(report_failure(ProbeKind::Readiness, true, 3, s(1), &probe));
        assert!(report_failure(ProbeKind::Liveness, false, 3, s(0), &probe));
        assert!(report_failure(ProbeKind::Startup, false, 3, s(0), &probe));
    }
}
