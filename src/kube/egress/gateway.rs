//! One fixed destination per route. The caller cannot supply a host,
//! path, tool, backend credentials or arbitrary upstream headers.
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response,
    body::{Body, Bytes, Incoming},
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};

use super::*;

mod relay;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    listen: SocketAddrV4,
    // A shared gateway owns TLS, authorization and credentials. By default
    // it binds the bridge directly. In a Pod only the TCP relay binds it.
    agent_gateway_route: Option<String>,
    agent_gateway_service: Option<relay::Service>,
    routes: BTreeMap<String, Route>,
}

/// An operator grants one concrete Pod. Replacing that Pod, its account
/// or namespace requires a new authorization, even with the same names.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Route {
    cluster_uid: String,
    namespace: String,
    namespace_uid: String,
    service_account: String,
    service_account_uid: String,
    pod: String,
    pod_uid: String,
    principal: String,
    run: Option<String>,
    attempt: Option<String>,
    job_uid: Option<String>,
    expires: i64,
    #[serde(default)]
    dns: Vec<String>,
    upstream: SocketAddrV4,
    tls_name: Option<String>,
    path: String,
    bearer: String,
    model: Option<String>,
    requests_per_minute: u32,
    tokens_per_minute: u64,
    concurrency: u32,
}

fn config(path: &Path) -> Result<Config> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid reads the process credentials and takes no arguments.
    let owner = unsafe { libc::geteuid() };
    ensure!(
        meta.is_file() && meta.uid() == owner && meta.permissions().mode() & 0o077 == 0,
        "expected a private egress policy file owned by the server user"
    );
    let mut bytes = Vec::new();
    file.take(1_048_577).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1_048_576, "egress policy is too large");
    // Do not propagate parser errors that may contain credential bytes.
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid egress policy"))?;
    ensure!(
        config.listen.port() >= 1024 && config.listen.port() != DNS_PORT && !(30000..=32767).contains(&config.listen.port()),
        "choose an unreserved gateway port outside the NodePort range"
    );
    if let Some(name) = &config.agent_gateway_route {
        ensure!(valid_name(name) && config.routes.is_empty(), "expected one shared gateway route and no fixed routes");
    } else {
        ensure!(config.agent_gateway_service.is_none(), "gateway service requires a shared route");
    }
    for route in config.routes.values() {
        let host = route.upstream.ip();
        ensure!(
            !host.is_unspecified()
                && !host.is_multicast()
                && !host.is_link_local()
                && !host.is_broadcast()
                && route.upstream.port() > 0
                && (host.is_loopback() || route.tls_name.is_some())
                && route.path.starts_with('/')
                && !route.path.starts_with("//")
                && !route.path.contains(['?', '#'])
                && !route.bearer.is_empty()
                && !route.principal.is_empty()
                && route.run.is_some() == route.attempt.is_some()
                && route.run.is_some() == route.job_uid.is_some(),
            "invalid egress route"
        );
    }
    Ok(config)
}

pub(in crate::kube) struct Gateway {
    pub(super) listen: SocketAddrV4,
    pub(super) agent_gateway_route: Option<String>,
    agent_gateway_service: Option<relay::Service>,
    pub(super) node: String,
    file: PathBuf,
    readers: Arc<Semaphore>,
    // One shared gateway, local soft limits. The configuration rejects
    // unsupported fields, including hard fleet caps.
    usage: Mutex<BTreeMap<String, Usage>>,
    sequence: AtomicU64,
}

struct Usage {
    since: Instant,
    active: u32,
    requests: u32,
    tokens: u64,
}

struct Permit<'a> {
    gateway: &'a Gateway,
    name: String,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.gateway.usage.lock().unwrap().get_mut(&self.name).unwrap().active -= 1;
    }
}

impl Gateway {
    pub(super) fn load(file: PathBuf, node: String) -> Result<Self> {
        let policy = config(&file)?;
        Ok(Self {
            listen: policy.listen,
            agent_gateway_route: policy.agent_gateway_route,
            agent_gateway_service: policy.agent_gateway_service,
            node,
            file,
            readers: Arc::new(Semaphore::new(16)),
            usage: Mutex::default(),
            sequence: AtomicU64::new(1),
        })
    }

    fn reserve(&self, name: &str, route: &Route, tokens: u64) -> Option<Permit<'_>> {
        let mut ledger = self.usage.lock().unwrap();
        ledger.retain(|_, v| v.active > 0 || v.since.elapsed() < Duration::from_secs(60));
        let count = ledger.entry(name.to_owned()).or_insert_with(|| Usage { since: Instant::now(), active: 0, requests: 0, tokens: 0 });
        if count.since.elapsed() >= Duration::from_secs(60) {
            count.since = Instant::now();
            count.requests = 0;
            count.tokens = 0;
        }
        if count.active >= route.concurrency
            || count.requests >= route.requests_per_minute
            || count.tokens.checked_add(tokens)? > route.tokens_per_minute
        {
            return None;
        }
        count.active += 1;
        count.requests += 1;
        count.tokens += tokens;
        Some(Permit { gateway: self, name: name.to_owned() })
    }

    pub(super) async fn start(self, api: &Arc<ApiState>) -> Result<()> {
        let listener = if self.agent_gateway_route.is_some() && self.agent_gateway_service.is_none() {
            None
        } else {
            Some(TcpListener::bind(self.listen).await.context("bind restricted HTTPS gateway")?)
        };
        let dns = SocketAddrV4::new(*self.listen.ip(), DNS_PORT);
        let udp = tokio::net::UdpSocket::bind(dns).await.context("bind restricted DNS UDP")?;
        let tcp = TcpListener::bind(dns).await.context("bind restricted DNS TCP")?;
        api.egress.set(self).map_err(|_| anyhow::anyhow!("egress already configured"))?;
        tokio::spawn(crate::kube::dns::serve_restricted(api.clone(), udp));
        tokio::spawn(crate::kube::dns::serve_restricted_tcp(api.clone(), tcp));
        if let Some(listener) = listener {
            tokio::spawn(serve(api.clone(), listener));
        }
        Ok(())
    }

    async fn policy(&self) -> Option<Config> {
        // A busy or unavailable policy store must not stall the API runtime
        // or cause a stale grant to be used after revocation.
        let permit = self.readers.clone().try_acquire_owned().ok()?;
        let file = self.file.clone();
        let config = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            config(&file).ok()
        }).await.ok()??;
        (config.listen == self.listen
            && config.agent_gateway_route == self.agent_gateway_route
            && config.agent_gateway_service == self.agent_gateway_service).then_some(config)
    }

    pub(in crate::kube) async fn allows_dns(&self, api: &ApiState, ip: IpAddr, name: &str) -> bool {
        self.agent_gateway_route.is_none() && self.policy().await.is_some_and(|policy| {
            policy
                .routes
                .iter()
                .any(|(key, route)| route.dns.iter().any(|entry| entry == name) && self.assignment(api, ip, key, route).is_some())
        })
    }

    fn assignment(&self, api: &ApiState, ip: IpAddr, name: &str, route: &Route) -> Option<(Value, Value)> {
        use crate::kube::store::ObjectKey;
        let ns = &route.namespace;
        let keys = [
            ObjectKey::new("", "namespaces", "", "kube-system"),
            ObjectKey::new("", "namespaces", "", ns),
            ObjectKey::new("", "serviceaccounts", ns, &route.service_account),
            ObjectKey::new("", "pods", ns, &route.pod),
            ObjectKey::new("", "nodes", "", &self.node),
            ObjectKey::new("batch", "jobs", ns, &route.service_account),
        ];
        // Verify all owners at one revision. A namespace deletion
        // and immediate recreation cannot splice together two grants.
        let [Some(cluster), Some(namespace), Some(account), Some(pod), Some(node), job] = api.store().guarded_snapshot(keys, std::iter::empty())?
        else {
            return None;
        };
        for (owner, uid) in
            [(&cluster, &route.cluster_uid), (&namespace, &route.namespace_uid), (&account, &route.service_account_uid), (&pod, &route.pod_uid)]
        {
            if uid.is_empty() || util::is_deleting(owner) || util::uid(owner) != *uid {
                return None;
            }
        }
        let annotations = &pod["metadata"]["annotations"];
        if let Some(uid) = &route.job_uid {
            let job = job?;
            if util::uid(&job) != *uid || !trusted_job(&namespace, &pod, &job)
                || job["metadata"]["annotations"][RUN].as_str() != route.run.as_deref()
                || job["metadata"]["annotations"][ATTEMPT].as_str() != route.attempt.as_deref()
                || !job_owns_account(&account, &job)
            {
                return None;
            }
        } else if !podsecurity::untrusted(Some(&namespace)) || super::super::microvm_shared::agent_run(&pod) {
            return None;
        }
        if route.expires <= chrono::Utc::now().timestamp()
            || util::is_terminal(&pod)
            || util::is_deleting(&node)
            || !can_dispatch(api, &pod, &self.node)
            || !podsecurity::requires_guard(&pod)
            || endpoint(&pod)? != self.listen
            || pod["spec"]["nodeName"] != self.node
            || pod["spec"]["serviceAccountName"] != route.service_account
            || pod["status"]["podIP"] != ip.to_string()
            || annotations[ROUTE] != name
        {
            return None;
        }
        Some((pod, node))
    }

    async fn authorize(&self, api: &ApiState, ip: IpAddr, token: &str, name: &str) -> Option<Route> {
        let claims = api.verified_service_account_claims(token)?;
        let now = chrono::Utc::now().timestamp();
        let exp = claims["exp"].as_i64()?;
        if claims["aud"] != json!([AUDIENCE])
            || exp <= now
            || claims["iat"].as_i64()? > now
            || exp.checked_sub(claims["iat"].as_i64()?)? != 600
            || claims["litek8s.dev"]["route"] != name
        {
            return None;
        }
        let route = self.policy().await?.routes.remove(name)?;
        let (_, node) = self.assignment(api, ip, name, &route)?;
        let binding = &claims["kubernetes.io"];
        if binding["node"]["name"] != self.node
            || binding["node"]["uid"] != util::uid(&node)
            || binding["namespace"] != route.namespace
            || binding["serviceaccount"]["name"] != route.service_account
            || binding["serviceaccount"]["uid"] != route.service_account_uid
            || binding["pod"]["name"] != route.pod
            || binding["pod"]["uid"] != route.pod_uid
            || claims["litek8s.dev"]["attempt"].as_str() != route.attempt.as_deref()
            || claims["litek8s.dev"]["run"].as_str() != route.run.as_deref()
            || claims["litek8s.dev"]["jobUid"].as_str() != route.job_uid.as_deref()
        {
            return None;
        }
        Some(route)
    }

    async fn dispatch<B: Body<Data = Bytes> + Send>(
        &self,
        api: &ApiState,
        ip: IpAddr,
        req: Request<B>,
        audit: &mut Value,
    ) -> Result<Bytes, StatusCode>
    where
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let (parts, body) = req.into_parts();
        let name = parts
            .uri
            .path()
            .strip_prefix("/v1/")
            .filter(|_| parts.uri.query().is_none() && parts.uri.authority().is_none())
            .ok_or(StatusCode::NOT_FOUND)?;
        let token = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let route = self.authorize(api, ip, token, name).await.ok_or(StatusCode::FORBIDDEN)?;
        *audit = json!({"route":name,"principal":route.principal,"namespaceUid":route.namespace_uid,
            "accountUid":route.service_account_uid,"podUid":route.pod_uid,"attempt":route.attempt});
        let body = Limited::new(body, 65_536).collect().await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?.to_bytes();
        let (body, tokens) = payload(&route, &parts.method, &body)?;
        audit["reservedTokens"] = json!(tokens);
        let valid = || async { self.authorize(api, ip, token, name).await.as_ref() == Some(&route) };
        if !valid().await {
            return Err(StatusCode::FORBIDDEN);
        }
        let _permit = self.reserve(name, &route, tokens).ok_or(StatusCode::TOO_MANY_REQUESTS)?;
        let request = forward(&route, body);
        tokio::pin!(request);
        loop {
            tokio::select! {
                result = &mut request => {
                    if !valid().await { return Err(StatusCode::FORBIDDEN) }
                    return result.map_err(|_| StatusCode::BAD_GATEWAY);
                }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {
                    if !valid().await { return Err(StatusCode::FORBIDDEN) }
                }
            }
        }
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    model: String,
    prompt: String,
    max_tokens: u32,
}

fn payload(route: &Route, method: &Method, body: &[u8]) -> Result<(Bytes, u64), StatusCode> {
    match (&route.model, method) {
        (None, &Method::GET) if body.is_empty() => Ok((Bytes::new(), 0)),
        (Some(model), &Method::POST) => {
            let req: Completion = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
            if req.model != *model || req.max_tokens == 0 {
                return Err(StatusCode::FORBIDDEN);
            }
            // Conservative UTF-8 byte estimate plus the requested output.
            let tokens = req.prompt.len() as u64 + u64::from(req.max_tokens);
            Ok((Bytes::from(serde_json::to_vec(&req).map_err(|_| StatusCode::BAD_REQUEST)?), tokens))
        }
        _ => Err(StatusCode::METHOD_NOT_ALLOWED),
    }
}

async fn forward(route: &Route, body: Bytes) -> Result<Bytes> {
    let host = route.tls_name.clone().unwrap_or_else(|| route.upstream.to_string());
    let request = Request::builder()
        .method(if route.model.is_some() { Method::POST } else { Method::GET })
        .uri(&route.path)
        .header("host", host)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", route.bearer))
        .body(Full::new(body))?;
    let tcp = TcpStream::connect(route.upstream).await?;
    // Drive the connection in this future so revocation or a deadline
    // closes the socket, including while collecting a response.
    async fn send<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(io: T, req: Request<Full<Bytes>>) -> Result<Bytes> {
        let (mut tx, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
        let collect = async move {
            let response = tx.send_request(req).await?;
            ensure!(response.status().is_success(), "upstream refused request");
            Limited::new(response.into_body(), 1_048_576)
                .collect()
                .await
                .map(|b| b.to_bytes())
                .map_err(|_| anyhow::anyhow!("upstream response too large"))
        };
        tokio::pin!(collect);
        tokio::select! {
            result = &mut collect => result,
            closed = connection => { closed?; collect.await }
        }
    }
    let response = if let Some(hostname) = &route.tls_name {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(hostname.clone())?;
        send(tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await?, request).await?
    } else {
        send(tcp, request).await?
    };
    ensure!(!response.windows(route.bearer.len()).any(|chunk| chunk == route.bearer.as_bytes()), "credential echoed by upstream");
    Ok(response)
}

async fn serve(api: Arc<ApiState>, listener: TcpListener) {
    let slots = Arc::new(Semaphore::new(64));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else { return };
        let Ok((socket, peer)) = listener.accept().await else { return };
        let api = api.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let gateway = api.egress.get().unwrap();
            if let Some(service) = &gateway.agent_gateway_service {
                // No TLS termination, client certificate handling or application
                // parsing in the server. Connections share the same slot limit.
                let relay = service.relay(&api, gateway, socket, peer.ip());
                let _ = tokio::time::timeout(Duration::from_secs(40), relay).await;
                return;
            }
            let Some(tls) = api.tls() else { return };
            let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(5), tls.accept(socket)).await else { return };
            let service = service_fn(move |req: Request<Incoming>| {
                let api = api.clone();
                async move {
                    let gateway = api.egress.get().unwrap();
                    let id = gateway.sequence.fetch_add(1, Ordering::Relaxed);
                    let now = Instant::now();
                    let mut audit = json!({});
                    let result = tokio::time::timeout(Duration::from_secs(30), gateway.dispatch(&api, peer.ip(), req, &mut audit))
                        .await
                        .unwrap_or(Err(StatusCode::GATEWAY_TIMEOUT));
                    let status = result.as_ref().err().copied().unwrap_or(StatusCode::OK);
                    eprintln!("egress: {}", json!({"id":id,"status":status.as_u16(),"latencyMs":now.elapsed().as_millis(),"identity":audit}));
                    let mut response = Response::new(Full::new(result.unwrap_or_default()));
                    *response.status_mut() = status;
                    Ok::<_, Infallible>(response)
                }
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .keep_alive(false)
                .max_buf_size(16_384)
                .serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(Duration::from_secs(40), connection).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{
        agent::{
            hub::AgentHub,
            protocol::{Frame, Message, read_frame, write_frame},
        },
        store::ObjectKey,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn shared_route_cannot_inherit_fixed_grants_or_use_a_reserved_port() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let load = |policy: Value| {
            std::fs::write(file.path(), policy.to_string()).unwrap();
            Gateway::load(file.path().into(), "worker".into())
        };
        let mut policy = json!({"listen":"10.42.0.1:8444","agentGatewayRoute":"tools","routes":{}});
        assert_eq!(load(policy.clone())?.agent_gateway_route.as_deref(), Some("tools"));
        for invalid in ["", ".. /", "foo/bar"] {
            policy["agentGatewayRoute"] = json!(invalid);
            assert!(load(policy.clone()).is_err());
        }
        policy["agentGatewayRoute"] = json!("tools");
        policy["listen"] = json!("10.42.0.1:1053");
        assert!(load(policy).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn egress_verifies_projection_and_revokes_a_pending_response() -> Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let (mut node, server) = tokio::io::duplex(1 << 16);
        let task = tokio::spawn(AgentHub::serve_agent(api.clone(), server, "10.42.0.1".into(), 6443, None));
        write_frame(
            &mut node,
            &Frame::Control(Message::Hello {
                node: json!({"metadata":{"name":"worker"},"spec":{"podCIDR":"10.42.0.0/24"},
                    "status":{"allocatable":{"cpu":"1","memory":"1Gi","pods":"10","ephemeral-storage":"1Gi"}}}),
                features: vec![FEATURE.into(), "network-policy-guard".into(), "required-network-guard-v1".into()],
            }),
        )
        .await?;
        assert!(matches!(read_frame(&mut node).await?, Some(Frame::Control(Message::Welcome { .. }))));
        let cluster = api.get_object("", "namespaces", "", "kube-system").unwrap();
        let create = |kind, ns, name, obj| api.store().create(ObjectKey::new("", kind, ns, name), obj).unwrap();
        create("namespaces", "", "demo", json!({"metadata":{"name":"demo","uid":"ns-1","labels":{(podsecurity::ISOLATION):"untrusted"}}}));
        create("serviceaccounts", "demo", "api", json!({"metadata":{"namespace":"demo","name":"api","uid":"sa-1"}}));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let file = tempfile::NamedTempFile::new()?;
        let mut policy = json!({"listen":"10.42.0.1:8443","routes":{"demo":{
            "clusterUid":util::uid(&cluster),"namespace":"demo","namespaceUid":"ns-1","serviceAccount":"api",
            "serviceAccountUid":"sa-1","pod":"client","podUid":"p-1","principal":"operator",
            "expires":chrono::Utc::now().timestamp()+300,"dns":["api.demo.svc.cluster.local"],
            "upstream":listener.local_addr()?.to_string(),"path":"/private","bearer":"private-backend-key",
            "requestsPerMinute":1,"tokensPerMinute":50,"concurrency":1
        }}});
        let write = |policy: &Value| std::fs::write(file.path(), policy.to_string());
        let mut mixed = policy.clone();
        mixed["agentGatewayRoute"] = json!("tools");
        write(&mixed)?;
        assert!(Gateway::load(file.path().into(), "worker".into()).is_err());
        write(&policy)?;
        api.egress.set(Gateway::load(file.path().into(), "worker".into())?).ok().unwrap();
        let gateway = api.egress.get().unwrap();
        let pod = json!({
            "metadata":{"namespace":"demo","name":"client","annotations":{(ROUTE):"demo"}},
            "spec":{"serviceAccountName":"api","automountServiceAccountToken":false,"nodeName":"worker",
                "containers":[{"name":"app","image":"example.test/client:v1"}],
                "volumes":[{"name":"gateway","projected":{"sources":[
                    {"serviceAccountToken":{"audience":AUDIENCE,"expirationSeconds":600,"path":"token"}}
                ]}}]}
        });
        // The same guarded network also supports a trusted OCI agent. Its
        // identity comes from a live Job and its owned account, never from
        // run annotations on a Pod.
        let image = format!("example.test/runner@sha256:{}", "1".repeat(64));
        create("namespaces", "", "jobs", json!({"metadata":{"name":"jobs","uid":"jobs-1",
            "annotations":{(TRUSTED_IMAGE):image,(TRUSTED_ROUTE):"agent"}}}));
        let owner = json!({"apiVersion":"batch/v1","kind":"Job","name":"agent-a","uid":"j-1"});
        create("serviceaccounts", "jobs", "agent-a", json!({"metadata":{"name":"agent-a","namespace":"jobs",
            "uid":"runner-sa","ownerReferences":[owner]}}));
        let mut runner = pod.clone();
        runner["spec"]["containers"][0]["image"] = json!(image);
        runner["spec"]["serviceAccountName"] = json!("agent-a");
        runner["metadata"] = json!({"namespace":"jobs","name":"worker-pod","annotations":{(ROUTE):"agent"}});
        let mut reference = owner;
        reference["controller"] = json!(true);
        runner["metadata"]["ownerReferences"] = json!([reference]);
        let job_key = ObjectKey::new("batch","jobs","jobs","agent-a");
        let mut job = api.store().create(job_key.clone(), json!({
            "metadata":{"namespace":"jobs","name":"agent-a","uid":"j-1","annotations":{(RUN):"r-1",(ATTEMPT):"a"}},
            "spec":{"suspend":false,"template":runner}
        })).unwrap();
        let mut stripped = runner.clone();
        stripped["metadata"]["annotations"] = json!({});
        assert!(api.create_object("", "pods", Some("jobs"), stripped).is_err());
        let mut runner = api.create_object("", "pods", Some("jobs"), runner).unwrap();
        assert!(podsecurity::requires_guard(&runner));
        assert!(!crate::kube::microvm_shared::agent_run(&runner));
        runner["status"] = json!({"phase":"Running","podIP":"10.42.0.4"});
        let runner = api.store().update(ObjectKey::new("", "pods", "jobs", "worker-pod"), runner, None).unwrap();
        let grant = api.mint_agent_token(&runner, "agent-a", AUDIENCE, 600).unwrap();
        let mut route = policy["routes"]["demo"].clone();
        for (key, value) in [("namespace","jobs"),("namespaceUid","jobs-1"),("serviceAccount","agent-a"),
            ("serviceAccountUid","runner-sa"),("pod","worker-pod"),("jobUid","j-1"),("attempt","a"),("run","r-1")] {
            route[key] = json!(value);
        }
        route["podUid"] = runner["metadata"]["uid"].clone();
        policy["routes"]["agent"] = route;
        write(&policy)?;
        let worker_ip = "10.42.0.4".parse()?;
        assert!(gateway.authorize(&api, worker_ip, &grant, "agent").await.is_some());
        policy["routes"]["agent"]["attempt"] = json!("later");
        write(&policy)?;
        assert!(gateway.authorize(&api, worker_ip, &grant, "agent").await.is_none());
        policy["routes"]["agent"]["attempt"] = json!("a");
        write(&policy)?;
        job["spec"]["suspend"] = json!(true);
        api.store().update(job_key, job, None).unwrap();
        assert!(gateway.authorize(&api, worker_ip, &grant, "agent").await.is_none());
        let mut model = gateway.policy().await.unwrap().routes.remove("demo").unwrap();
        model.model = Some("small".into());
        let completion = br#"{"model":"small","prompt":"hello","max_tokens":45}"#;
        let (_, cost) = payload(&model, &Method::POST, completion).unwrap();
        assert_eq!(cost, 50);
        let duplicate = br#"{"model":"other","model":"small","prompt":"hello","max_tokens":45}"#;
        assert_eq!(payload(&model, &Method::POST, duplicate), Err(StatusCode::BAD_REQUEST));
        assert!(payload(&model, &Method::POST, br#"{"model":"other","prompt":"hello","max_tokens":45}"#).is_err());
        assert!(payload(&model, &Method::POST, br#"{"model":"small","prompt":"hello","max_tokens":45,"tools":[]}"#).is_err());
        model.requests_per_minute = 3;
        let active = gateway.reserve("model", &model, cost).unwrap();
        assert!(gateway.reserve("model", &model, 0).is_none());
        drop(active);
        assert!(gateway.reserve("model", &model, 1).is_none());
        let mut host = pod.clone();
        host["spec"]["hostNetwork"] = json!(true);
        let submit = |pod| api.create_object("", "pods", Some("demo"), pod);
        assert!(submit(host).is_err());
        let mut run = pod.clone();
        run["metadata"]["annotations"][RUN] = json!("r");
        run["metadata"]["annotations"][ATTEMPT] = json!("a");
        let error = submit(run).unwrap_err();
        assert!(error.message.contains("verified TAP"), "{error}");
        let mut pod = submit(pod).unwrap();
        policy["routes"]["demo"]["podUid"] = pod["metadata"]["uid"].clone();
        write(&policy)?;
        pod["status"] = json!({"phase":"Running","podIP":"10.42.0.2"});
        let pod = api.store().update(ObjectKey::new("", "pods", "demo", "client"), pod, None).unwrap();
        let mut edited = pod.clone();
        edited["metadata"]["annotations"][ATTEMPT] = json!("b");
        assert!(admit(&api, &mut edited, Some(&pod)).is_err());
        let token = api.mint_agent_token(&pod, "api", AUDIENCE, 600).unwrap();
        let other = api.mint_agent_token(&pod, "api", "other-audience", 600).unwrap();
        let attempt = api.mint_agent_token(&edited, "api", AUDIENCE, 600).unwrap();
        let ip: IpAddr = "10.42.0.2".parse()?;
        assert!(can_dispatch(&api, &pod, "worker"));
        assert!(!can_dispatch(&api, &pod, "remote"));
        assert!(gateway.authorize(&api, ip, &other, "demo").await.is_none());
        assert!(gateway.authorize(&api, ip, &attempt, "demo").await.is_none());
        assert!(gateway.authorize(&api, "10.42.0.3".parse()?, &token, "demo").await.is_none());
        assert!(gateway.allows_dns(&api, ip, "api.demo.svc.cluster.local").await);
        assert!(!gateway.allows_dns(&api, ip, "example.com").await);
        let req = || {
            Request::get("/v1/demo")
                .header("authorization", format!("Bearer {token}"))
                .header("cookie", "caller-cookie")
                .body(Full::new(Bytes::new()))
                .unwrap()
        };
        let mut audit = Value::Null;
        let upstream = async {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut bytes = [0u8; 4096];
            let n = client.read(&mut bytes).await.unwrap();
            let request = std::str::from_utf8(&bytes[..n]).unwrap();
            assert!(request.starts_with("GET /private HTTP/1.1"));
            assert!(request.contains("Bearer private-backend-key"));
            assert!(!request.contains(&token) && !request.contains("caller-cookie"));
            client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
        };
        let (response, ()) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(gateway.dispatch(&api, ip, req(), &mut audit), upstream) })
                .await?;
        assert_eq!(response.unwrap(), "ok");
        assert!(!audit.to_string().contains("private-backend-key") && !audit.to_string().contains(&token));
        assert_eq!(gateway.dispatch(&api, ip, req(), &mut audit).await, Err(StatusCode::TOO_MANY_REQUESTS));
        policy["routes"]["demo"]["requestsPerMinute"] = json!(2);
        policy["routes"]["demo"]["bearer"] = json!("rotated-backend-key");
        write(&policy)?;
        let revoke = async {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut bytes = [0u8; 4096];
            let n = client.read(&mut bytes).await.unwrap();
            assert!(std::str::from_utf8(&bytes[..n]).unwrap().contains("Bearer rotated-backend-key"));
            policy["routes"]["demo"]["namespaceUid"] = json!("recreated");
            write(&policy).unwrap();
            assert_eq!(client.read(&mut bytes).await.unwrap(), 0);
        };
        let (response, ()) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(gateway.dispatch(&api, ip, req(), &mut audit), revoke) }).await?;
        assert_eq!(response, Err(StatusCode::FORBIDDEN));
        assert!(!gateway.allows_dns(&api, ip, "api.demo.svc.cluster.local").await);
        task.abort();
        Ok(())
    }
}
