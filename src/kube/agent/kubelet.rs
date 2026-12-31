//! The slice of the kubelet's own HTTPS API that cluster add-ons scrape:
//! fixed, authorized reads shared with the API server node proxy.

mod reads;
pub(super) use reads::{ProbeCounts, read_stream};
use protocol::NodeRead;

use std::convert::Infallible;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde_json::json;
use sysinfo::System;
use tokio_rustls::TlsAcceptor;

use super::Agent;
use super::protocol::{self, Frame, KubeletPod, KubeletPodStatus, MAX_KUBELET_PODS, MAX_KUBELET_PODS_BYTES, PodIdentity};
use super::runtime::PodRuntime;

pub(crate) const PORT: u16 = 10250;

/// Node CPU as a monotonic counter, integrated from usage samples.
struct NodeCpu {
    system: System,
    total_seconds: f64,
    last: Instant,
}

fn node_cpu() -> &'static Mutex<NodeCpu> {
    static CPU: OnceLock<Mutex<NodeCpu>> = OnceLock::new();
    CPU.get_or_init(|| {
        let mut system = System::new();
        system.refresh_cpu_usage();
        system.refresh_memory();
        Mutex::new(NodeCpu { system, total_seconds: 0.0, last: Instant::now() })
    })
}

async fn acceptor<R: PodRuntime>(agent: &Agent<R>) -> anyhow::Result<TlsAcceptor> {
    use anyhow::Context;
    let link = agent.link().context("node has no API connection")?;
    let identity = link.get("kubelet-serving-identity", "", &agent.config().node_name).await?
        .context("the API server did not issue a kubelet serving certificate")?;
    let cert = CertificateDer::from_pem_slice(identity["certificate"].as_str().context("no kubelet certificate")?.as_bytes())?;
    let key = PrivateKeyDer::from_pem_slice(identity["key"].as_str().context("no kubelet key")?.as_bytes())?;
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub(crate) async fn serve<R: PodRuntime>(agent: Arc<Agent<R>>, port: u16) {
    use std::time::Duration;
    let mut tls = loop {
        match acceptor(&agent).await {
            Ok(tls) => break tls,
            Err(_) => tokio::time::sleep(Duration::from_secs(5)).await,
        }
    };
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(listener) => listener,
        Err(error) => return eprintln!("node-agent: kubelet endpoint disabled: cannot listen on :{port}: {error}"),
    };
    let mut renew = tokio::time::Instant::now() + Duration::from_secs(1_800);
    let mut expiry = tokio::time::Instant::now() + Duration::from_secs(3_540);
    let capacity = Arc::new(tokio::sync::Semaphore::new(64));
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(renew) => {
                match acceptor(&agent).await {
                    Ok(new) => {
                        tls = new;
                        renew = tokio::time::Instant::now() + Duration::from_secs(1_800);
                        expiry = tokio::time::Instant::now() + Duration::from_secs(3_540);
                    }
                    Err(error) => {
                        eprintln!("node-agent: kubelet serving certificate renewal: {error}");
                        renew = tokio::time::Instant::now() + Duration::from_secs(30);
                    }
                }
            }
            incoming = listener.accept() => {
                let Ok((stream, _)) = incoming else { continue };
                let Ok(permit) = capacity.clone().try_acquire_owned() else { continue };
                if tokio::time::Instant::now() >= expiry {
                    continue;
                }
                let (tls, agent) = (tls.clone(), agent.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(5), tls.accept(stream)).await else { return };
                    let service = service_fn(move |req| {
                        let agent = agent.clone();
                        async move { Ok::<_, Infallible>(handle(agent, req).await) }
                    });
                    let _ = tokio::time::timeout(Duration::from_secs(15),
                        http1::Builder::new().serve_connection(TokioIo::new(stream), service)).await;
                });
            }
        }
    }
}

fn text(code: StatusCode, content_type: &'static str, body: String) -> Response<Full<Bytes>> {
    let mut resp = Response::new(Full::new(Bytes::from(body)));
    *resp.status_mut() = code;
    resp.headers_mut().insert(hyper::header::CONTENT_TYPE, hyper::header::HeaderValue::from_static(content_type));
    resp
}

async fn handle<R: PodRuntime, B>(agent: Arc<Agent<R>>, req: Request<B>) -> Response<Full<Bytes>> {
    let path = req.uri().path();
    let head = req.method() == hyper::Method::HEAD;
    if req.method() != hyper::Method::GET && !head {
        return text(StatusCode::METHOD_NOT_ALLOWED, "text/plain", "GET or HEAD required".into());
    }
    let read = match path {
        "/runningpods/" | "/runningpods" => Some(NodeRead::RunningPods),
        "/stats/summary" => Some(NodeRead::Summary),
        "/metrics/cadvisor" => Some(NodeRead::Cadvisor),
        "/metrics/probes" => Some(NodeRead::Probes),
        "/logs/" | "/logs" => Some(NodeRead::Logs),
        _ => None,
    };
    let content_type = match path {
        _ if read.is_some() => read.unwrap().content_type(),
        "/metrics" | "/metrics/resource" => "text/plain; version=0.0.4",
        "/pods" => "application/json",
        "/healthz" => "text/plain",
        _ => return text(StatusCode::NOT_FOUND, "text/plain", "404 page not found".into()),
    };
    {
        let auth = req.headers().get(hyper::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok()).unwrap_or_default();
        let Some(token) = crate::kube::authn::bearer_token(auth).filter(|token| token.len() <= 32 * 1024) else {
            return text(StatusCode::UNAUTHORIZED, "text/plain", "bearer authentication required".into());
        };
        let Some(link) = agent.link() else {
            return text(StatusCode::SERVICE_UNAVAILABLE, "text/plain", "authorization unavailable".into());
        };
        let review = json!({"token": token, "path": path, "method": req.method().as_str()}).to_string();
        let code = match tokio::time::timeout(std::time::Duration::from_secs(4), link.get("kubelet-access-review", "", &review)).await {
            Ok(Ok(Some(reply))) => match reply["code"].as_u64() {
                Some(200) => StatusCode::OK,
                Some(401) => StatusCode::UNAUTHORIZED,
                Some(403) => StatusCode::FORBIDDEN,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            },
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        if code != StatusCode::OK {
            return text(code, "text/plain", code.canonical_reason().unwrap_or("request refused").into());
        }
    }
    let query = req.uri().query().unwrap_or_default();
    if read == Some(NodeRead::Logs) && protocol::log_query(query).is_none() {
        return text(StatusCode::BAD_REQUEST, "text/plain", "invalid log query".into());
    }
    if head {
        return text(StatusCode::OK, content_type, String::new());
    }
    let body = match path {
        "/healthz" => "ok".into(),
        "/metrics" => kubelet_metrics(&agent).await,
        "/metrics/resource" => resource_metrics(&agent).await,
        "/pods" => match pod_views(&agent) {
            Some(items) => protocol::kubelet_pod_list(items).to_string(),
            None => return text(StatusCode::SERVICE_UNAVAILABLE, "text/plain", "pod inventory too large".into()),
        },
        _ => match reads::render(&agent, read.unwrap(), query).await {
            Some(body) => body,
            None => return text(StatusCode::SERVICE_UNAVAILABLE, "text/plain", "node read unavailable".into()),
        },
    };
    text(StatusCode::OK, content_type, body)
}

fn pod_views<R: PodRuntime>(agent: &Agent<R>) -> Option<Vec<KubeletPod>> {
    let views = agent.views.lock().unwrap();
    if views.len() > MAX_KUBELET_PODS {
        return None;
    }
    let mut budget = MAX_KUBELET_PODS_BYTES;
    views.iter().map(|(uid, v)| {
        budget = budget.checked_sub(uid.len() + v.name.len() + v.namespace.len() + v.ip.as_ref().map_or(0, String::len))?;
        Some(KubeletPod {
            metadata: PodIdentity { uid: uid.clone(), name: v.name.clone(), namespace: v.namespace.clone() },
            status: KubeletPodStatus { pod_ip: v.ip.clone(), phase: v.phase.into() },
        })
    }).collect()
}

pub(super) async fn pods_stream<R: PodRuntime>(agent: Arc<Agent<R>>, link: Arc<super::Link>, stream: u32) {
    let data = pod_views(&agent).and_then(|pods| serde_json::to_vec(&pods).ok());
    let Some(data) = data.filter(|v| v.len() <= MAX_KUBELET_PODS_BYTES) else {
        return super::finish(&link, stream, None, Some("pod inventory too large".into())).await;
    };
    if link.tx.send(Frame::Data { stream, channel: 1, bytes: data.into() }).await.is_ok() {
        super::finish(&link, stream, None, None).await;
    }
}

pub(super) async fn metrics_stream<R: PodRuntime>(agent: Arc<Agent<R>>, link: Arc<super::Link>, stream: u32, resource: bool) {
    let data = if resource { resource_metrics(&agent).await } else { kubelet_metrics(&agent).await };
    if data.len() > protocol::MAX_KUBELET_METRICS_BYTES {
        return super::finish(&link, stream, None, Some("kubelet metrics too large".into())).await;
    }
    if link.tx.send(Frame::Data { stream, channel: 1, bytes: data.into() }).await.is_ok() {
        super::finish(&link, stream, None, None).await;
    }
}

/// Node, Pod and volume gauges and cumulative container terminations.
async fn kubelet_metrics<R: PodRuntime>(agent: &Agent<R>) -> String {
    let claims = agent.metric_claims();
    let stats = agent.volume_stats.clone();
    let volumes = tokio::task::spawn_blocking(move || stats.lock().unwrap().samples(&claims)).await.unwrap_or_default();
    let node = agent.config().node_name.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let running = agent.views.lock().unwrap().values().filter(|v| v.sandbox.is_some() && !v.terminal).count();
    let mut out = format!(
        "# HELP kubelet_node_name Name of this node.\n\
         # TYPE kubelet_node_name gauge\n\
         kubelet_node_name{{node=\"{node}\"}} 1\n\
         # HELP kubelet_running_pods Pods with a running sandbox.\n\
         # TYPE kubelet_running_pods gauge\n\
         kubelet_running_pods {running}\n"
    );
    for (labels, value) in volumes.into_iter().chain(super::obs::volume_manager_metrics(agent)) {
        crate::obs::expo::write_sample(&mut out, &labels, value, None);
    }
    let counts = agent.terminated_containers.lock().unwrap();
    if !counts.is_empty() {
        out.push_str("# HELP kubelet_terminated_containers_total [ALPHA] Cumulative number of container terminations.\n\
                      # TYPE kubelet_terminated_containers_total counter\n");
        for ((kind, code, reason), count) in counts.iter() {
            let _ = writeln!(out, r#"kubelet_terminated_containers_total{{container_type="{kind}",exit_code="{code}",reason="{reason}"}} {count}"#);
        }
    }
    out
}

/// The kubelet's `/metrics/resource` in Prometheus text format.
async fn resource_metrics<R: PodRuntime>(agent: &Agent<R>) -> String {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (cpu_seconds, memory) = {
        let mut cpu = node_cpu().lock().unwrap();
        cpu.system.refresh_cpu_usage();
        cpu.system.refresh_memory();
        let elapsed = cpu.last.elapsed().as_secs_f64();
        cpu.last = Instant::now();
        let cores = cpu.system.cpus().len().max(1) as f64;
        let usage = cpu.system.global_cpu_usage() as f64 / 100.0;
        cpu.total_seconds += usage * cores * elapsed;
        (cpu.total_seconds, cpu.system.used_memory())
    };
    let views = agent.views.lock().unwrap().clone();
    let mut containers = Vec::new();
    for view in views.values() {
        for (name, (id, _)) in &view.containers {
            if let Some(id) = id {
                containers.push((view.namespace.clone(), view.name.clone(), name.clone(), id.clone()));
            }
        }
    }
    let rt = agent.runtime().clone();
    let stats = futures_util::future::join_all(containers.iter().map(|(_, _, _, id)| {
        let rt = rt.clone();
        let id = id.clone();
        async move { rt.stats(&id).await.ok().flatten() }
    }))
    .await;

    let mut out = String::new();
    fn metric(out: &mut String, name: &str, kind: &str, help: &str) {
        let _ = writeln!(out, "# HELP {name} [STABLE] {help}\n# TYPE {name} {kind}");
    }
    metric(&mut out, "node_cpu_usage_seconds_total", "counter", "Cumulative cpu time consumed by the node in core-seconds");
    let _ = writeln!(out, "node_cpu_usage_seconds_total {cpu_seconds} {now_ms}");
    metric(&mut out, "node_memory_working_set_bytes", "gauge", "Current working set of the node in bytes");
    let _ = writeln!(out, "node_memory_working_set_bytes {memory} {now_ms}");
    let mut pods: std::collections::BTreeMap<(String, String), (f64, u64)> = Default::default();
    let mut cpu_lines = String::new();
    let mut mem_lines = String::new();
    for ((ns, pod, container, _), stat) in containers.iter().zip(&stats) {
        let Some((cpu_ns, mem)) = stat else { continue };
        let labels = format!("container=\"{container}\",namespace=\"{ns}\",pod=\"{pod}\"");
        let cpu = *cpu_ns as f64 / 1e9;
        let _ = writeln!(cpu_lines, "container_cpu_usage_seconds_total{{{labels}}} {cpu} {now_ms}");
        let _ = writeln!(mem_lines, "container_memory_working_set_bytes{{{labels}}} {mem} {now_ms}");
        let entry = pods.entry((ns.clone(), pod.clone())).or_default();
        entry.0 += cpu;
        entry.1 += mem;
    }
    metric(&mut out, "container_cpu_usage_seconds_total", "counter", "Cumulative cpu time consumed by the container in core-seconds");
    out.push_str(&cpu_lines);
    metric(&mut out, "container_memory_working_set_bytes", "gauge", "Current working set of the container in bytes");
    out.push_str(&mem_lines);
    metric(&mut out, "pod_cpu_usage_seconds_total", "counter", "Cumulative cpu time consumed by the pod in core-seconds");
    for ((ns, pod), (cpu, _)) in &pods {
        let _ = writeln!(out, "pod_cpu_usage_seconds_total{{namespace=\"{ns}\",pod=\"{pod}\"}} {cpu} {now_ms}");
    }
    metric(&mut out, "pod_memory_working_set_bytes", "gauge", "Current working set of the pod in bytes");
    for ((ns, pod), (_, mem)) in &pods {
        let _ = writeln!(out, "pod_memory_working_set_bytes{{namespace=\"{ns}\",pod=\"{pod}\"}} {mem} {now_ms}");
    }
    metric(&mut out, "scrape_error", "gauge", "1 if there was an error while getting container metrics, 0 otherwise");
    out.push_str("scrape_error 0\n");
    out
}

#[cfg(test)]
fn grant_token(api: &Arc<crate::kube::ApiState>, name: &str, verb: &str, resource: &str, node: &str) -> anyhow::Result<String> {
    use crate::kube::rbac::GROUP;

    api.create_object("", "serviceaccounts", Some("default"), json!({"metadata": {"name": name}}))?;
    api.create_object(GROUP, "clusterroles", None, json!({
        "metadata": {"name": name},
        "rules": [{"apiGroups": [""], "verbs": [verb], "resources": [resource], "resourceNames": [node]}]
    }))?;
    api.create_object(GROUP, "clusterrolebindings", None, json!({
        "metadata": {"name": name},
        "roleRef": {"apiGroup": GROUP, "kind": "ClusterRole", "name": name},
        "subjects": [{"kind": "ServiceAccount", "namespace": "default", "name": name}]
    }))?;
    Ok(api.mint_token("default", name, vec![], 600, None)?.0)
}

#[tokio::test]
async fn kubelet_pod_proxy_authorizes_the_exact_node_and_port() -> anyhow::Result<()> {
    use crate::kube::{authn, rbac, server::ApiState};

    let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
    api.set_authorization_mode(rbac::Mode::Rbac);
    let api = Arc::new(api);
    let proxy = grant_token(&api, "proxy", "get", "nodes/proxy", "n1:10250")?;
    let bare = grant_token(&api, "bare", "get", "nodes/proxy", "n1")?;
    let direct = grant_token(&api, "direct", "get", "nodes/pods", "n1:10250")?;
    let metrics = grant_token(&api, "metrics", "get", "nodes/metrics", "n1:10250")?;
    let node = grant_token(&api, "node", "get", "nodes", "n1:10250")?;
    for (token, target, allowed) in [
        (&proxy, "n1:10250", true), (&proxy, "n2:10250", false), (&proxy, "n1", false),
        (&bare, "n1", true), (&bare, "n1:10250", false),
        (&direct, "n1:10250", false), (&node, "n1:10250", false), (&metrics, "n1:10250", false),
    ] {
        let mut headers = hyper::HeaderMap::new();
        headers.insert(hyper::header::AUTHORIZATION, format!("Bearer {token}").parse()?);
        for suffix in ["pods", "metrics", "metrics/resource", "metrics/cadvisor", "metrics/probes", "stats/summary", "runningpods/"] {
            let path = format!("/api/v1/nodes/{target}/proxy/{suffix}");
            let result = authn::check(&api, &hyper::Method::GET, &path, &Default::default(), &headers, &Default::default(), None).await;
            assert_eq!(result.err().map(|e| e.code), (!allowed).then_some(StatusCode::FORBIDDEN), "{path}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn kubelet_pod_proxy_reports_worker_phase_during_pre_stop() -> anyhow::Result<()> {
    use crate::kube::server::{Req, route};
    use super::podcert_e2e::{connected_agent, eventually};
    use http_body_util::BodyExt;
    use hyper::Method;
    use serde_json::Value;

    let root = tempfile::tempdir()?;
    let (api, agent) = connected_agent(root.path()).await;
    // Only the agent has these Pods. The hookless sibling confirms that
    // teardown has started while the main process remains in preStop.
    let mut pod = json!({
        "metadata": {"name": "draining", "namespace": "default", "uid": "running"},
        "spec": {"containers": [
            {"name": "app", "image": "cached:test", "lifecycle": {"preStop": {"sleep": {"seconds": 60}}}},
            {"name": "short", "image": "cached:test"}
        ]}
    });
    agent.upsert(pod.clone());
    agent.upsert(json!({
        "metadata": {"name": "waiting", "namespace": "default", "uid": "pending"},
        "spec": {"containers": [{"name": "app", "image": "missing:test", "imagePullPolicy": "Never"}]}
    }));
    eventually("the running and waiting workers", || {
        let views = agent.views.lock().unwrap();
        (views.contains_key("pending") && views.get("running")?.containers.values().filter(|(id, _)| id.is_some()).count() == 2).then_some(())
    }).await;
    pod["metadata"]["deletionTimestamp"] = json!(chrono::Utc::now().to_rfc3339());
    agent.upsert(pod);
    eventually("the hookless sibling to stop", || (agent.runtime().stops.lock().unwrap().len() == 1).then_some(())).await;
    let token = grant_token(&api, "kubelet", "get", "nodes/pods", "n1")?;
    let direct = Request::builder().uri("/pods").header(hyper::header::AUTHORIZATION, format!("Bearer {token}")).body(())?;
    let direct = handle(agent.clone(), direct).await;
    assert_eq!(direct.status(), StatusCode::OK);
    let direct: Value = serde_json::from_slice(&direct.into_body().collect().await?.to_bytes())?;
    let request = Req::for_test(Method::GET, "", "", b"");
    for path in ["/api/v1/nodes/n1:10250/proxy/pods", "/api/v1/nodes/n1/proxy/pods"] {
        let response = route(&api, path, &request, None).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let list: Value = serde_json::from_slice(&body)?;
        assert_eq!(list["kind"], "PodList");
        assert_eq!(list["apiVersion"], "v1");
        assert_eq!(list, direct);
        let items = list["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        for (id, phase) in [("running", "Running"), ("pending", "Pending")] {
            let item = items.iter().find(|p| p["metadata"]["uid"] == id).unwrap();
            assert_eq!(item["status"]["phase"], phase);
            assert!(item.get("spec").is_none());
        }
    }
    for path in [
        "/api/v2/nodes/n1/proxy/pods",
        "/api/v1/nodes/n1:10255/proxy/pods", "/api/v1/nodes/https:n1:10250/proxy/pods",
        "/api/v1/nodes/n1/proxy/pods/other", "/api/v1/nodes/n1/proxy/metrics/cadvisor/extra",
    ] {
        assert!(route(&api, path, &request, None).await.is_err(), "{path}");
    }
    let post = Req::for_test(Method::POST, "", "", b"");
    assert!(route(&api, "/api/v1/nodes/n1/proxy/pods", &post, None).await.is_err());
    agent.tell("running", super::pod::PodMsg::Delete { force: true });
    agent.tell("pending", super::pod::PodMsg::Delete { force: true });
    eventually("both workers to exit", || agent.views.lock().unwrap().is_empty().then_some(())).await;
    agent.views.lock().unwrap().insert("oversized".into(), super::PodView {
        name: "x".repeat(MAX_KUBELET_PODS_BYTES), ..Default::default()
    });
    let response = route(&api, "/api/v1/nodes/n1/proxy/pods", &request, None).await;
    assert_eq!(response.err().unwrap().code, StatusCode::SERVICE_UNAVAILABLE);
    Ok(())
}

#[tokio::test]
async fn kubelet_pod_proxy_requires_the_requested_agents_capability() -> anyhow::Result<()> {
    use crate::kube::server::{Req, route};
    use super::hub::AgentHub;
    use super::protocol::{Message, write_frame};

    let root = tempfile::tempdir()?;
    let (api, _connected) = super::podcert_e2e::connected_agent(root.path()).await;
    let request = Req::for_test(hyper::Method::GET, "", "", b"");
    let (mut old, server) = tokio::io::duplex(8192);
    let task = tokio::spawn(AgentHub::serve_agent(api.clone(), server, "10.0.0.1".into(), 6443, None));
    write_frame(&mut old, &Frame::Control(Message::Hello {
        node: json!({"metadata": {"name": "old"}}), features: vec![],
    })).await?;
    super::podcert_e2e::eventually("legacy agent connection", || api.hub.is_connected("old").then_some(())).await;
    api.create_object("", "nodes", None, json!({"metadata": {"name": "offline"}}))?;
    for (name, code) in [
        ("missing", StatusCode::NOT_FOUND), ("old", StatusCode::SERVICE_UNAVAILABLE), ("offline", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        for suffix in ["pods", "metrics", "metrics/resource", "metrics/cadvisor", "metrics/probes", "stats/summary", "runningpods/"] {
            let path = format!("/api/v1/nodes/{name}:10250/proxy/{suffix}");
            let response = route(&api, &path, &request, None).await;
            assert_eq!(response.err().unwrap().code, code, "{path}");
        }
    }
    assert_eq!(api.hub.stream_count(), 0);
    task.abort();
    Ok(())
}

#[tokio::test]
async fn kubelet_proxy_reads_agent_metrics_on_fixed_get_routes() -> anyhow::Result<()> {
    use crate::kube::server::{Req, route};
    use http_body_util::BodyExt;
    use hyper::Method;

    let root = tempfile::tempdir()?;
    let (api, agent) = super::podcert_e2e::connected_agent(root.path()).await;
    let get = Req::for_test(Method::GET, "timeout=45s", "", b"");
    for target in ["n1:10250", "n1"] {
        for suffix in ["metrics", "metrics/resource"] {
            let path = format!("/api/v1/nodes/{target}/proxy/{suffix}");
            let response = route(&api, &path, &get, None).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[hyper::header::CONTENT_TYPE], "text/plain; version=0.0.4");
            let body = response.into_body().collect().await?.to_bytes();
            let text = std::str::from_utf8(&body)?;
            if suffix == "metrics" {
                assert_eq!(text, kubelet_metrics(&agent).await);
                assert!(text.contains("kubelet_node_name{node=\"n1\"} 1"));
            } else {
                for metric in ["node_cpu_usage_seconds_total", "node_memory_working_set_bytes"] {
                    let mut sample = text.lines().find(|line| line.starts_with(metric)).unwrap().split_whitespace();
                    assert_eq!(sample.next(), Some(metric));
                    assert!(sample.next().unwrap().parse::<f64>()? >= 0.0);
                    assert!(sample.next().unwrap().parse::<i64>()? > 0);
                }
            }
            let post = Req::for_test(Method::POST, "", "", b"");
            assert!(route(&api, &path, &post, None).await.is_err());
        }
    }
    for path in [
        "/api/v1/nodes/n1:10255/proxy/metrics", "/api/v1/nodes/https:n1:10250/proxy/metrics",
        "/api/v1/nodes/n1/proxy/metrics/resource/extra", "/api/v1/nodes/n1/proxy/stats/summary/extra",
    ] {
        assert!(route(&api, path, &get, None).await.is_err(), "{path}");
    }
    assert_eq!(api.hub.stream_count(), 0);
    Ok(())
}

#[tokio::test]
async fn kubelet_metrics_reviews_the_request_method_before_dispatch() -> anyhow::Result<()> {
    use http_body_util::BodyExt;
    use hyper::Method;

    let root = tempfile::tempdir()?;
    let (api, agent) = super::podcert_e2e::connected_agent(root.path()).await;
    let metrics = grant_token(&api, "scraper", "get", "nodes/metrics", "n1")?;
    let all_verbs = grant_token(&api, "all-verbs", "*", "nodes/metrics", "n1")?;
    let other = grant_token(&api, "other", "get", "nodes/metrics", "n2")?;
    let proxy = grant_token(&api, "proxy", "get", "nodes/proxy", "n1")?;
    let request = |path: &str, method: Method, token: &str| {
        let mut req = Request::builder().method(method).uri(path);
        if !token.is_empty() {
            req = req.header(hyper::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        handle(agent.clone(), req.body(()).unwrap())
    };
    for path in ["/metrics", "/metrics/resource", "/metrics/cadvisor", "/metrics/probes"] {
        for method in [Method::HEAD, Method::GET] {
            for token in ["", "invalid"] {
                assert_eq!(request(path, method.clone(), token).await.status(), StatusCode::UNAUTHORIZED);
            }
            for token in [&other, &proxy] {
                assert_eq!(request(path, method.clone(), token).await.status(), StatusCode::FORBIDDEN);
            }
        }
        assert_eq!(request(path, Method::GET, &metrics).await.status(), StatusCode::OK);
        assert_eq!(request(path, Method::HEAD, &metrics).await.status(), StatusCode::FORBIDDEN);
        let head = request(path, Method::HEAD, &all_verbs).await;
        assert_eq!(head.status(), StatusCode::OK);
        assert!(head.into_body().collect().await?.to_bytes().is_empty());
    }
    assert_eq!(request("/pods", Method::GET, &metrics).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(request("/metrics", Method::POST, &all_verbs).await.status(), StatusCode::METHOD_NOT_ALLOWED);
    agent.views.lock().unwrap().insert("active".into(), super::PodView {
        sandbox: Some("runtime-id".into()), ..Default::default()
    });
    agent.views.lock().unwrap().insert("pending".into(), super::PodView::default());
    let response = request("/metrics", Method::GET, &metrics).await;
    let body = response.into_body().collect().await?.to_bytes();
    let text = std::str::from_utf8(&body)?;
    assert!(text.contains("kubelet_node_name{node=\"n1\"} 1\n"), "{text}");
    assert!(text.contains("kubelet_running_pods 1\n"), "{text}");
    Ok(())
}

#[tokio::test]
async fn kubelet_healthz_reviews_bearer_access_for_the_serving_node() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (api, agent) = super::podcert_e2e::connected_agent(root.path()).await;
    let grant = |name: &str, resource: &str, node: &str| grant_token(&api, name, "get", resource, node);
    let get = |path: &str, token: &str| {
        let mut req = Request::builder().uri(path);
        if !token.is_empty() {
            req = req.header(hyper::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        handle(agent.clone(), req.body(()).unwrap())
    };
    let health = grant("health", "nodes/healthz", "n1")?;
    let proxy = grant("proxy", "nodes/proxy", "n1")?;
    let config = grant("config", "nodes/configz", "n1")?;
    let other = grant("other", "nodes/healthz", "n2")?;
    assert_eq!(get("/healthz", &health).await.status(), StatusCode::OK);
    assert_eq!(get("/healthz", &proxy).await.status(), StatusCode::OK);
    assert_eq!(get("/healthz", &config).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(get("/healthz", &other).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(get("/healthz", "").await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(get("/healthz", "invalid").await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(get("/pods", &health).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(get("/pods", &proxy).await.status(), StatusCode::OK);
    assert_eq!(get("/metrics/resource", &proxy).await.status(), StatusCode::FORBIDDEN);
    Ok(())
}

#[cfg(test)]
async fn proxy_volume_metrics(api: &Arc<crate::kube::ApiState>) -> anyhow::Result<String> {
    use crate::kube::server::{Req, route};
    use http_body_util::BodyExt;
    let get = Req::for_test(hyper::Method::GET, "", "", b"");
    let response = route(api, "/api/v1/nodes/n1/proxy/metrics", &get, None).await?;
    Ok(String::from_utf8(response.into_body().collect().await?.to_bytes().to_vec())?)
}

#[tokio::test]
async fn kubelet_volume_filesystem_gauges_are_per_claim() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (api, agent) = super::podcert_e2e::connected_agent(root.path()).await;
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("payload"), vec![7; 8192])?;
    let used = crate::obs::node::dir_size(dir.path(), 10);
    for uid in ["p1", "p2"] {
        agent.track_claim(uid, crate::obs::node::ClaimRef {
            namespace: "a".into(), claim: "shared".into(), path: dir.path().into(), capacity: Some(1048576),
            ..Default::default()
        });
    }
    let text = proxy_volume_metrics(&api).await?;
    let value = |suffix: &str| {
        let key = format!(r#"kubelet_volume_stats_{suffix}{{namespace="a",persistentvolumeclaim="shared"}} "#);
        let mut matches = text.lines().filter_map(|line| line.strip_prefix(&key));
        let first = matches.next().unwrap_or_else(|| panic!("missing {key} in {text}"));
        assert!(matches.next().is_none());
        first.parse::<u64>().unwrap()
    };
    assert_eq!(value("used_bytes"), used);
    assert_eq!(value("capacity_bytes"), 1048576);
    assert_eq!(value("available_bytes"), 1048576 - used);
    assert_eq!(value("inodes"), value("inodes_used") + value("inodes_free"));
    agent.claims.lock().unwrap().clear();
    assert!(!proxy_volume_metrics(&api).await?.contains("kubelet_volume_stats_"));
    Ok(())
}

#[tokio::test]
async fn kubelet_volume_block_reports_only_published_capacity() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (api, agent) = super::podcert_e2e::connected_agent(root.path()).await;
    for (name, capacity) in [("pod-disk", Some(2147483648)), ("unknown", None)] {
        agent.track_claim("pod", crate::obs::node::ClaimRef {
            namespace: "ns".into(), claim: name.into(), path: root.path().join(name), capacity, block: true, usage: None,
        });
    }
    let text = proxy_volume_metrics(&api).await?;
    let samples: Vec<_> = text.lines().filter(|line| line.starts_with("kubelet_volume_stats_")).collect();
    assert_eq!(samples, [r#"kubelet_volume_stats_capacity_bytes{namespace="ns",persistentvolumeclaim="pod-disk"} 2147483648"#]);
    Ok(())
}

#[tokio::test]
async fn kubelet_volume_manager_counts_each_published_csi_target_once() -> anyhow::Result<()> {
    use super::{AgentConfig, podcert_e2e::FakeRuntime};

    let root = tempfile::tempdir()?;
    let agent = Agent::new(FakeRuntime::default(), AgentConfig {
        node_name: "test".into(), root_dir: root.path().to_owned(), node: json!({"metadata":{"name":"test"}}),
        node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: true, enable_dra: false,
        service_dataplane: Default::default(),
    });
    let csi = agent.csi.as_ref().unwrap();
    for (target, driver) in [("p1", "a.csi"), ("p1", "a.csi"), ("p2", "a.csi"), ("p3", "b.csi")] {
        csi.record_publication(&root.path().join(target), driver, None);
    }
    let text = kubelet_metrics(&agent).await;
    let samples: Vec<_> = text.lines().filter(|line| line.starts_with("volume_manager_total_volumes")).collect();
    assert_eq!(samples, [
        r#"volume_manager_total_volumes{plugin_name="kubernetes.io/csi:a.csi",state="actual_state_of_world"} 2"#,
        r#"volume_manager_total_volumes{plugin_name="kubernetes.io/csi:b.csi",state="actual_state_of_world"} 1"#,
    ]);
    Ok(())
}

#[tokio::test]
async fn kubelet_extended_reads_are_scoped_and_use_runtime_data() -> anyhow::Result<()> {
    use crate::kube::server::{Req, route};
    use http_body_util::BodyExt;
    let root = tempfile::tempdir()?;
    let (api, agent) = super::podcert_e2e::connected_agent(root.path()).await;
    let stats = grant_token(&api, "stats", "get", "nodes/stats", "n1")?;
    let pods = grant_token(&api, "pods", "get", "nodes/pods", "n1")?;
    let log = grant_token(&api, "log", "get", "nodes/log", "n1")?;
    let get = |path: &str, token: &str| {
        handle(agent.clone(), Request::builder().uri(path).header("authorization", format!("Bearer {token}")).body(()).unwrap())
    };
    assert_eq!(get("/stats/summary", &pods).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(get("/runningpods/", &stats).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(get("/stats/summary", &stats).await.status(), StatusCode::OK);
    assert_eq!(get("/runningpods/", &pods).await.status(), StatusCode::OK);
    assert_eq!(get("/logs/?query=x", &pods).await.status(), StatusCode::FORBIDDEN);
    for query in ["", "query=%2Fetc%2Fpasswd", "query=a&query=b", "query=agent&tailLines=0", "query=agent&tailLines=1001", "query=agent&pattern=.*"] {
        assert_eq!(get(&format!("/logs/?{query}"), &log).await.status(), StatusCode::BAD_REQUEST);
        let req = Req::for_test(hyper::Method::GET, query, "", b"");
        assert_eq!(route(&api, "/api/v1/nodes/n1/proxy/logs/", &req, None).await.unwrap_err().code, StatusCode::BAD_REQUEST);
    }
    assert_eq!(protocol::log_query("query=worker&tailLines=9"), Some(("worker".into(),9)));
    agent.views.lock().unwrap().insert("missing".into(), super::PodView {
        namespace: "ns".into(), name: "pod".into(), sandbox: Some("gone".into()), ..Default::default()
    });
    agent.probe_counts.lock().unwrap().entry("missing".into()).or_default().insert(("app".into(), "Liveness", "failed"), 3);
    for suffix in ["runningpods/", "stats/summary", "metrics/probes", "metrics/cadvisor"] {
        let req = Req::for_test(hyper::Method::GET, "", "", b"");
        let resp = route(&api, &format!("/api/v1/nodes/n1/proxy/{suffix}"), &req, None).await?;
        let bytes = resp.into_body().collect().await?.to_bytes();
        let text = std::str::from_utf8(&bytes)?;
        match suffix {
            "runningpods/" => assert_eq!(serde_json::from_str::<serde_json::Value>(text)?["items"], json!([])),
            "stats/summary" => {
                let data = serde_json::from_str::<serde_json::Value>(text)?;
                assert_eq!(data["node"]["nodeName"], "n1");
                assert!(data["node"]["fs"]["capacityBytes"].as_u64().unwrap() > 0);
            }
            "metrics/probes" => assert!(text.contains("result=\"failed\"") && text.ends_with(" 3\n"), "{text}"),
            _ => assert!(text.contains("machine_cpu_cores"), "{text}"),
        }
    }
    assert_eq!(api.hub.stream_count(), 0);
    Ok(())
}
