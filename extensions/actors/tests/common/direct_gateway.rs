//! Loopback-only ingress comparison, linked only into the opt-in integration
//! test executable. No runtime config reader, deployment or default route.
use super::*;
use http::{HeaderMap, Request, Response};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    convert::Infallible,
    io::{Read, Write},
    time::Instant,
};
use tokio::{net::TcpListener, task::JoinSet};
use tokio_rustls::TlsAcceptor;

pub(super) const CHILD: &str = "ACTORS_COMPARISON_CHILD";
const MCP: &str = "/v1alpha1/mcp";
const AUD: &str = "litek8s.dev/agentgateway";
const ISS: &str = "https://kubernetes.default.svc.cluster.local";
const MAX: usize = 65536;

pub(super) fn spawn(
    dir: &Path,
    proxy: SocketAddr,
    signer: SocketAddr,
    limited_probe: bool,
) -> Result<Listener> {
    let log = fs::File::create(dir.join("gateway.log"))?;
    let mut child = Listener(
        Command::new(std::env::current_exe()?)
            .current_dir(dir)
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", dir)
            .args([
                "--exact",
                "agentgateway::compare_gateway_routes",
                "--nocapture",
                "--test-threads=1",
            ])
            .stdin(Stdio::piped())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()?,
    );
    let bytes = serde_json::to_vec(&(proxy, signer, limited_probe))?;
    child
        .0
        .stdin
        .take()
        .context("missing control pipe")?
        .write_all(&bytes)?;
    Ok(child)
}

struct Bucket {
    max: u32,
    fill: u32,
    seconds: u64,
    remaining: u32,
    last: Instant,
}
impl Bucket {
    fn new(max: u32, fill: u32, seconds: u64) -> Self {
        Self {
            max,
            fill,
            seconds,
            remaining: max,
            last: Instant::now(),
        }
    }
    fn take(&mut self) -> bool {
        let periods = self.last.elapsed().as_secs() / self.seconds;
        if periods > 0 {
            self.remaining = (self.remaining + self.fill * periods.min(u64::from(self.max)) as u32)
                .min(self.max);
            self.last += Duration::from_secs(periods * self.seconds);
        }
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }
}

struct Front {
    address: String,
    signer: SocketAddr,
    peer: Client,
    http: Mutex<Bucket>,
    mcp: Mutex<Bucket>,
}

fn header<'a>(map: &'a HeaderMap, name: &str) -> Result<&'a str> {
    ensure!(
        map.get_all(name).iter().count() == 1,
        "missing or duplicate header"
    );
    Ok(map[name].to_str()?)
}

/// Validate the fixture projection on the outer hop, independently of the
/// live Pod and UID checks performed again by the real signer and connector.
fn validate(token: &str) -> Result<()> {
    ensure!(token.len() <= 16 * 1024, "oversize credential");
    let h = decode_header(token)?;
    ensure!(
        h.alg == Algorithm::ES256
            && h.kid.is_some()
            && h.jku.is_none()
            && h.jwk.is_none()
            && h.x5u.is_none()
            && h.x5c.is_none()
            && h.crit.is_none()
            && h.extras.is_empty(),
        "unexpected header"
    );
    let mut bytes = Vec::new();
    fs::File::open("cluster-jwks.json")?
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX, "oversize JWKS");
    let keys: Value = serde_json::from_slice(&bytes)?;
    let keys = keys["keys"].as_array().context("missing cluster keys")?;
    // Rotation can temporarily expose both generations. Select only the
    // named verification key, rejecting malformed or ambiguous trust sets.
    ensure!((1..=32).contains(&keys.len()), "invalid key count");
    let mut seen = std::collections::BTreeSet::new();
    let mut selected = None;
    for key in keys {
        let kid = key["kid"].as_str().context("missing key id")?;
        ensure!(
            (1..=128).contains(&kid.len())
                && kid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && seen.insert(kid)
                && key["alg"] == "ES256"
                && key["kty"] == "EC"
                && key["crv"] == "P-256"
                && key.get("d").is_none()
                && (key["use"].is_null() || key["use"] == "sig")
                && (key["key_ops"].is_null() || key["key_ops"] == json!(["verify"])),
            "invalid public key"
        );
        let decoded = DecodingKey::from_jwk(&serde_json::from_value(key.clone())?)?;
        if h.kid.as_deref() == Some(kid) {
            selected = Some(decoded);
        }
    }
    let key = selected.context("key no longer enrolled")?;
    let mut rules = Validation::new(Algorithm::ES256);
    rules.set_issuer(&[ISS]);
    rules.set_audience(&[AUD]);
    rules.set_required_spec_claims(&["exp", "nbf", "iss", "aud", "sub"]);
    rules.validate_nbf = true;
    rules.leeway = 0;
    let c = decode::<Value>(token, &key, &rules)?.claims;
    let issued = c["iat"].as_i64().context("missing iat")?;
    let nbf = c["nbf"].as_i64().context("missing nbf")?;
    let exp = c["exp"].as_i64().context("missing exp")?;
    let k = &c["kubernetes.io"];
    let job = &c["litek8s.dev"];
    let attempt = job["attempt"].as_str().context("missing attempt")?;
    ensure!(
        c["aud"] == json!([AUD])
            && c["iss"] == ISS
            && issued <= nbf
            && nbf <= now()
            && now() < exp
            && exp <= issued.saturating_add(600)
            && !attempt.is_empty()
            && job["route"] == "inventory"
            && k["namespace"] == "actors-jobs"
            && c["sub"] == format!("system:serviceaccount:actors-jobs:agent-{attempt}")
            && k["serviceaccount"]["name"] == format!("agent-{attempt}")
            && [
                &k["serviceaccount"]["uid"],
                &k["pod"]["uid"],
                &job["jobUid"],
                &job["run"]
            ]
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.is_empty())),
        "wrong workload"
    );
    Ok(())
}

type Reply = Response<Full<Bytes>>;
fn response(status: u16, body: Vec<u8>) -> Reply {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)))
        .expect("known status")
}

impl Front {
    async fn forward(&self, r: Request<Incoming>) -> Result<Reply> {
        let (parts, body) = r.into_parts();
        let h = &parts.headers;
        let path = parts.uri.path();
        ensure!(
            parts.method == "POST"
                && matches!(path, OP | MCP)
                && parts.uri.query().is_none()
                && parts.uri.authority().is_none()
                && header(h, "host")? == self.address
                && header(h, "content-type")? == "application/json",
            "unapproved route"
        );
        let token = header(h, "authorization")?
            .strip_prefix("Bearer ")
            .context("missing bearer")?;
        validate(token)?;
        let mut request = self
            .peer
            .post(format!("https://{}{path}", self.signer))
            .bearer_auth(token)
            .header("content-type", "application/json");
        let bucket = if path == MCP {
            ensure!(
                !h.contains_key("origin") && !h.contains_key("mcp-session-id"),
                "browser or session"
            );
            let version = header(h, "mcp-protocol-version")?;
            let accept = header(h, "accept")?;
            ensure!(
                matches!(version, "2025-06-18" | "2026-07-28")
                    && accept.contains("application/json")
                    && accept.contains("text/event-stream"),
                "unsupported MCP"
            );
            request = request
                .header("mcp-protocol-version", version)
                .header("accept", "application/json, text/event-stream");
            for name in ["mcp-method", "mcp-name"] {
                if h.contains_key(name) {
                    request = request.header(name, header(h, name)?);
                }
            }
            &self.mcp
        } else {
            &self.http
        };
        if !bucket.lock().unwrap().take() {
            return Ok(response(429, vec![]));
        }
        let Ok(body) = Limited::new(body, MAX).collect().await else {
            return Ok(response(413, vec![]));
        };
        let Ok(mut reply) = request.body(body.to_bytes()).send().await else {
            return Ok(response(503, vec![]));
        };
        let status = reply.status().as_u16();
        ensure!(
            matches!(
                status,
                200 | 202 | 400 | 401 | 403 | 404 | 409 | 413 | 429 | 503
            ),
            "unexpected signer status"
        );
        let mut data = vec![];
        while let Some(chunk) = reply.chunk().await? {
            ensure!(data.len() + chunk.len() <= MAX, "oversize response");
            data.extend_from_slice(&chunk);
        }
        Ok(response(status, data))
    }
}

pub(super) async fn run() -> Result<()> {
    let mut frame = vec![];
    std::io::stdin().take(129).read_to_end(&mut frame)?;
    ensure!(frame.len() <= 128, "invalid control frame");
    let (proxy, signer, limited_probe): (SocketAddr, SocketAddr, bool) =
        serde_json::from_slice(&frame)?;
    ensure!(
        proxy != signer
            && [proxy, signer]
                .iter()
                .all(|a| a.ip() == std::net::Ipv4Addr::LOCALHOST && a.port() > 1024),
        "loopback only"
    );
    let mut tls = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(
        CertificateDer::pem_file_iter("listener.pem")?.collect::<Result<Vec<_>, _>>()?,
        PrivateKeyDer::from_pem_file("listener.key")?,
    )?;
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    let tls = TlsAcceptor::from(Arc::new(tls));
    let peer = Client::builder()
        .https_only(true)
        .http1_only()
        .no_proxy()
        .tls_version_min(reqwest::tls::Version::TLS_1_3)
        .tls_certs_only([Certificate::from_pem(&fs::read("signer-ca.pem")?)?])
        .identity(Identity::from_pem(
            &[fs::read("agentgateway.pem")?, fs::read("agentgateway.key")?].concat(),
        )?)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(5))
        .build()?;
    let front = Arc::new(Front {
        address: proxy.to_string(),
        signer,
        peer,
        http: Mutex::new(if limited_probe {
            Bucket::new(12, 1, 60)
        } else {
            Bucket::new(64, 32, 1)
        }),
        mcp: Mutex::new(Bucket::new(64, 32, 1)),
    });
    let listener = TcpListener::bind(proxy).await?;
    let mut tasks = JoinSet::new();
    loop {
        let (stream, addr) = listener.accept().await?;
        while tasks.try_join_next().is_some() {}
        if tasks.len() >= 32 || !addr.ip().is_loopback() {
            continue;
        }
        let (tls, front) = (tls.clone(), front.clone());
        tasks.spawn(async move {
            let Ok(Ok(conn)) = timeout(Duration::from_secs(2), tls.accept(stream)).await else {
                return;
            };
            let mut http = http1::Builder::new();
            http.max_headers(48)
                .max_buf_size(16 * 1024)
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(2));
            let connected = Instant::now();
            let session = http.serve_connection(
                TokioIo::new(conn),
                service_fn(move |r| {
                    let front = front.clone();
                    async move {
                        let mut reply = front
                            .forward(r)
                            .await
                            .unwrap_or_else(|_| response(403, vec![]));
                        // Give a pooled client notice on a completed exchange
                        // before the hard connection lifetime expires.
                        if connected.elapsed() >= Duration::from_secs(10) {
                            reply.headers_mut().insert(
                                http::header::CONNECTION,
                                http::HeaderValue::from_static("close"),
                            );
                        }
                        Ok::<_, Infallible>(reply)
                    }
                }),
            );
            // Do not tear down a request mid-settlement at the connection
            // deadline. Stop accepting new work and drain one bounded reply.
            tokio::pin!(session);
            if timeout(Duration::from_secs(15), &mut session)
                .await
                .is_err()
            {
                session.as_mut().graceful_shutdown();
                let _ = timeout(Duration::from_secs(6), &mut session).await;
            }
        });
    }
}
