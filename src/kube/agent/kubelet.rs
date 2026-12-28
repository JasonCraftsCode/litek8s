//! The slice of the kubelet's own HTTPS API that cluster add-ons scrape:
//! `/metrics`, `/metrics/resource` (what metrics-server reads), `/healthz` and `/pods`.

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
    let content_type = match path {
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
    if head {
        return text(StatusCode::OK, content_type, String::new());
    }
    let body = match path {
        "/healthz" => "ok".into(),
        "/metrics" => kubelet_metrics(&agent),
        "/metrics/resource" => resource_metrics(&agent).await,
        "/pods" => {
            let views = agent.views.lock().unwrap().clone();
            let items: Vec<_> = views
                .iter()
                .map(|(uid, v)| json!({"metadata": {"name": v.name, "namespace": v.namespace, "uid": uid}, "status": {"podIP": v.ip}}))
                .collect();
            json!({"kind": "PodList", "apiVersion": "v1", "items": items}).to_string()
        }
        _ => unreachable!("checked kubelet path"),
    };
    text(StatusCode::OK, content_type, body)
}

/// Node identity and the number of Pods with a live sandbox on this agent.
fn kubelet_metrics<R: PodRuntime>(agent: &Agent<R>) -> String {
    let node = agent.config().node_name.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let running = agent.views.lock().unwrap().values().filter(|v| v.sandbox.is_some() && !v.terminal).count();
    format!(
        "# HELP kubelet_node_name Name of this node.\n\
         # TYPE kubelet_node_name gauge\n\
         kubelet_node_name{{node=\"{node}\"}} 1\n\
         # HELP kubelet_running_pods Pods with a running sandbox.\n\
         # TYPE kubelet_running_pods gauge\n\
         kubelet_running_pods {running}\n"
    )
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
fn grant_token(api: &crate::kube::server::ApiState, name: &str, verb: &str, resource: &str, node: &str) -> anyhow::Result<String> {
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
    for path in ["/metrics", "/metrics/resource"] {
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
