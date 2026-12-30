//! End-to-end tests of the Kubernetes-compatible API server over real HTTP.
//! Hermetic: an in-memory server on an ephemeral port, plain HTTP/1.1 from a
//! TcpStream. The kubectl/Helm level checks live in compat/.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use litek8s::kube::store::{ObjectKey, resource_version};
use litek8s::kube::{ApiState, serve_listener};
use litek8s::kube::token_auth::TokenAuthConfig;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

async fn start() -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    tokio::spawn(serve_listener(state, listener));
    Ok(addr)
}

async fn wait_cli_server(kubeconfig: &std::path::Path) -> Result<String> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(content) = std::fs::read(kubeconfig)
                && let Ok(config) = serde_yaml::from_slice::<Value>(&content)
                && let Some(addr) = config.pointer("/clusters/0/cluster/server").and_then(Value::as_str)
                && let Some(addr) = addr.strip_prefix("https://")
                && matches!(get(addr, "/readyz").await, Ok((200, _)))
            {
                return addr.to_string();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("API server did not become ready")
}

/// One request on a fresh connection; returns (status, parsed JSON body).
async fn call(addr: &str, method: &str, path: &str, content_type: &str, body: &str) -> Result<(u16, Value)> {
    call_accept(addr, method, path, "application/json", content_type, body).await
}

async fn call_accept(addr: &str, method: &str, path: &str, accept: &str, content_type: &str, body: impl AsRef<[u8]>) -> Result<(u16, Value)> {
    let mut stream = TcpStream::connect(addr).await?;
    let body = body.as_ref();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAccept: {accept}\r\n\
         Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    stream.write_all(body).await?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").context("malformed response")?;
    let status: u16 = head.split(' ').nth(1).context("no status")?.parse()?;
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_string()
    };
    let value = serde_json::from_str(&body).unwrap_or(Value::String(body));
    Ok((status, value))
}

fn dechunk(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.push_str(&tail[..n]);
        rest = &tail[n + 2..];
    }
    out
}

async fn post(addr: &str, path: &str, body: Value) -> Result<(u16, Value)> {
    call(addr, "POST", path, "application/json", &body.to_string()).await
}

async fn get(addr: &str, path: &str) -> Result<(u16, Value)> {
    call(addr, "GET", path, "application/json", "").await
}

fn cm(name: &str, data: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": name, "labels": {"app": "x"}}, "data": data})
}

#[tokio::test]
async fn runtime_class_overhead_admission_validates_fixed_quantities() -> Result<()> {
    let addr = start().await?;
    const CLASSES: &str = "/apis/node.k8s.io/v1/runtimeclasses";
    const PODS: &str = "/api/v1/namespaces/default/pods";
    let fixed = json!({"cpu": "100m", "memory": "20Mi"});
    let (code, class) = post(&addr, CLASSES, json!({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass", "metadata": {"name": "fixed"},
        "handler": "test-runtime", "overhead": {"podFixed": fixed}
    })).await?;
    assert_eq!(code, 201, "{class}");
    let (code, class) = post(&addr, CLASSES, json!({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass", "metadata": {"name": "no-overhead"},
        "handler": "test-runtime"
    })).await?;
    assert_eq!(code, 201, "{class}");
    let (code, invalid) = post(&addr, CLASSES, json!({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass", "metadata": {"name": "invalid"},
        "handler": "test-runtime", "overhead": {"podFixed": {"cpu": "-100m"}}
    })).await?;
    assert_eq!(code, 422, "{invalid}");
    assert!(invalid["message"].as_str().unwrap().contains("overhead.podFixed[cpu]"), "{invalid}");
    let pod = |name: &str, class: &str, overhead: Value| json!({
        "apiVersion": "v1", "kind": "Pod", "metadata": {"name": name},
        "spec": {"runtimeClassName": class, "overhead": overhead, "containers": [{"name": "app", "image": "busybox"}]}
    });
    for (name, overhead) in [("empty", json!({})), ("equivalent", json!({"cpu": "0.1", "memory": "20480Ki"}))] {
        let (code, response) = post(&addr, PODS, pod(name, "fixed", overhead)).await?;
        assert_eq!(code, 201, "{response}");
        assert_eq!(response["spec"]["overhead"], fixed);
    }
    for (name, bound) in [("waiting", false), ("assigned", true)] {
        let mut candidate = pod(name, "fixed", fixed.clone());
        if bound {
            candidate["spec"]["nodeName"] = json!("worker");
        }
        let (code, response) = post(&addr, PODS, candidate).await?;
        assert_eq!(code, 201, "{response}");
        let path = format!("{PODS}/{name}");
        let (code, response) = call(&addr, "PATCH", &path, "application/merge-patch+json",
            &json!({"spec":{"overhead":{"cpu":"0.1","memory":"20480Ki"}}}).to_string()).await?;
        assert_eq!(code, 200, "{response}");
        for overhead in [Value::Null, json!({"memory":"1Mi"}), json!({"example.com/device":"1"})] {
            let (code, response) = call(&addr, "PATCH", &path, "application/merge-patch+json",
                &json!({"spec":{"overhead":overhead}}).to_string()).await?;
            assert_eq!(code, 422, "{response}");
            assert!(response["message"].as_str().unwrap().contains("spec.overhead"), "{response}");
        }
        if bound {
            let (code, response) = call(&addr, "PATCH", &path, "application/merge-patch+json",
                &json!({"spec":{"resources":{"requests":{"cpu":"2"}}}}).to_string()).await?;
            assert_eq!(code, 422, "{response}");
        }
    }
    let mut without_class = pod("without-class", "", fixed.clone());
    without_class["spec"].as_object_mut().unwrap().remove("runtimeClassName");
    for (candidate, message) in [
        (pod("mismatched", "fixed", json!({"cpu": "99m", "memory": "20Mi"})), "doesn't match RuntimeClass"),
        (pod("without-fixed", "no-overhead", fixed.clone()), "without corresponding RuntimeClass"),
        (without_class, "without corresponding RuntimeClass"),
    ] {
        let (code, response) = post(&addr, PODS, candidate).await?;
        assert_eq!(code, 403, "{response}");
        assert!(response["message"].as_str().unwrap().contains(message), "{response}");
    }
    Ok(())
}

#[tokio::test]
async fn runtime_class_admission_merges_selectors_and_toleration_supersets() -> Result<()> {
    let addr = start().await?;
    let class_toleration = json!({"key": "dedicated", "operator": "Exists", "effect": "NoExecute"});
    let (code, response) = post(&addr, "/apis/node.k8s.io/v1/runtimeclasses", json!({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass", "metadata": {"name": "placed"}, "handler": "test-runtime",
        "scheduling": {"nodeSelector": {"eligible": "true"}, "tolerations": [class_toleration]}
    })).await?;
    assert_eq!(code, 201, "{response}");

    let unrelated = json!({"key": "spot", "operator": "Exists", "effect": "NoSchedule"});
    let mut pod = json!({
        "apiVersion": "v1", "kind": "Pod", "metadata": {"name": "placed"},
        "spec": {"runtimeClassName": "placed", "containers": [{"name": "app", "image": "busybox"}],
            "nodeSelector": {"zone": "east"}, "tolerations": [
                {"key": "dedicated", "operator": "Equal", "value": "isolated", "effect": "NoExecute", "tolerationSeconds": 5},
                unrelated
            ]}
    });
    let pods = "/api/v1/namespaces/default/pods";
    let (code, response) = post(&addr, pods, pod.clone()).await?;
    assert_eq!(code, 201, "{response}");
    assert_eq!(response["spec"]["nodeSelector"], json!({"zone": "east", "eligible": "true"}));
    let tolerations = response["spec"]["tolerations"].as_array().unwrap();
    assert!(tolerations.contains(&unrelated), "{response}");
    assert_eq!(tolerations.iter().filter(|t| t["key"] == "dedicated").collect::<Vec<_>>(), [&class_toleration]);

    pod["metadata"]["name"] = json!("conflicting");
    pod["spec"]["nodeSelector"]["eligible"] = json!("false");
    let (code, response) = post(&addr, pods, pod).await?;
    assert_eq!(code, 403, "{response}");
    assert!(response["message"].as_str().unwrap().contains("runtimeClass.scheduling.nodeSelector[eligible]"), "{response}");
    Ok(())
}

#[tokio::test]
async fn runtime_class_shared_grant_requires_the_live_trusted_namespace_uid() -> Result<()> {
    let addr = start().await?;
    const NAMESPACES: &str = "/api/v1/namespaces";
    const CLASSES: &str = "/apis/node.k8s.io/v1/runtimeclasses";
    const STAMP: &str = "litek8s.dev/microvm-shared-class-uid";
    const BUDGET: &str = "litek8s.dev/microvm-shared-host-budget";
    const GRANT: &str = "litek8s.dev/microvm-shared-namespace-uid";
    let namespace = |name| json!({"metadata": {"name": name}});
    let (code, trusted) = post(&addr, NAMESPACES, namespace("trusted")).await?;
    assert_eq!(code, 201, "{trusted}");
    let (code, untrusted) = post(&addr, NAMESPACES, json!({
        "metadata": {"name": "untrusted", "labels": {"litek8s.dev/isolation": "untrusted"}},
    })).await?;
    assert_eq!(code, 201, "{untrusted}");

    let shared = |name, ns: &Value| json!({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass", "handler": "microvm-shared",
        "metadata": {"name": name, "annotations": {
            (GRANT): ns["metadata"]["uid"], "litek8s.dev/microvm-shared-cpu": "1.5",
            "litek8s.dev/microvm-shared-memory": "512Mi", "litek8s.dev/microvm-shared-idle-seconds": "60",
        }},
    });
    for (annotation, value) in [
        (GRANT, Value::Null),
        ("litek8s.dev/microvm-shared-cpu", json!("100u")),
        ("litek8s.dev/microvm-shared-memory", json!("0")),
        ("litek8s.dev/microvm-shared-idle-seconds", json!("-1")),
    ] {
        let mut invalid = shared("invalid", &trusted);
        invalid["metadata"]["annotations"][annotation] = value;
        let (code, body) = post(&addr, CLASSES, invalid).await?;
        assert_eq!(code, 422, "{body}");
        assert!(body["message"].as_str().unwrap().contains(annotation), "{body}");
    }
    let definition = shared("warm", &trusted);
    let (code, class) = post(&addr, CLASSES, definition.clone()).await?;
    assert_eq!(code, 201, "{class}");
    let (code, body) = post(&addr, CLASSES, shared("bad-grant", &untrusted)).await?;
    assert_eq!(code, 201, "{body}");

    let pods = |ns| format!("{NAMESPACES}/{ns}/pods");
    let pod = |name, class| json!({
        "apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "annotations": {(STAMP): "forged", (BUDGET): "forged"}},
        "spec": {"runtimeClassName": class, "containers": [{"name": "app", "image": "busybox"}]},
    });
    let (code, accepted) = post(&addr, &pods("trusted"), pod("accepted", "warm")).await?;
    assert_eq!(code, 201, "{accepted}");
    assert_eq!(accepted["metadata"]["annotations"][STAMP], class["metadata"]["uid"]);
    assert_eq!(serde_json::from_str::<Value>(accepted["metadata"]["annotations"][BUDGET].as_str().unwrap())?,
        json!({"cpu_milli": 1500, "memory_bytes": 640 * 1024 * 1024}));
    let mut direct = pod("direct", "warm");
    direct["spec"]["nodeName"] = json!("worker");
    let (code, denied) = post(&addr, &pods("default"), direct).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("Namespace UID"), "{denied}");
    let (code, denied) = post(&addr, &pods("untrusted"), pod("denied", "bad-grant")).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("untrusted namespaces"), "{denied}");

    let mut ordinary = pod("ordinary", "warm");
    ordinary["spec"].as_object_mut().unwrap().remove("runtimeClassName");
    let (code, stored) = post(&addr, &pods("default"), ordinary).await?;
    assert_eq!(code, 201, "{stored}");
    assert!(stored["metadata"]["annotations"][STAMP].is_null(), "{stored}");
    assert!(stored["metadata"]["annotations"][BUDGET].is_null(), "{stored}");

    let class_path = format!("{CLASSES}/warm");
    let accepted_path = format!("{}/accepted", pods("trusted"));
    let binding = json!({"apiVersion": "v1", "kind": "Binding", "metadata": {
        "name": "accepted", "annotations": {(STAMP): "forged"}}, "target": {"kind": "Node", "name": "worker"}});
    let (code, body) = post(&addr, &format!("{accepted_path}/binding"), binding).await?;
    assert_eq!(code, 422, "{body}");
    assert!(body["message"].as_str().unwrap().contains(STAMP), "{body}");
    for (path, patch, field) in [
        (&class_path, json!({"metadata": {"annotations": {(GRANT): "new-namespace"}}}), GRANT),
        (&accepted_path, json!({"metadata": {"annotations": {(STAMP): "new-runtime-class"}}}), STAMP),
        (&accepted_path, json!({"metadata": {"annotations": {(BUDGET): "forged"}}}), BUDGET),
        (&accepted_path, json!({"spec": {"runtimeClassName": null}}), "spec.runtimeClassName"),
    ] {
        let (code, denied) = call(&addr, "PATCH", path, "application/merge-patch+json", &patch.to_string()).await?;
        assert_eq!(code, 422, "{denied}");
        assert!(denied["message"].as_str().unwrap().contains(field), "{denied}");
    }

    let (code, body) = call(&addr, "DELETE", &format!("{NAMESPACES}/trusted"), "application/json", "").await?;
    assert_eq!(code, 200, "{body}");
    let (code, recreated) = post(&addr, NAMESPACES, namespace("trusted")).await?;
    assert_eq!(code, 201, "{recreated}");
    assert_ne!(trusted["metadata"]["uid"], recreated["metadata"]["uid"]);
    let (code, denied) = post(&addr, &pods("trusted"), pod("recreated", "warm")).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("Namespace UID"), "{denied}");
    Ok(())
}

#[tokio::test]
async fn runtime_class_shared_reservations_are_agent_owned() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    tokio::spawn(serve_listener(state.clone(), listener));
    const KEY: &str = "litek8s.dev/microvm-shared-reservations";
    const PATH: &str = "/api/v1/nodes/worker";
    let report = json!({"warm": {"cpu_milli": 350, "memory_bytes": 234881024}}).to_string();
    let node = json!({"metadata": {"name": "worker", "annotations": {(KEY): report}}});
    let (code, denied) = post(&addr, "/api/v1/nodes", node.clone()).await?;
    assert_eq!(code, 403, "{denied}");
    state.store().create(ObjectKey::new("", "nodes", "", "worker"), node).unwrap();
    let (code, mut stored) = get(&addr, PATH).await?;
    assert_eq!(code, 200, "{stored}");
    stored["metadata"]["annotations"] = json!({});
    let (code, denied) = call(&addr, "PUT", PATH, "application/json", &stored.to_string()).await?;
    assert_eq!(code, 403, "{denied}");
    for value in [Value::Null, json!("{}"), json!("malformed")] {
        let patch = json!({"metadata": {"annotations": {(KEY): value}}});
        let (code, denied) = call(&addr, "PATCH", PATH, "application/merge-patch+json", &patch.to_string()).await?;
        assert_eq!(code, 403, "{denied}");
    }
    let (code, updated) = call(&addr, "PATCH", PATH, "application/merge-patch+json",
        r#"{"metadata":{"labels":{"rack":"one"}}}"#).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["metadata"]["annotations"][KEY], report);
    Ok(())
}

#[tokio::test]
async fn bound_pod_preserves_container_membership_and_init_overlap() -> Result<()> {
    let addr = start().await?;
    let path = "/api/v1/namespaces/default/pods";
    let spec = json!({
        "nodeName":"worker",
        "initContainers":[{"name":"sidecar","image":"busybox","restartPolicy":"Always"}],
        "containers":[{"name":"app","image":"busybox"},{"name":"peer","image":"busybox"}]
    });
    let (code, result) = post(&addr, path, json!({"metadata":{"name":"resident"},"spec":spec})).await?;
    assert_eq!(code, 201, "{result}");
    let path = format!("{path}/resident");
    for patch in [
        json!({"containers":[{"name":"app","image":"busybox"}]}),
        json!({"containers":[{"name":"app","image":"busybox"},{"name":"renamed","image":"busybox"}]}),
        json!({"initContainers":[{"name":"sidecar","image":"busybox"}]}),
        json!({"initContainers":null}),
    ] {
        let (code, result) = call(&addr, "PATCH", &path, "application/merge-patch+json",
            &json!({"spec":patch}).to_string()).await?;
        assert_eq!(code, 422, "{result}");
    }
    let (code, result) = call(&addr, "PATCH", &path, "application/json-patch+json",
        &json!([{"op":"replace","path":"/spec/containers/0/image","value":"busybox:1.36"}]).to_string()).await?;
    assert_eq!(code, 200, "{result}");
    Ok(())
}

#[tokio::test]
async fn dedicated_microvm_binding_protects_admitted_host_reservation() -> Result<()> {
    let addr = start().await?;
    const PODS: &str = "/api/v1/namespaces/default/pods";
    const STAMP: &str = "litek8s.dev/microvm-dedicated";
    let (code, class) = post(&addr, "/apis/node.k8s.io/v1/runtimeclasses",
        json!({"metadata": {"name": "isolated"}, "handler": "microvm"})).await?;
    assert_eq!(code, 201, "{class}");
    let (code, node) = post(&addr, "/api/v1/nodes", json!({"metadata":{"name":"worker"}})).await?;
    assert_eq!(code, 201, "{node}");
    let (code, body) = call(&addr, "PATCH", "/api/v1/nodes/worker/status", "application/merge-patch+json",
        &json!({"status": {"nodeInfo":{"containerRuntimeVersion":"crun://1"}, "allocatable":{"cpu":"1","memory":"430Mi"}}}).to_string()).await?;
    assert_eq!(code, 200, "{body}");
    let pod = |name| json!({"metadata":{"name":name,"annotations":{(STAMP):"false"}}, "spec":{
        "runtimeClassName":"isolated","containers":[{"name":"app","image":"busybox","resources":{"requests":{"memory":"12Mi"}}}],
    }});
    let mut early = pod("early");
    early["spec"]["nodeName"] = json!("absent");
    let (code, denied) = post(&addr, PODS, early).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("has not registered"), "{denied}");
    let mut first = pod("first");
    first["spec"]["nodeName"] = json!("worker");
    let (code, stored) = post(&addr, PODS, first).await?;
    assert_eq!(code, 201, "{stored}");
    assert_eq!(stored["metadata"]["annotations"][STAMP], "true");
    let (code, body) = call(&addr, "PATCH", &format!("{PODS}/first"), "application/merge-patch+json",
        &json!({"metadata":{"annotations":{(STAMP):null}}}).to_string()).await?;
    assert_eq!(code, 422, "{body}");

    let (code, body) = call(&addr, "PATCH", &format!("{PODS}/first/resize"), "application/merge-patch+json",
        &json!({"spec":{"containers":[{"name":"app","resources":{"requests":{"memory":"8Mi"}}}]}}).to_string()).await?;
    assert_eq!(code, 422, "{body}");
    assert!(body["message"].as_str().unwrap().contains("fixed host budget"), "{body}");

    let (code, body) = call(&addr, "PATCH", &format!("{PODS}/first"), "application/merge-patch+json",
        &json!({"spec":{"resources":{"limits":{"memory":"200Mi"}}}}).to_string()).await?;
    assert_eq!(code, 422, "{body}");
    assert!(body["message"].as_str().unwrap().contains("reservation cannot be changed"), "{body}");

    let mut direct = pod("direct");
    direct["spec"]["nodeName"] = json!("worker");
    let (code, denied) = post(&addr, PODS, direct).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("Insufficient memory"), "{denied}");

    let (code, pending) = post(&addr, PODS, pod("pending")).await?;
    assert_eq!(code, 201, "{pending}");
    let binding = json!({"metadata":{"name":"pending"}, "target":{"kind":"Node","name":"worker"}});
    let (code, denied) = post(&addr, &format!("{PODS}/pending/binding"), binding).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("Insufficient memory"), "{denied}");

    let mut plain = pod("plain");
    plain["spec"].as_object_mut().unwrap().remove("runtimeClassName");
    plain["metadata"]["annotations"][STAMP] = json!("true");
    let (code, stored) = post(&addr, PODS, plain).await?;
    assert_eq!(code, 201, "{stored}");
    assert!(stored["metadata"]["annotations"][STAMP].is_null(), "{stored}");
    Ok(())
}

#[tokio::test]
async fn runtime_class_shared_bindings_recheck_eligibility_and_group_capacity() -> Result<()> {
    let addr = start().await?;
    const PODS: &str = "/api/v1/namespaces/default/pods";
    let (code, namespace) = get(&addr, "/api/v1/namespaces/default").await?;
    assert_eq!(code, 200, "{namespace}");
    let (code, class) = post(&addr, "/apis/node.k8s.io/v1/runtimeclasses", json!({
        "metadata": {"name": "shared", "annotations": {
            "litek8s.dev/microvm-shared-namespace-uid": namespace["metadata"]["uid"],
            "litek8s.dev/microvm-shared-cpu": "25m", "litek8s.dev/microvm-shared-memory": "32Mi",
            "litek8s.dev/microvm-shared-idle-seconds": "0",
        }}, "handler": "microvm-shared",
    })).await?;
    assert_eq!(code, 201, "{class}");
    for node in [
        json!({"metadata": {"name": "plain"}}),
        json!({"metadata": {"name": "worker", "labels": {"litek8s.dev.node-restriction.kubernetes.io/microvm": "true"}}}),
    ] {
        let (code, stored) = post(&addr, "/api/v1/nodes", node).await?;
        assert_eq!(code, 201, "{stored}");
    }
    let (code, body) = call(&addr, "PATCH", "/api/v1/nodes/worker/status", "application/merge-patch+json",
        &json!({"status": {"allocatable": {"cpu": "250m", "memory": "320Mi"}}}).to_string()).await?;
    assert_eq!(code, 200, "{body}");
    let pod = |name| json!({"metadata": {"name": name}, "spec": {
        "runtimeClassName": "shared", "containers": [{"name": "app", "image": "busybox"}],
    }});
    for (node, reason) in [("absent", "has not registered"), ("plain", "eligibility label")] {
        let mut direct = pod("direct");
        direct["spec"]["nodeName"] = json!(node);
        let (code, denied) = post(&addr, PODS, direct).await?;
        assert_eq!(code, 403, "{denied}");
        assert!(denied["message"].as_str().unwrap().contains(reason), "{denied}");
    }

    for (name, expected) in [("first", 201), ("second", 403)] {
        let (code, pending) = post(&addr, PODS, pod(name)).await?;
        assert_eq!(code, 201, "{pending}");
        let binding = json!({"metadata": {"name": name}, "target": {"kind": "Node", "name": "worker"}});
        let (code, status) = post(&addr, &format!("{PODS}/{name}/binding"), binding).await?;
        assert_eq!(code, expected, "{status}");
        let (_, stored) = get(&addr, &format!("{PODS}/{name}")).await?;
        if expected == 201 {
            assert_eq!(stored["spec"]["nodeName"], "worker");
        } else {
            assert!(status["message"].as_str().unwrap().contains("group has insufficient CPU"), "{status}");
            assert!(stored["spec"]["nodeName"].is_null(), "{stored}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn runtime_class_overhead_and_sidecars_count_in_resource_quota() -> Result<()> {
    let addr = start().await?;
    let (code, response) = post(&addr, "/apis/node.k8s.io/v1/runtimeclasses", json!({
        "apiVersion": "node.k8s.io/v1", "kind": "RuntimeClass", "metadata": {"name": "fixed"},
        "handler": "test-runtime", "overhead": {"podFixed": {"cpu": "100m", "memory": "20Mi"}}
    })).await?;
    assert_eq!(code, 201, "{response}");
    let (code, response) = post(&addr, "/api/v1/namespaces/default/resourcequotas", json!({
        "apiVersion": "v1", "kind": "ResourceQuota", "metadata": {"name": "compute"},
        "spec": {"hard": {"requests.cpu": "1300m", "requests.memory": "160Mi"}}
    })).await?;
    assert_eq!(code, 201, "{response}");

    let container = |name: &str, cpu: &str, memory: &str| json!({
        "name": name, "image": "busybox", "resources": {"requests": {"cpu": cpu, "memory": memory}}
    });
    let mut sidecar = container("sidecar", "200m", "10Mi");
    sidecar["restartPolicy"] = json!("Always");
    let pod = |name: &str| json!({
        "apiVersion": "v1", "kind": "Pod", "metadata": {"name": name},
        "spec": {"runtimeClassName": "fixed", "containers": [container("app", "300m", "55Mi")],
            "initContainers": [sidecar, container("setup", "400m", "50Mi")]}
    });
    let pods = "/api/v1/namespaces/default/pods";
    let (code, response) = post(&addr, pods, pod("resident")).await?;
    assert_eq!(code, 201, "{response}");
    let (code, response) = post(&addr, pods, pod("incoming")).await?;
    assert_eq!(code, 403, "{response}");
    let resources = "requests.cpu=700m,requests.memory=85Mi";
    let message = response["message"].as_str().unwrap();
    assert!(message.contains(&format!("requested: {resources}, used: {resources}")), "{message}");
    Ok(())
}

#[tokio::test]
async fn discovery_and_default_objects() -> Result<()> {
    let addr = start().await?;
    let (code, version) = get(&addr, "/version").await?;
    assert_eq!(code, 200);
    assert_eq!(version["major"], "1");
    let (_, groups) = get(&addr, "/apis").await?;
    let names: Vec<_> = groups["groups"].as_array().unwrap().iter().map(|g| g["name"].clone()).collect();
    assert!(names.contains(&json!("apps")));
    let (_, ns) = get(&addr, "/api/v1/namespaces/default").await?;
    assert_eq!(ns["status"]["phase"], "Active");
    let (code, _) = get(&addr, "/api/v1/namespaces/default/serviceaccounts/default").await?;
    assert_eq!(code, 200);
    let (_, svc) = get(&addr, "/api/v1/namespaces/default/services/kubernetes").await?;
    assert_eq!(svc["spec"]["clusterIP"], "10.43.0.1");
    Ok(())
}

#[tokio::test]
async fn refreshed_schemas_accept_legacy_protobuf_and_wal_objects() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};

    let dir = tempfile::tempdir()?;
    // Exact Namespace and Deployment WAL records from the pre-refresh L1
    // ssa_builtin_lists case on revision 5e3332f.
    std::fs::write(dir.path().join("objects.wal"), include_bytes!("fixtures/schema_refresh_legacy.wal"))?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(Some(dir.path()), addr.clone(), false)?);
    let server = tokio::spawn(serve_listener(state, listener));
    let path = "/apis/apps/v1/namespaces/compat-ssa-builtin-lists/deployments/web";
    let (code, legacy) = get(&addr, path).await?;
    assert_eq!(code, 200, "{legacy}");
    assert_eq!(legacy["metadata"]["resourceVersion"], "209");

    let (_, root) = get(&addr, "/openapi/v3").await?;
    let doc = root["paths"]["apis/apps/v1"]["serverRelativeURL"].as_str().unwrap();
    let (code, openapi) = get(&addr, doc).await?;
    assert_eq!(code, 200, "{openapi}");
    assert_eq!(openapi["components"]["schemas"]["io.k8s.api.core.v1.PodSpec"]["properties"]["hostnameOverride"]["type"], "string");

    let path = format!("{path}?fieldManager=bob&fieldValidation=Strict");
    let media = "application/apply-patch+yaml";
    let apply = |spec: Value| json!({
        "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web"},
        "spec": {"template": {"spec": spec}},
    }).to_string();
    let (code, invalid) = call(&addr, "PATCH", &path, media, &apply(json!({"hostnameOveride": "web"}))).await?;
    assert_eq!(code, 400, "{invalid}");
    assert!(invalid["message"].as_str().unwrap().contains("spec.template.spec.hostnameOveride"));
    let (code, applied) = call(&addr, "PATCH", &path, media, &apply(json!({"hostnameOverride": "web"}))).await?;
    assert_eq!(code, 200, "{applied}");
    assert_eq!(applied["metadata"]["uid"], legacy["metadata"]["uid"]);
    assert_eq!(applied["spec"]["replicas"], 0);
    assert_eq!(applied["spec"]["template"]["spec"]["hostnameOverride"], "web");
    assert_eq!(applied["spec"]["template"]["spec"]["containers"], legacy["spec"]["template"]["spec"]["containers"]);
    let (code, conflict) = call(&addr, "PATCH", &path, media, &apply(json!({"containers": [{"name": "app", "image": "nginx:1.28"}]}))).await?;
    assert_eq!(code, 409, "{conflict}");
    assert!(conflict["message"].as_str().unwrap().contains("alice"));

    // Encoded by the upstream v1.33.13 protobuf serializer. An explicit
    // empty storageClassName opts out of default StorageClass assignment.
    let wire = STANDARD.decode(concat!(
        "azhzAAobCgJ2MRIVUGVyc2lzdGVudFZvbHVtZUNsYWltElEKIgoLbGVnYWN5LXdpcmUSABoH",
        "ZGVmYXVsdCIAKgAyADgAQgASJwoNUmVhZFdyaXRlT25jZRISEhAKB3N0b3JhZ2USBQoDMUdpGgAqABoCCgAaACIA",
    ))?;
    let claims = "/api/v1/namespaces/default/persistentvolumeclaims";
    let (code, claim) = call_accept(&addr, "POST", claims, "application/json", "application/vnd.kubernetes.protobuf", &wire).await?;
    assert_eq!(code, 201, "{claim}");
    assert_eq!(claim["spec"]["storageClassName"], "");
    assert_eq!(claim["spec"]["resources"]["requests"]["storage"], "1Gi");
    assert_eq!(get(&addr, &format!("{claims}/legacy-wire")).await?.1, claim);
    server.abort();
    Ok(())
}

#[tokio::test]
async fn standalone_wal_encrypts_api_secret_writes_and_replays_after_restart() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::process::Stdio;
    use tokio::process::Command;

    let root = tempfile::tempdir()?;
    let data = root.path().join("state");
    let policy = root.path().join("encryption.yaml");
    let kubeconfig = root.path().join("kubeconfig");
    std::fs::write(
        &policy,
        format!(
            "apiVersion: apiserver.config.k8s.io/v1\nkind: EncryptionConfiguration\n\
             resources:\n- resources: [secrets]\n  providers:\n  - aesgcm:\n      keys:\n      - name: api-test\n        secret: {}\n",
            STANDARD.encode([42; 32]),
        ),
    )?;
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_litek8s"));
        cmd.kill_on_drop(true)
            .env("LITEK8S_HOME", root.path().join("home"))
            .args([
                "apiserver",
                "--listen",
                "127.0.0.1:0",
                "--no-node",
                "--no-cluster-dns",
                "--no-observability",
                "--in-cluster-port",
                "0",
                "--allow-http",
                "--authorization-mode",
                "AlwaysAllow",
            ])
            .arg("--data-dir")
            .arg(&data)
            .arg("--kubeconfig")
            .arg(&kubeconfig)
            .stdout(Stdio::null());
        cmd
    };
    let mut first = command()
        .arg("--encryption-provider-config")
        .arg(&policy)
        .spawn()?;
    let addr = wait_cli_server(&kubeconfig).await?;
    let secret = json!({
        "apiVersion": "v1", "kind": "Secret", "metadata": {"name": "wal-secret"},
        "data": {"password": "YXBpLXRlc3Qtc2VjcmV0"}
    });
    let resource = "/api/v1/namespaces/default/secrets";
    let (status, created) = post(&addr, resource, secret).await?;
    assert_eq!(status, 201, "{created}");
    first.kill().await?;

    let wal = data.join("objects.wal");
    let bytes = std::fs::read(&wal)?;
    let inspection = String::from_utf8_lossy(&bytes);
    assert!(inspection.contains("litek8s:wal:aesgcm:v1:"));
    assert!(!inspection.contains("YXBpLXRlc3Qtc2VjcmV0"));
    assert!(inspection.contains("\"kind\":\"Namespace\""));
    std::fs::remove_file(&kubeconfig)?;

    let missing = tokio::time::timeout(Duration::from_secs(5), command().output()).await??;
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr)
            .contains("encrypted WAL requires --encryption-provider-config")
    );
    assert_eq!(std::fs::read(&wal)?, bytes);

    let mut restarted = command()
        .arg("--encryption-provider-config")
        .arg(&policy)
        .spawn()?;
    let addr = wait_cli_server(&kubeconfig).await?;
    let (status, read) = get(&addr, &format!("{resource}/wal-secret")).await?;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["data"], created["data"]);
    assert_eq!(
        read["metadata"]["resourceVersion"],
        created["metadata"]["resourceVersion"]
    );
    restarted.kill().await?;
    Ok(())
}

#[tokio::test]
async fn reports_where_its_nodes_memory_goes() -> Result<()> {
    let addr = start().await?;
    let (code, mem) = get(&addr, "/litek8s/v1/memory").await?;
    assert_eq!(code, 200);
    assert!(mem["node"].as_str().is_some_and(|n| !n.is_empty()), "{mem}");
    for key in ["litek8s", "containers", "cache"] {
        assert!(mem[key].is_u64(), "{key}: {mem}");
    }
    if cfg!(target_os = "linux") {
        assert!(mem["meminfo"]["total"].as_u64().is_some_and(|t| t > 0), "{mem}");
    }
    let (code, cpu) = get(&addr, "/litek8s/v1/cpu").await?;
    assert_eq!(code, 200);
    assert!(cpu["litek8s_usec"].is_u64() && cpu["cgroups"].is_array(), "{cpu}");
    // Every node, with `*` as clients send it: literal (the UI) or
    // percent-encoded (kubectl get --raw '...?node=*').
    for q in ["*", "%2A"] {
        let (code, all) = get(&addr, &format!("/litek8s/v1/memory?node={q}")).await?;
        assert_eq!(code, 200, "node={q}: {all}");
        assert!(all.as_array().is_some_and(|a| !a.is_empty() && a[0]["litek8s"].is_u64()), "node={q}: {all}");
    }
    // An in-memory server keeps nothing on disk.
    let (code, _) = get(&addr, "/litek8s/v1/disk").await?;
    assert_eq!(code, 404);
    Ok(())
}

#[tokio::test]
async fn crud_patch_and_conflicts() -> Result<()> {
    let addr = start().await?;
    let base = "/api/v1/namespaces/default/configmaps";
    let (code, created) = post(&addr, base, cm("a", json!({"k": "1"}))).await?;
    assert_eq!(code, 201);
    assert!(created["metadata"]["uid"].as_str().is_some_and(|u| u.len() == 36));
    let (code, dup) = post(&addr, base, cm("a", json!({}))).await?;
    assert_eq!((code, dup["reason"].clone()), (409, json!("AlreadyExists")));

    let (code, patched) = call(&addr, "PATCH", &format!("{base}/a"), "application/merge-patch+json", r#"{"data":{"j":"2"}}"#).await?;
    assert_eq!(code, 200);
    assert_eq!(patched["data"], json!({"k": "1", "j": "2"}));

    let mut stale = created.clone();
    stale["data"] = json!({"k": "stale"});
    let (code, conflict) = call(&addr, "PUT", &format!("{base}/a"), "application/json", &stale.to_string()).await?;
    assert_eq!((code, conflict["reason"].clone()), (409, json!("Conflict")));

    let (code, _) = call(&addr, "PATCH", &format!("{base}/a"), "application/json-patch+json", r#"[{"op":"remove","path":"/data/k"}]"#).await?;
    assert_eq!(code, 200);
    let (_, current) = get(&addr, &format!("{base}/a")).await?;
    assert_eq!(current["data"], json!({"j": "2"}));

    post(&addr, base, json!({"metadata": {"name": "b", "labels": {"app": "y"}}})).await?;
    let (_, list) = get(&addr, &format!("{base}?labelSelector=app%3Dy")).await?;
    let names: Vec<_> = list["items"].as_array().unwrap().iter().map(|i| i["metadata"]["name"].clone()).collect();
    assert_eq!(names, vec![json!("b")]);

    let (code, _) = call(&addr, "DELETE", &format!("{base}/a"), "application/json", "").await?;
    assert_eq!(code, 200);
    let (code, missing) = get(&addr, &format!("{base}/a")).await?;
    assert_eq!((code, missing["message"].clone()), (404, json!("configmaps \"a\" not found")));
    Ok(())
}

#[tokio::test]
async fn legacy_watch_routes_reject_mutations_and_subresources() -> Result<()> {
    let addr = start().await?;
    let collection = "/api/v1/namespaces/default/configmaps";
    assert_eq!(post(&addr, collection, cm("keep", json!({}))).await?.0, 201);
    let legacy = "/api/v1/watch/namespaces/default/configmaps";
    let created = cm("unexpected", json!({})).to_string();
    assert_eq!(call(&addr, "POST", legacy, "application/json", &created).await?.0, 405);
    assert_eq!(call(&addr, "DELETE", &format!("{legacy}/keep"), "application/json", "").await?.0, 405);
    assert_eq!(get(&addr, &format!("{collection}/unexpected")).await?.0, 404);
    assert_eq!(get(&addr, &format!("{collection}/keep")).await?.0, 200);
    assert_eq!(get(&addr, "/api/v1/namespaces/default/status").await?.0, 200);
    assert_eq!(get(&addr, "/api/v1/watch/namespaces/default/status").await?.0, 404);
    Ok(())
}

#[tokio::test]
async fn watch_resumes_from_resource_version() -> Result<()> {
    let addr = start().await?;
    let base = "/api/v1/namespaces/default/configmaps";
    let (_, first) = post(&addr, base, cm("before", json!({}))).await?;
    let rv = first["metadata"]["resourceVersion"].as_str().unwrap().to_string();

    let mut stream = TcpStream::connect(&addr).await?;
    let request = format!(
        "GET {base}?watch=true&resourceVersion={rv}&timeoutSeconds=5 HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    post(&addr, base, cm("after", json!({}))).await?;

    let mut reader = BufReader::new(stream);
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !seen.contains("\"after\"") && tokio::time::Instant::now() < deadline {
        let mut line = String::new();
        if tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await.is_err() || line.is_empty() {
            break;
        }
        seen.push_str(&line);
    }
    assert!(seen.contains(r#""type":"ADDED""#), "watch output: {seen}");
    assert!(seen.contains("\"after\""), "watch output: {seen}");
    assert!(!seen.contains("\"before\""), "replayed an older object: {seen}");
    Ok(())
}

#[tokio::test]
async fn watch_from_an_expired_resource_version_ends_with_an_error_event() -> Result<()> {
    // A restarted server has no event history: older versions are expired.
    let dir = tempfile::tempdir()?;
    let (addr, server, state_ref) = {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let state = Arc::new(ApiState::open(Some(dir.path()), addr.clone(), false)?);
        let state_ref = Arc::downgrade(&state);
        let server = tokio::spawn(serve_listener(state, listener));
        (addr, server, state_ref)
    };
    let base = "/api/v1/namespaces/default/configmaps";
    post(&addr, base, cm("a", json!({}))).await?;
    post(&addr, base, cm("b", json!({}))).await?;
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    // Connection tasks can outlive the listener. Wait for them to release the WAL.
    tokio::time::timeout(Duration::from_secs(5), async {
        while state_ref.strong_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("original API server did not release the WAL")?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let restarted = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(Some(dir.path()), restarted.clone(), false)?);
    tokio::spawn(serve_listener(state, listener));

    // Like kube-apiserver: 200 and an ERROR event, which makes client-go
    // relist (a 410 response makes its RetryWatcher retry forever).
    let (code, event) = get(&restarted, &format!("{base}?watch=true&resourceVersion=1")).await?;
    assert_eq!(code, 200);
    assert_eq!((event["type"].as_str(), event["object"]["code"].as_i64()), (Some("ERROR"), Some(410)));
    assert_eq!(event["object"]["reason"], "Expired");
    Ok(())
}

#[tokio::test]
async fn crds_serve_custom_resources() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    tokio::spawn(litek8s::kube::controllers::run(state.clone()));
    tokio::spawn(serve_listener(state, listener));
    let crd = json!({
        "apiVersion": "apiextensions.k8s.io/v1",
        "kind": "CustomResourceDefinition",
        "metadata": {"name": "widgets.example.dev"},
        "spec": {
            "group": "example.dev",
            "scope": "Namespaced",
            "names": {"plural": "widgets", "singular": "widget", "kind": "Widget"},
            "versions": [{"name": "v1", "served": true, "storage": true, "subresources": {"status": {}}}],
        },
    });
    let (code, stored) = post(&addr, "/apis/apiextensions.k8s.io/v1/customresourcedefinitions", crd).await?;
    assert_eq!(code, 201);
    assert_eq!(stored["status"]["conditions"][1]["type"], "Established");
    let path = "/apis/example.dev/v1/namespaces/default/widgets";
    let (code, w) = post(&addr, path, json!({"apiVersion": "example.dev/v1", "kind": "Widget", "metadata": {"name": "w"}, "spec": {"size": 3}, "status": {"ignored": true}})).await?;
    assert_eq!(code, 201);
    assert_eq!(w["status"], Value::Null, "status is dropped on create when it is a subresource");
    let (code, _) = call(&addr, "PUT", &format!("{path}/w/status"), "application/json", &json!({"metadata": {"name": "w"}, "status": {"ready": true}}).to_string()).await?;
    assert_eq!(code, 200);
    let (_, w) = get(&addr, &format!("{path}/w")).await?;
    assert_eq!((w["spec"]["size"].clone(), w["status"]["ready"].clone()), (json!(3), json!(true)));
    let (code, _) = call(&addr, "PATCH", &format!("{path}/w"), "application/strategic-merge-patch+json", "{}").await?;
    assert_eq!(code, 415, "strategic merge patch is rejected for custom resources");

    let instance = format!("{path}/w");
    let patch_type = "application/merge-patch+json";
    assert_eq!(call(&addr, "PATCH", &instance, patch_type, r#"{"metadata":{"finalizers":["example.dev/hold"]}}"#).await?.0, 200);
    let definition = "/apis/apiextensions.k8s.io/v1/customresourcedefinitions/widgets.example.dev";
    let (code, pending) = call(&addr, "DELETE", definition, "application/json", "").await?;
    assert_eq!(code, 200, "{pending}");
    assert!(pending["metadata"]["deletionTimestamp"].is_string());
    assert_eq!(pending["metadata"]["finalizers"], json!(["customresourcecleanup.apiextensions.k8s.io"]));
    assert_eq!(post(&addr, path, json!({"metadata":{"name":"late"}})).await?.0, 405);
    assert_eq!(call(&addr, "PATCH", &format!("{path}/late?fieldManager=test"), "application/apply-patch+yaml",
        r#"{"apiVersion":"example.dev/v1","kind":"Widget","metadata":{"name":"late"}}"#).await?.0, 405);
    let (code, _) = call(&addr, "PATCH", definition, patch_type, r#"{"metadata":{"finalizers":[]}}"#).await?;
    assert_eq!(code, 409);
    let dry_run = format!("{definition}?dryRun=All");
    assert_eq!(call(&addr, "PATCH", &dry_run, patch_type, r#"{"metadata":{"finalizers":[]}}"#).await?.0, 409);
    let mut finalizer_removal = get(&addr, definition).await?.1;
    finalizer_removal["metadata"].as_object_mut().unwrap().remove("resourceVersion");
    finalizer_removal["metadata"]["finalizers"] = json!([]);
    assert_eq!(call(&addr, "PUT", &dry_run, "application/json", &finalizer_removal.to_string()).await?.0, 409);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (code, child) = get(&addr, &instance).await?;
            assert_eq!(code, 200, "{child}");
            if child["metadata"]["deletionTimestamp"].is_string() {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    assert_eq!(get(&addr, definition).await?.0, 200);
    assert_eq!(call(&addr, "PATCH", &instance, patch_type, r#"{"metadata":{"finalizers":[]}}"#).await?.0, 200);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if get(&addr, definition).await?.0 == 404 {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    assert_eq!(get(&addr, &instance).await?.0, 404);
    Ok(())
}

#[tokio::test]
async fn namespace_deletion_cascades_and_finalizers_block() -> Result<()> {
    let addr = start().await?;
    post(&addr, "/api/v1/namespaces", json!({"metadata": {"name": "tmp"}})).await?;
    post(&addr, "/api/v1/namespaces/tmp/configmaps", cm("inside", json!({}))).await?;
    let held = json!({"metadata": {"name": "held", "finalizers": ["example.dev/hold"]}});
    post(&addr, "/api/v1/namespaces/default/configmaps", held).await?;

    let (code, _) = call(&addr, "DELETE", "/api/v1/namespaces/default/configmaps/held", "application/json", "").await?;
    assert_eq!(code, 200);
    let (code, still) = get(&addr, "/api/v1/namespaces/default/configmaps/held").await?;
    assert_eq!(code, 200, "an object with finalizers survives delete");
    assert!(still["metadata"]["deletionTimestamp"].is_string());
    call(&addr, "PATCH", "/api/v1/namespaces/default/configmaps/held", "application/merge-patch+json", r#"{"metadata":{"finalizers":null}}"#).await?;
    let (code, _) = get(&addr, "/api/v1/namespaces/default/configmaps/held").await?;
    assert_eq!(code, 404, "removing the last finalizer completes the delete");

    call(&addr, "DELETE", "/api/v1/namespaces/tmp", "application/json", "").await?;
    let (code, _) = get(&addr, "/api/v1/namespaces/tmp/configmaps/inside").await?;
    assert_eq!(code, 404);
    let (code, _) = post(&addr, "/api/v1/namespaces/tmp/configmaps", cm("late", json!({}))).await?;
    assert_eq!(code, 404, "creating in a missing namespace fails");
    Ok(())
}

/// A server with the controllers running (no node agent: pods do not run,
/// the test plays the kubelet by writing pod status).
async fn start_with_controllers() -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    tokio::spawn(litek8s::kube::controllers::run(state.clone()));
    tokio::spawn(serve_listener(state, listener));
    Ok(addr)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pod_bindings_reject_stale_and_competing_writers() -> Result<()> {
    let addr = start().await?;
    let pods = "/api/v1/namespaces/default/pods";
    let pod_path = format!("{pods}/reused");
    let bind_path = format!("{pod_path}/binding");
    let pod = json!({"metadata": {"name": "reused", "annotations": {"example.com/keep": "original", "example.com/replace": "original"}},
        "spec": {"schedulerName": "alternate",
        "containers": [{"name": "c", "image": "busybox"}]}});
    let (code, original) = post(&addr, pods, pod.clone()).await?;
    assert_eq!(code, 201, "{original}");
    let (code, _) = call(&addr, "DELETE", &pod_path, "application/json", "").await?;
    assert_eq!(code, 200);
    let (code, replacement) = post(&addr, pods, pod).await?;
    assert_eq!(code, 201, "{replacement}");

    let binding = |identity: &Value, node: &str| json!({"apiVersion": "v1", "kind": "Binding",
        "metadata": {"namespace": "default", "name": "reused", "uid": identity["metadata"]["uid"],
            "labels": {"zone": null},
            "annotations": {"example.com/replace": node, "example.com/empty": null, (format!("example.com/{node}")): "winner"}},
        "target": {"kind": "Node", "name": node}});
    let (code, response) = post(&addr, &bind_path, binding(&original, "a")).await?;
    assert_eq!(code, 409, "{response}");
    let mut old_version = binding(&replacement, "a");
    old_version["metadata"]["resourceVersion"] = original["metadata"]["resourceVersion"].clone();
    let (code, response) = post(&addr, &bind_path, old_version).await?;
    assert_eq!(code, 409, "{response}");
    let (code, response) = post(&addr, &format!("{bind_path}?dryRun=All"), binding(&replacement, "a")).await?;
    assert_eq!(code, 201, "{response}");
    assert_eq!(get(&addr, &pod_path).await?.1, replacement);

    let (a, b) = tokio::join!(post(&addr, &bind_path, binding(&replacement, "a")), post(&addr, &bind_path, binding(&replacement, "b")));
    let (a, b) = (a?, b?);
    assert!(matches!((a.0, b.0), (201, 409) | (409, 201)), "{a:?}, {b:?}");
    let (_, stored) = get(&addr, &pod_path).await?;
    let winner = if a.0 == 201 { "a" } else { "b" };
    assert_eq!(stored["spec"]["nodeName"], winner);
    assert_eq!(stored["metadata"]["annotations"], json!({
        "example.com/keep": "original", "example.com/replace": winner, "example.com/empty": "", (format!("example.com/{winner}")): "winner",
    }));
    assert_eq!(stored["spec"]["schedulerName"], "alternate");
    assert_eq!(stored["metadata"]["generation"], replacement["metadata"]["generation"]);
    let scheduled = stored["status"]["conditions"].as_array().unwrap().iter().find(|c| c["type"] == "PodScheduled").unwrap();
    assert_eq!(scheduled["status"], "True");
    assert!(scheduled.get("lastUpdateTime").is_none());
    assert!(scheduled.get("lastProbeTime").is_some_and(Value::is_null));
    assert!(scheduled["lastTransitionTime"].is_string());
    let (code, status) = call(&addr, "PUT", &format!("{pod_path}/status?fieldValidation=Strict"), "application/json", &stored.to_string()).await?;
    assert_eq!(code, 200, "{status}");
    let round_tripped = status["status"]["conditions"].as_array().unwrap().iter().find(|c| c["type"] == "PodScheduled").unwrap();
    assert_eq!(round_tripped["status"], "True");
    assert_eq!(round_tripped["lastTransitionTime"], scheduled["lastTransitionTime"]);
    Ok(())
}

#[tokio::test]
async fn pod_binding_validates_the_body_identity_and_node_target() -> Result<()> {
    let addr = start().await?;
    let pods = "/api/v1/namespaces/default/pods";
    let path = format!("{pods}/p/binding");
    let (code, pod) = post(&addr, pods, json!({"metadata": {"name": "p"},
        "spec": {"containers": [{"name": "c", "image": "busybox"}]}})).await?;
    assert_eq!(code, 201, "{pod}");
    let binding = json!({"apiVersion": "v1", "kind": "Binding", "metadata": {"name": "p"}, "target": {"name": "n"}});
    for (field, value) in [
        ("/metadata/name", json!("")),
        ("/metadata/name", json!("other")),
        ("/metadata/namespace", json!(7)),
        ("/metadata/labels", json!({"example.com/invalid": 1})),
        ("/metadata/uid", json!(100)),
        ("/metadata/resourceVersion", json!(2)),
        ("/target/name", json!("")),
        ("/target/kind", json!("Minion")),
        ("/metadata/annotations", json!({"example.com/invalid": 1})),
    ] {
        let mut invalid = binding.clone();
        let (parent, key) = field.rsplit_once('/').unwrap();
        invalid.pointer_mut(parent).unwrap()[key] = value;
        let (code, response) = post(&addr, &path, invalid).await?;
        assert_eq!(code, 400, "{field}: {response}");
    }
    let mut unnamed = binding.clone();
    unnamed["metadata"].as_object_mut().unwrap().remove("name");
    assert_eq!(post(&addr, &path, unnamed).await?.0, 400);
    let mut empty_kind = binding.clone();
    empty_kind["target"]["kind"] = json!("");
    assert_eq!(post(&addr, &format!("{path}?dryRun=All"), empty_kind).await?.0, 201);
    let pod_path = format!("{pods}/p");
    assert_eq!(get(&addr, &pod_path).await?.1, pod);
    let mut old = pod;
    let ready = json!({"type": "Ready", "status": "False", "lastTransitionTime": "2024-01-01T00:00:00Z"});
    old["status"]["conditions"] = json!([ready, {
        "type": "PodScheduled", "status": "True", "reason": "Existing", "lastTransitionTime": "2024-02-01T00:00:00Z",
    }]);
    let (code, status) = call(&addr, "PUT", &format!("{pod_path}/status"), "application/json", &old.to_string()).await?;
    assert_eq!(code, 200, "{status}");
    let (code, response) = post(&addr, &path, binding).await?;
    assert_eq!(code, 201, "{response}");
    let (_, bound) = get(&addr, &pod_path).await?;
    assert_eq!(bound["status"]["conditions"], json!([ready, {
        "type": "PodScheduled", "status": "True", "lastProbeTime": null, "lastTransitionTime": "2024-02-01T00:00:00Z",
    }]));
    Ok(())
}

#[tokio::test]
async fn pod_binding_rejects_terminating_or_gated_pods() -> Result<()> {
    let addr = start().await?;
    let pods = "/api/v1/namespaces/default/pods";
    let container = json!([{"name": "c", "image": "busybox"}]);
    let (code, response) = post(&addr, pods, json!({"metadata": {"name": "gated"},
        "spec": {"containers": container, "schedulingGates": [{"name": "example.com/ready"}]}})).await?;
    assert_eq!(code, 201, "{response}");
    let (code, response) = post(&addr, pods, json!({"metadata": {"name": "deleting", "finalizers": ["example.com/hold"]},
        "spec": {"containers": container}})).await?;
    assert_eq!(code, 201, "{response}");
    let (code, _) = call(&addr, "DELETE", &format!("{pods}/deleting"), "application/json", "").await?;
    assert_eq!(code, 200);

    for name in ["gated", "deleting"] {
        let (code, response) = post(&addr, &format!("{pods}/{name}/binding"), json!({"apiVersion": "v1", "kind": "Binding",
            "metadata": {"name": name}, "target": {"kind": "Node", "name": "a"}})).await?;
        assert_eq!(code, 409, "{response}");
        let (_, pod) = get(&addr, &format!("{pods}/{name}")).await?;
        assert!(pod["spec"]["nodeName"].as_str().is_none_or(str::is_empty));
    }
    Ok(())
}

#[tokio::test]
async fn pod_updates_preserve_scheduling_ownership() -> Result<()> {
    let addr = start().await?;
    let pods = "/api/v1/namespaces/default/pods";
    let path = format!("{pods}/p");
    let (code, pod) = post(&addr, pods, json!({"metadata": {"name": "p"},
        "spec": {"schedulerName": "alternate", "containers": [{"name": "c", "image": "busybox"}]}})).await?;
    assert_eq!(code, 201, "{pod}");
    for (content_type, patch, field) in [
        ("application/merge-patch+json", json!({"spec": {"nodeName": "n"}}), "spec.nodeName"),
        ("application/json-patch+json", json!([{"op": "replace", "path": "/spec/schedulerName", "value": ""}]), "spec.schedulerName"),
        ("application/strategic-merge-patch+json", json!({"spec": {"schedulerName": null}}), "spec.schedulerName"),
        ("application/apply-patch+yaml", json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "p"},
            "spec": {"schedulerName": "different"}}), "spec.schedulerName"),
    ] {
        let path = format!("{path}?fieldManager=scheduler-test&force=true");
        let (code, response) = call(&addr, "PATCH", &path, content_type, &patch.to_string()).await?;
        assert_eq!(code, 422, "{response}");
        assert_eq!(response["details"]["causes"][0]["field"], field);
    }
    assert_eq!(get(&addr, &path).await?.1, pod);
    let (code, response) = post(&addr, &format!("{path}/binding"), json!({"metadata": {"name": "p"}, "target": {"name": "n"}})).await?;
    assert_eq!(code, 201, "{response}");
    let (_, bound) = get(&addr, &path).await?;
    let mut changed = bound.clone();
    changed["spec"]["nodeName"] = json!("");
    let (code, response) = call(&addr, "PUT", &path, "application/json", &changed.to_string()).await?;
    assert_eq!(code, 422, "{response}");
    assert_eq!(response["details"]["causes"][0]["field"], "spec.nodeName");
    let mut edited = bound;
    edited["metadata"]["labels"]["edited"] = json!("yes");
    edited["spec"]["containers"][0]["image"] = json!("busybox:1");
    let (code, mut edited) = call(&addr, "PUT", &path, "application/json", &edited.to_string()).await?;
    assert_eq!(code, 200, "{edited}");
    assert_eq!(edited["metadata"]["labels"]["edited"], "yes");
    assert_eq!(edited["spec"]["containers"][0]["image"], "busybox:1");
    edited["spec"]["nodeName"] = json!("other");
    edited["spec"]["schedulerName"] = json!("other");
    edited["status"]["phase"] = json!("Running");
    let (code, status) = call(&addr, "PUT", &format!("{path}/status"), "application/json", &edited.to_string()).await?;
    assert_eq!(code, 200, "{status}");
    assert_eq!(status["status"]["phase"], "Running");
    assert_eq!(status["spec"]["nodeName"], "n");
    assert_eq!(status["spec"]["schedulerName"], "alternate");
    let (code, ephemeral) = call(&addr, "PATCH", &format!("{path}/ephemeralcontainers"), "application/merge-patch+json", &json!({
        "spec": {"nodeName": "other", "schedulerName": "other", "ephemeralContainers": [{"name": "debug", "image": "busybox"}]},
    }).to_string()).await?;
    assert_eq!(code, 200, "{ephemeral}");
    assert_eq!(ephemeral["spec"]["ephemeralContainers"][0]["name"], "debug");
    assert_eq!(ephemeral["spec"]["nodeName"], "n");
    assert_eq!(ephemeral["spec"]["schedulerName"], "alternate");
    Ok(())
}

#[tokio::test]
async fn pods_with_scheduling_gates_must_start_unassigned() -> Result<()> {
    let addr = start().await?;
    let pods = "/api/v1/namespaces/default/pods";
    let path = format!("{pods}/gated");
    let mut pod = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "gated"},
        "spec": {"nodeName": "n", "containers": [{"name": "c", "image": "busybox"}],
            "schedulingGates": [{"name": "foo"}, {"name": "bar"}]}});
    let (code, response) = post(&addr, pods, pod.clone()).await?;
    assert_eq!(code, 422, "{response}");
    assert_eq!(response["details"]["causes"][0]["field"], "spec.nodeName");
    let (code, response) = call(&addr, "PATCH", &format!("{path}?fieldManager=gate-test"), "application/apply-patch+yaml", &pod.to_string()).await?;
    assert_eq!(code, 422, "{response}");
    assert_eq!(get(&addr, &path).await?.0, 404);
    pod["spec"].as_object_mut().unwrap().remove("nodeName");
    let (code, response) = post(&addr, pods, pod).await?;
    assert_eq!(code, 201, "{response}");
    assert_eq!(response["status"]["phase"], "Pending");
    let condition = &response["status"]["conditions"][0];
    assert_eq!(condition["type"], "PodScheduled");
    assert_eq!(condition["status"], "False");
    assert_eq!(condition["reason"], "SchedulingGated");
    assert_eq!(condition["message"], "Scheduling is blocked due to non-empty scheduling gates");
    assert!(condition["lastTransitionTime"].is_string());
    // The upstream scheduling test uses a strategic two-way patch, deleting by name.
    let strategic = "application/strategic-merge-patch+json";
    let delete_foo = r#"{"spec":{"$setElementOrder/schedulingGates":[{"name":"bar"}],"schedulingGates":[{"$patch":"delete","name":"foo"}]}}"#;
    let (code, partial) = call(&addr, "PATCH", &path, strategic, delete_foo).await?;
    assert_eq!(code, 200, "{partial}");
    assert_eq!(partial["spec"]["schedulingGates"], json!([{"name": "bar"}]));
    assert_eq!(partial["status"], response["status"]);
    let (code, response) = call(&addr, "PATCH", &path, "application/merge-patch+json", r#"{"spec":{"schedulingGates":[{"name":"example.com/new"}]}}"#).await?;
    assert_eq!(code, 422, "{response}");
    let (code, response) = call(&addr, "PATCH", &path, "application/merge-patch+json", r#"{"spec":{"schedulingGates":[]}}"#).await?;
    assert_eq!(code, 200, "{response}");
    let (code, response) = post(&addr, &format!("{path}/binding"), json!({"metadata": {"name": "gated"}, "target": {"name": "n"}})).await?;
    assert_eq!(code, 201, "{response}");
    let bound = get(&addr, &path).await?.1;
    assert_eq!(bound["spec"]["nodeName"], "n");
    let scheduled = &bound["status"]["conditions"][0];
    assert_eq!(scheduled["type"], "PodScheduled");
    assert_eq!(scheduled["status"], "True");
    assert!(scheduled.get("reason").is_none() && scheduled.get("message").is_none());
    Ok(())
}

#[tokio::test]
async fn pod_scheduler_selectors_use_the_default_for_persisted_legacy_pods() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let key = |name| ObjectKey::new("", "pods", "default", name);
    let legacy = [("empty", Some("")), ("missing", None), ("named", Some("alternate"))];
    {
        let state = ApiState::open(Some(dir.path()), addr.clone(), false)?;
        for (name, scheduler) in legacy {
            let mut pod = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "namespace": "default", "generation": 1},
                "spec": {"containers": [{"name": "c", "image": "busybox"}]}});
            if let Some(scheduler) = scheduler {
                pod["spec"]["schedulerName"] = json!(scheduler);
            }
            state.store().create(key(name), pod).unwrap();
        }
    }
    let state = Arc::new(ApiState::open(Some(dir.path()), addr.clone(), false)?);
    tokio::spawn(serve_listener(state.clone(), listener));
    let pods = "/api/v1/namespaces/default/pods";
    let names = |items: &[Value]| items.iter().map(|p| p["metadata"]["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    for (selector, expected) in [
        ("spec.schedulerName=default-scheduler", vec!["empty", "missing"]),
        ("spec.schedulerName==default-scheduler,spec.nodeName=", vec!["empty", "missing"]),
        ("spec.schedulerName!=alternate,metadata.name=missing", vec!["missing"]),
        ("spec.schedulerName!=default-scheduler", vec!["named"]),
        ("spec.schedulerName=", vec![]),
    ] {
        let (code, list) = get(&addr, &format!("{pods}?fieldSelector={selector}")).await?;
        assert_eq!(code, 200, "{list}");
        let items = list["items"].as_array().unwrap();
        assert_eq!(names(items), expected, "{selector}");
        for item in items {
            let scheduler = if item["metadata"]["name"] == "named" { "alternate" } else { "default-scheduler" };
            assert_eq!(item["spec"]["schedulerName"], scheduler);
        }
    }

    let initial = format!("{pods}?watch=true&sendInitialEvents=true&timeoutSeconds=1&fieldSelector=spec.schedulerName==default-scheduler");
    let (code, events) = get(&addr, &initial).await?;
    assert_eq!(code, 200, "{events}");
    let events: Vec<Value> = events.as_str().context("expected an initial watch stream")?.lines().map(serde_json::from_str).collect::<serde_json::Result<_>>()?;
    let added: Vec<Value> = events.iter().filter(|event| event["type"] == "ADDED").map(|event| event["object"].clone()).collect();
    assert_eq!(names(&added), ["empty", "missing"]);
    assert!(added.iter().all(|pod| pod["spec"]["schedulerName"] == "default-scheduler"));

    let rv = state.store().current_rv();
    for (name, scheduler) in legacy {
        let mut pod = state.store().get(&key(name)).unwrap();
        assert_eq!(pod.pointer("/spec/schedulerName").and_then(Value::as_str), scheduler);
        let expected = resource_version(&pod);
        pod["metadata"]["labels"]["replayed"] = json!("yes");
        state.store().update(key(name), pod, expected).unwrap();
    }
    let replay = format!("{pods}?watch=true&resourceVersion={rv}&timeoutSeconds=1&fieldSelector=spec.schedulerName!=,metadata.name=missing");
    let (code, event) = get(&addr, &replay).await?;
    assert_eq!(code, 200, "{event}");
    assert_eq!(event["type"], "MODIFIED");
    assert_eq!(event["object"]["metadata"]["name"], "missing");
    assert_eq!(event["object"]["spec"]["schedulerName"], "default-scheduler");

    for (name, scheduler) in legacy.into_iter().filter(|(_, scheduler)| *scheduler != Some("alternate")) {
        let path = format!("{pods}/{name}");
        let (code, mut pod) = get(&addr, &path).await?;
        assert_eq!(code, 200, "{pod}");
        assert_eq!(pod["spec"]["schedulerName"], "default-scheduler");
        let spec = pod["spec"].as_object_mut().unwrap();
        if let Some(scheduler) = scheduler {
            spec.insert("schedulerName".into(), json!(scheduler));
        } else {
            spec.remove("schedulerName");
        }
        let (code, updated) = call(&addr, "PUT", &path, "application/json", &pod.to_string()).await?;
        assert_eq!(code, 200, "{updated}");
        assert_eq!(updated["metadata"]["generation"], 1);
        assert_eq!(state.store().get(&key(name)).unwrap()["spec"]["schedulerName"], "default-scheduler");
    }
    Ok(())
}

async fn eventually<F, Fut>(what: &str, mut check: F) -> Result<Value>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<Value>>>,
{
    for _ in 0..100 {
        if let Some(v) = check().await? {
            return Ok(v);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("timed out waiting for {what}")
}

#[tokio::test]
async fn topology_spread_retries_after_an_assigned_peer_is_relabeled() -> Result<()> {
    let addr = start_with_controllers().await?;
    let (code, node) = post(&addr, "/api/v1/nodes", json!({"metadata": {"name": "a", "labels": {"topology.kubernetes.io/zone": "east"}}})).await?;
    assert_eq!(code, 201, "{node}");
    let (code, response) = call(&addr, "PATCH", "/api/v1/nodes/a/status", "application/merge-patch+json",
        r#"{"status":{"conditions":[{"type":"Ready","status":"True"}]}}"#).await?;
    assert_eq!(code, 200, "{response}");

    let pods = "/api/v1/namespaces/default/pods";
    let (code, peer) = post(&addr, pods, json!({"metadata": {"name": "peer", "labels": {"app": "spread"}},
        "spec": {"nodeName": "a", "containers": [{"name": "c", "image": "nginx"}]}})).await?;
    assert_eq!(code, 201, "{peer}");
    let (code, incoming) = post(&addr, pods, json!({"metadata": {"name": "incoming", "labels": {"app": "spread"}},
        "spec": {"containers": [{"name": "c", "image": "nginx"}], "topologySpreadConstraints": [{
            "topologyKey": "topology.kubernetes.io/zone", "whenUnsatisfiable": "DoNotSchedule", "maxSkew": 1,
            "minDomains": 2, "labelSelector": {"matchLabels": {"app": "spread"}}
        }]}})).await?;
    assert_eq!(code, 201, "{incoming}");
    let incoming = format!("{pods}/incoming");
    eventually("Pending topology spread", || async {
        let (_, pod) = get(&addr, &incoming).await?;
        let blocked = pod["status"]["conditions"].as_array().is_some_and(|conditions| conditions.iter().any(|c| {
            c["type"] == "PodScheduled" && c["status"] == "False"
                && c["message"].as_str().is_some_and(|message| message.contains("pod topology spread constraints"))
        }));
        Ok(blocked.then_some(pod))
    }).await?;

    let (code, peer) = call(&addr, "PATCH", &format!("{pods}/peer"), "application/merge-patch+json",
        r#"{"metadata":{"labels":{"app":"other"}}}"#).await?;
    assert_eq!(code, 200, "{peer}");
    eventually("binding after an assigned peer label change", || async {
        let (_, pod) = get(&addr, &incoming).await?;
        Ok((pod["spec"]["nodeName"] == "a").then_some(pod))
    }).await?;
    Ok(())
}

#[tokio::test]
async fn foreground_deletion_of_a_service_finishes() -> Result<()> {
    // Argo CD deletes an Application's resources in the foreground; the
    // Service's EndpointSlice (blockOwnerDeletion) must not come back.
    let addr = start_with_controllers().await?;
    let pod = json!({"metadata": {"name": "p", "labels": {"app": "x"}}, "spec": {"containers": [{"name": "c", "image": "nginx:1"}]}});
    let (_, pod) = post(&addr, "/api/v1/namespaces/default/pods", pod).await?;
    let mut status = pod.clone();
    status["status"] = json!({"phase": "Running", "podIP": "10.42.0.9",
        "conditions": [{"type": "Ready", "status": "True", "lastTransitionTime": "2026-01-01T00:00:00Z"}]});
    call(&addr, "PUT", "/api/v1/namespaces/default/pods/p/status", "application/json", &status.to_string()).await?;
    let svc = json!({"metadata": {"name": "web"}, "spec": {"selector": {"app": "x"}, "ports": [{"port": 80}]}});
    post(&addr, "/api/v1/namespaces/default/services", svc).await?;
    eventually("an EndpointSlice", || async {
        let (_, l) = get(&addr, "/apis/discovery.k8s.io/v1/namespaces/default/endpointslices?labelSelector=kubernetes.io%2Fservice-name%3Dweb").await?;
        Ok(l["items"].as_array().is_some_and(|a| !a.is_empty()).then_some(l))
    })
    .await?;
    let (code, _) = call(&addr, "DELETE", "/api/v1/namespaces/default/services/web", "application/json", r#"{"propagationPolicy":"Foreground"}"#).await?;
    assert_eq!(code, 200);
    eventually("the Service gone", || async {
        let (code, _) = get(&addr, "/api/v1/namespaces/default/services/web").await?;
        Ok((code == 404).then_some(Value::Null))
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn controllers_finish_foreground_deletions_started_before_they_ran() -> Result<()> {
    // As after a restart: the deletion began while no controller watched.
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    tokio::spawn(serve_listener(state.clone(), listener));
    let (_, cm_owner) = post(&addr, "/api/v1/namespaces/default/configmaps", cm("owner", json!({}))).await?;
    let mut dependent = cm("dependent", json!({}));
    dependent["metadata"]["ownerReferences"] = json!([{"apiVersion": "v1", "kind": "ConfigMap", "name": "owner",
        "uid": cm_owner["metadata"]["uid"], "blockOwnerDeletion": true}]);
    post(&addr, "/api/v1/namespaces/default/configmaps", dependent).await?;
    call(&addr, "DELETE", "/api/v1/namespaces/default/configmaps/owner", "application/json", r#"{"propagationPolicy":"Foreground"}"#).await?;
    let (code, _) = get(&addr, "/api/v1/namespaces/default/configmaps/owner").await?;
    assert_eq!(code, 200, "held by its foregroundDeletion finalizer");

    tokio::spawn(litek8s::kube::controllers::run(state));
    eventually("owner and dependent gone", || async {
        let (owner, _) = get(&addr, "/api/v1/namespaces/default/configmaps/owner").await?;
        let (dep, _) = get(&addr, "/api/v1/namespaces/default/configmaps/dependent").await?;
        Ok((owner == 404 && dep == 404).then_some(Value::Null))
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn deployment_rolls_out_through_replicasets_and_scheduler() -> Result<()> {
    let addr = start_with_controllers().await?;
    let node = json!({"metadata": {"name": "n1", "labels": {"kubernetes.io/hostname": "n1"}}});
    post(&addr, "/api/v1/nodes", node).await?;
    let status = json!({"metadata": {"name": "n1"}, "status": {
        "conditions": [{"type": "Ready", "status": "True"}],
        "allocatable": {"cpu": "4", "memory": "8Gi", "pods": "110"},
        "addresses": [{"type": "InternalIP", "address": "10.0.0.5"}],
    }});
    call(&addr, "PUT", "/api/v1/nodes/n1/status", "application/json", &status.to_string()).await?;

    let deploy = json!({"metadata": {"name": "web"}, "spec": {
        "replicas": 2,
        "selector": {"matchLabels": {"app": "web"}},
        "template": {"metadata": {"labels": {"app": "web"}}, "spec": {"containers": [{"name": "c", "image": "nginx:1"}]}},
    }});
    let (code, _) = post(&addr, "/apis/apps/v1/namespaces/default/deployments", deploy).await?;
    assert_eq!(code, 201);

    // Two pods, owned by the ReplicaSet, bound to the node.
    let pods = eventually("scheduled pods", || async {
        let (_, list) = get(&addr, "/api/v1/namespaces/default/pods?labelSelector=app%3Dweb").await?;
        let items = list["items"].as_array().cloned().unwrap_or_default();
        let bound = items.iter().filter(|p| p["spec"]["nodeName"] == "n1").count();
        Ok((bound == 2).then_some(json!(items)))
    })
    .await?;
    let rs_name = pods[0]["metadata"]["ownerReferences"][0]["name"].as_str().unwrap().to_string();
    assert!(rs_name.starts_with("web-"));
    assert!(pods[0]["metadata"]["labels"]["pod-template-hash"].is_string());
    assert_eq!(pods[0]["spec"]["serviceAccountName"], "default");

    // Play the kubelet: mark both pods Running and Ready.
    for pod in pods.as_array().unwrap() {
        let name = pod["metadata"]["name"].as_str().unwrap();
        // A status PUT replaces labels too, so send the whole pod.
        let mut status = pod.clone();
        status["status"] = json!({
            "phase": "Running",
            "conditions": [{"type": "Ready", "status": "True", "lastTransitionTime": "2026-01-01T00:00:00Z"}],
        });
        call(&addr, "PUT", &format!("/api/v1/namespaces/default/pods/{name}/status"), "application/json", &status.to_string()).await?;
    }
    let deploy = eventually("an available deployment", || async {
        let (_, d) = get(&addr, "/apis/apps/v1/namespaces/default/deployments/web").await?;
        Ok((d["status"]["availableReplicas"] == 2).then_some(d))
    })
    .await?;
    assert_eq!(deploy["status"]["observedGeneration"], deploy["metadata"]["generation"]);
    assert_eq!(deploy["metadata"]["annotations"]["deployment.kubernetes.io/revision"], "1");
    let conditions = deploy["status"]["conditions"].as_array().unwrap();
    assert!(conditions.iter().any(|c| c["type"] == "Available" && c["status"] == "True"));

    // Deleting the Deployment garbage-collects its ReplicaSet and pods.
    call(&addr, "DELETE", "/apis/apps/v1/namespaces/default/deployments/web", "application/json", "").await?;
    eventually("garbage collection", || async {
        let (_, pods) = get(&addr, "/api/v1/namespaces/default/pods").await?;
        let (_, rs) = get(&addr, "/apis/apps/v1/namespaces/default/replicasets").await?;
        // Bound pods terminate gracefully: with no kubelet on n1 they
        // stay with a deletionTimestamp, as in Kubernetes.
        let all_terminating = |l: &Value| l["items"].as_array().is_some_and(|a| a.iter().all(|o| o["metadata"]["deletionTimestamp"].is_string()));
        let empty = all_terminating(&pods) && rs["items"].as_array().is_some_and(|a| a.is_empty());
        Ok(empty.then_some(Value::Null))
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn inter_pod_affinity_requeues_on_namespace_and_peer_label_changes() -> Result<()> {
    let addr = start_with_controllers().await?;
    let addr = addr.as_str();
    for (node, zone) in [("a", "east"), ("b", "west")] {
        let (code, _) = post(addr, "/api/v1/nodes", json!({"metadata": {"name": node, "labels": {"zone": zone}}})).await?;
        assert_eq!(code, 201);
        let status = json!({"metadata": {"name": node, "labels": {"zone": zone}}, "status": {
            "conditions": [{"type": "Ready", "status": "True"}],
            "allocatable": {"cpu": "4", "memory": "8Gi", "pods": "110"},
        }});
        let (code, _) = call(addr, "PUT", &format!("/api/v1/nodes/{node}/status"), "application/json", &status.to_string()).await?;
        assert_eq!(code, 200);
    }
    let (code, _) = post(addr, "/api/v1/namespaces", json!({"metadata": {"name": "peers"}})).await?;
    assert_eq!(code, 201);
    let (code, _) = post(addr, "/api/v1/namespaces/peers/pods", json!({
        "metadata": {"name": "anchor", "labels": {"app": "anchor", "cohort": "other"}},
        "spec": {"nodeName": "a", "containers": [{"name": "c", "image": "pause"}]}
    })).await?;
    assert_eq!(code, 201);

    let probes = "/api/v1/namespaces/default/pods";
    let required = "requiredDuringSchedulingIgnoredDuringExecution";
    let term = json!({"topologyKey": "zone", "labelSelector": {"matchLabels": {"app": "anchor"}},
        "namespaceSelector": {"matchLabels": {"team": "blue"}}
    });
    for (probe, patch_path, patch) in [
        ("namespace", "/api/v1/namespaces/peers", r#"{"metadata":{"labels":{"team":"blue"}}}"#),
        ("peer", "/api/v1/namespaces/peers/pods/anchor", r#"{"metadata":{"labels":{"cohort":"first"}}}"#),
    ] {
        let mut rule = term.clone();
        if probe == "peer" {
            rule["matchLabelKeys"] = json!(["cohort", "missing"]);
            rule["mismatchLabelKeys"] = json!(["tenant"]);
        }
        let path = format!("{probes}/{probe}");
        let (code, _) = post(addr, probes, json!({
            "metadata": {"name": probe, "labels": {"cohort": "first", "tenant": "blue"}},
            "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": {"podAffinity": {required: [rule]}}}
        })).await?;
        assert_eq!(code, 201);
        eventually("required affinity pending", || async {
            let (_, pod) = get(addr, &path).await?;
            let pending = pod["status"]["conditions"].as_array().is_some_and(|conditions| conditions.iter().any(|c| {
                c["type"] == "PodScheduled" && c["status"] == "False"
                    && c["message"].as_str().is_some_and(|m| m.contains("didn't match pod affinity rules"))
            }));
            Ok(pending.then_some(pod))
        }).await?;
        if probe == "peer" {
            let (code, pod) = call(addr, "PATCH", &path, "application/merge-patch+json", r#"{"metadata":{"labels":{"cohort":"other"}}}"#).await?;
            assert_eq!(code, 200);
            assert_eq!(pod["spec"]["affinity"]["podAffinity"][required][0]["labelSelector"]["matchExpressions"],
                json!([
                    {"key": "cohort", "operator": "In", "values": ["first"]},
                    {"key": "tenant", "operator": "NotIn", "values": ["blue"]}
                ]));
        }
        let (code, _) = call(addr, "PATCH", patch_path, "application/merge-patch+json", patch).await?;
        assert_eq!(code, 200);
        eventually("required affinity bound", || async {
            let (_, pod) = get(addr, &path).await?;
            Ok((pod["spec"]["nodeName"] == "a").then_some(pod))
        }).await?;
    }

    let (code, _) = post(addr, probes, json!({
        "metadata": {"name": "preferred"},
        "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": {"podAffinity": {
            "preferredDuringSchedulingIgnoredDuringExecution": [{"weight": 100, "podAffinityTerm": term}]
        }}}
    })).await?;
    assert_eq!(code, 201);
    eventually("preferred affinity bound", || async {
        let (_, pod) = get(addr, &format!("{probes}/preferred")).await?;
        Ok((pod["spec"]["nodeName"] == "a").then_some(pod))
    }).await?;
    Ok(())
}

#[tokio::test]
async fn jobs_complete_and_no_op_updates_keep_the_resource_version() -> Result<()> {
    let addr = start_with_controllers().await?;
    let job = json!({"metadata": {"name": "once"}, "spec": {"template": {"spec": {
        "restartPolicy": "Never", "containers": [{"name": "c", "image": "busybox"}],
    }}}});
    post(&addr, "/apis/batch/v1/namespaces/default/jobs", job).await?;
    let pod = eventually("a job pod", || async {
        let (_, list) = get(&addr, "/api/v1/namespaces/default/pods?labelSelector=job-name%3Donce").await?;
        Ok(list["items"].as_array().and_then(|a| a.first().cloned()))
    })
    .await?;
    let name = pod["metadata"]["name"].as_str().unwrap();
    let mut status = pod.clone();
    status["status"] = json!({"phase": "Succeeded"});
    call(&addr, "PUT", &format!("/api/v1/namespaces/default/pods/{name}/status"), "application/json", &status.to_string()).await?;
    eventually("a complete job", || async {
        let (_, j) = get(&addr, "/apis/batch/v1/namespaces/default/jobs/once").await?;
        let done = j["status"]["conditions"].as_array().is_some_and(|cs| cs.iter().any(|c| c["type"] == "Complete" && c["status"] == "True"));
        Ok(done.then_some(j))
    })
    .await?;

    let (_, a) = post(&addr, "/api/v1/namespaces/default/configmaps", cm("same", json!({"k": "v"}))).await?;
    let (code, b) = call(&addr, "PUT", "/api/v1/namespaces/default/configmaps/same", "application/json", &a.to_string()).await?;
    assert_eq!(code, 200);
    assert_eq!(a["metadata"]["resourceVersion"], b["metadata"]["resourceVersion"], "an update that changes nothing is not a write");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_service_creates_get_distinct_addresses() -> Result<()> {
    let addr = start().await?;
    // Helm creates a chart's Services in parallel.
    let creates = (0..16).map(|i| {
        let addr = addr.clone();
        tokio::spawn(async move {
            let svc = json!({
                "apiVersion": "v1", "kind": "Service", "metadata": {"name": format!("s{i}")},
                "spec": {"type": "NodePort", "ports": [{"port": 80}]}
            });
            post(&addr, "/api/v1/namespaces/default/services", svc).await
        })
    });
    let mut ips = std::collections::HashSet::new();
    let mut ports = std::collections::HashSet::new();
    for create in creates.collect::<Vec<_>>() {
        let (code, svc) = create.await??;
        assert_eq!(code, 201, "{svc}");
        assert!(ips.insert(svc["spec"]["clusterIP"].as_str().unwrap().to_string()), "duplicate ClusterIP: {svc}");
        assert!(ports.insert(svc["spec"]["ports"][0]["nodePort"].as_i64().unwrap()), "duplicate nodePort: {svc}");
    }
    Ok(())
}

#[tokio::test]
async fn network_policy_end_port_on_create_and_update() -> Result<()> {
    const PATH: &str = "/apis/networking.k8s.io/v1/namespaces/default/networkpolicies";
    let addr = start().await?;
    for direction in ["ingress", "egress"] {
        let path = format!("{PATH}/{direction}");
        let mut policy = json!({"metadata": {"name": direction}, "spec": {"podSelector": {}}});
        policy["spec"][direction] = json!([{}, {"ports": [
            {"port": "serve-80"}, {"protocol": "UDP"}, {"port": 20000, "endPort": 20000}
        ]}]);
        for (method, url, expected) in [("POST", PATH, 201), ("PUT", path.as_str(), 200)] {
            for (port, field) in [
                (json!({"endPort": 20000}), "endPort"),
                (json!({"port": null, "endPort": 20000}), "endPort"),
                (json!({"port": "serve-80", "endPort": 20000}), "endPort"),
                (json!({"port": 30000, "endPort": 20000}), "endPort"),
                (json!({"port": 0, "endPort": 65535}), "port"),
                (json!({"port": 1, "endPort": 65536}), "endPort"),
                (json!({"port": 1, "endPort": "20000"}), "endPort"),
            ] {
                let mut invalid = policy.clone();
                invalid["spec"][direction][1]["ports"][2] = port;
                let (code, response) = call(&addr, method, url, "application/json", &invalid.to_string()).await?;
                assert_eq!(code, 422, "{method} {invalid}: {response}");
                let key = format!("spec.{direction}[1].ports[2].{field}");
                assert_eq!(response["details"]["causes"][0]["field"], key, "{response}");
            }
            let (code, stored) = call(&addr, method, url, "application/json", &policy.to_string()).await?;
            assert_eq!(code, expected, "{stored}");
            assert_eq!(stored["spec"][direction][1]["ports"][2]["endPort"], policy["spec"][direction][1]["ports"][2]["endPort"]);
            policy = stored;
            policy["spec"][direction][1]["ports"][2] = json!({"port": 1, "endPort": 65535});
        }
    }
    Ok(())
}

#[tokio::test]
async fn dry_run_and_rejected_services_release_their_allocations() -> Result<()> {
    const PATH: &str = "/api/v1/namespaces/default/services";
    let addr = start().await?;
    let service = |name, port| json!({
        "metadata": {"name": name},
        "spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Local",
            "ports": [{"port": port}],
        },
    });
    let (code, dry) = post(&addr, &format!("{PATH}?dryRun=All"), service("dry", 80)).await?;
    assert_eq!(code, 201, "{dry}");
    let (code, invalid) = post(&addr, PATH, service("invalid", 0)).await?;
    assert_eq!(code, 422, "{invalid}");
    let (code, stored) = post(&addr, PATH, service("actual", 80)).await?;
    assert_eq!(code, 201, "{stored}");
    for field in ["/spec/clusterIP", "/spec/ports/0/nodePort", "/spec/healthCheckNodePort"] {
        assert!(dry.pointer(field).is_some(), "{dry}");
        assert_eq!(dry.pointer(field), stored.pointer(field), "{field}");
    }
    Ok(())
}

async fn patch_service(addr: &str, name: &str, subresource: &str, patch: Value) -> Result<(u16, Value)> {
    call(addr, "PATCH", &format!("/api/v1/namespaces/default/services/{name}{subresource}"), "application/merge-patch+json", &patch.to_string()).await
}

#[tokio::test]
async fn stable_storage_resources_validate_spec_edits_and_migration_status() -> Result<()> {
    const CLASSES: &str = "/apis/storage.k8s.io/v1/volumeattributesclasses";
    const MIGRATIONS: &str = "/apis/storagemigration.k8s.io/v1/storageversionmigrations";
    const STATUS: &str = "/apis/storagemigration.k8s.io/v1/storageversionmigrations/objects/status";
    let addr = start().await?;

    let (code, class) = post(&addr, CLASSES, json!({
        "metadata": {"generateName": "fast-"}, "driverName": "example.test", "parameters": {"mode": "fast"},
    })).await?;
    assert_eq!(code, 201, "{class}");
    assert_eq!(class["kind"], "VolumeAttributesClass");
    let class_url = format!("{CLASSES}/{}", class["metadata"]["name"].as_str().unwrap());
    let (code, labeled) = call(&addr, "PATCH", &class_url, "application/strategic-merge-patch+json",
        r#"{"metadata":{"labels":{"speed":"fast"}}}"#).await?;
    assert_eq!(code, 200, "{labeled}");
    assert_eq!(labeled["metadata"]["labels"]["speed"], "fast");
    assert_eq!(call(&addr, "PATCH", &class_url, "application/merge-patch+json",
        r#"{"parameters":{"mode":"slow"}}"#).await?.0, 422);
    assert_eq!(call(&addr, "DELETE", &format!("{CLASSES}?labelSelector=speed%3Dfast"), "application/json", "").await?.0, 200);
    assert_eq!(get(&addr, &class_url).await?.0, 404);

    let (code, migration) = post(&addr, MIGRATIONS, json!({
        "metadata": {"name": "objects"}, "spec": {"resource": {"resource": "foo"}},
        "status": {"resourceVersion": "42"},
    })).await?;
    assert_eq!(code, 201, "{migration}");
    assert_eq!(migration["kind"], "StorageVersionMigration");
    assert_eq!(migration["status"], json!({}));
    assert_eq!(call(&addr, "PATCH", &format!("{MIGRATIONS}/objects"), "application/merge-patch+json",
        r#"{"spec":{"resource":{"resource":"secrets"}}}"#).await?.0, 422);
    let status = json!({"status": {"conditions": [{
        "type": "TestCondition", "status": "True", "reason": "TestReason", "message": "TestMessage",
        "lastTransitionTime": "2026-01-01T00:00:00Z",
    }], "resourceVersion": "42"}});
    let status_patch = json!([
        {"op": "add", "path": "/status/conditions", "value": status["status"]["conditions"]},
        {"op": "add", "path": "/status/resourceVersion", "value": "42"},
    ]);
    let (code, updated) = call(&addr, "PATCH", STATUS, "application/json-patch+json", &status_patch.to_string()).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["status"], status["status"]);
    let (code, updated) = call(&addr, "PATCH", STATUS, "application/merge-patch+json",
        r#"{"metadata":{"labels":{"ignored":"yes"}},"spec":{"resource":{"resource":"secrets"}}}"#).await?;
    assert_eq!(code, 200, "{updated}");
    assert!(updated.pointer("/metadata/labels/ignored").is_none());
    assert_eq!(updated["spec"], migration["spec"]);
    assert_eq!(call(&addr, "PATCH", STATUS, "application/merge-patch+json",
        r#"{"status":{"resourceVersion":"43"}}"#).await?.0, 422);
    Ok(())
}

#[tokio::test]
async fn namespace_deletion_waits_for_ccm_service_cleanup_and_cross_group_events() -> Result<()> {
    const NS: &str = "/api/v1/namespaces/cloud-cleanup";
    const SERVICE: &str = "/api/v1/namespaces/cloud-cleanup/services/front";
    const STATUS: &str = "/api/v1/namespaces/cloud-cleanup/services/front/status";
    const FINALIZER: &str = "service.kubernetes.io/load-balancer-cleanup";
    const EVENTS: &str = "/apis/events.k8s.io/v1/namespaces/cloud-cleanup/events";
    const CORE_EVENT: &str = "/api/v1/namespaces/cloud-cleanup/events/held";
    const EVENT_FINALIZER: &str = "example.test/hold-event";

    let addr = start_with_controllers().await?;
    assert_eq!(post(&addr, "/api/v1/namespaces", json!({"metadata": {"name": "cloud-cleanup"}})).await?.0, 201);
    let (code, original) = post(&addr, &format!("{NS}/services"), json!({
        "metadata": {"name": "front", "finalizers": [FINALIZER]},
        "spec": {"type": "LoadBalancer", "ports": [{"port": 80}]},
    })).await?;
    assert_eq!(code, 201, "{original}");
    let (code, event) = post(&addr, EVENTS, json!({
        "metadata": {"name": "held", "finalizers": [EVENT_FINALIZER]},
        "regarding": {"kind": "Service", "namespace": "cloud-cleanup", "name": "front"},
        "reason": "Provisioning", "note": "waiting for load balancer", "type": "Normal",
    })).await?;
    assert_eq!(code, 201, "{event}");
    let alternate_event = format!("{EVENTS}/held");
    assert_eq!(post(&addr, &format!("{NS}/configmaps"), cm("ordinary", json!({}))).await?.0, 201);

    let (code, terminating) = call(&addr, "DELETE", NS, "application/json", "").await?;
    assert!(matches!(code, 200 | 202), "{terminating}");
    let (code, namespace) = get(&addr, NS).await?;
    assert_eq!(code, 200, "{namespace}");
    assert_eq!(namespace["status"]["phase"], "Terminating");
    assert_eq!(get(&addr, &format!("{NS}/configmaps/ordinary")).await?.0, 404);
    let (code, held) = get(&addr, SERVICE).await?;
    assert_eq!(code, 200, "{held}");
    assert!(held["metadata"]["deletionTimestamp"].is_string());
    assert_eq!(held["metadata"]["uid"], original["metadata"]["uid"]);
    assert_eq!(held["metadata"]["finalizers"], json!([FINALIZER]));
    assert_eq!(held["spec"], original["spec"]);
    let (code, core) = get(&addr, CORE_EVENT).await?;
    assert_eq!(code, 200, "{core}");
    let (code, alternate) = get(&addr, &alternate_event).await?;
    assert_eq!(code, 200, "{alternate}");
    for held in [&core, &alternate] {
        assert_eq!(held["metadata"]["uid"], event["metadata"]["uid"]);
        assert_eq!(held["metadata"]["finalizers"], json!([EVENT_FINALIZER]));
        assert!(held["metadata"]["deletionTimestamp"].is_string(), "{held}");
    }
    assert_eq!(core["metadata"]["deletionTimestamp"], alternate["metadata"]["deletionTimestamp"]);

    let remove = json!({"metadata": {"$deleteFromPrimitiveList/finalizers": [FINALIZER]}}).to_string();
    let (code, preview) = call(&addr, "PATCH", &format!("{STATUS}?dryRun=All"), "application/strategic-merge-patch+json", &remove).await?;
    assert_eq!(code, 200, "{preview}");
    assert_eq!(preview["metadata"]["finalizers"], json!([]));
    assert_eq!(get(&addr, SERVICE).await?.1["metadata"]["finalizers"], json!([FINALIZER]));
    assert_eq!(get(&addr, NS).await?.0, 200);

    let (code, result) = call(&addr, "PATCH", STATUS, "application/strategic-merge-patch+json", &remove).await?;
    assert_eq!(code, 200, "{result}");
    assert_eq!(get(&addr, SERVICE).await?.0, 404);
    assert_eq!(get(&addr, NS).await?.0, 200);
    let (code, result) = call(&addr, "PATCH", CORE_EVENT, "application/merge-patch+json", r#"{"metadata":{"finalizers":null}}"#).await?;
    assert_eq!(code, 200, "{result}");
    assert_eq!(get(&addr, CORE_EVENT).await?.0, 404);
    assert_eq!(get(&addr, &alternate_event).await?.0, 404);
    eventually("namespace to finish after Service and Event cleanup", || async {
        let (code, result) = get(&addr, NS).await?;
        Ok((code == 404).then_some(result))
    }).await?;
    Ok(())
}

#[tokio::test]
async fn ccm_finalizes_a_load_balancer_through_service_status() -> Result<()> {
    const SERVICES: &str = "/api/v1/namespaces/default/services";
    const FINALIZER: &str = "service.kubernetes.io/load-balancer-cleanup";
    let addr = start().await?;
    let (code, service) = post(&addr, SERVICES, json!({
        "metadata": {"name": "front"},
        "spec": {"type": "LoadBalancer", "ports": [{"port": 80}]},
    })).await?;
    assert_eq!(code, 201, "{service}");
    let invalid = r#"{"metadata":{"finalizers":["Bad.Prefix/name"]}}"#;
    let path = format!("{SERVICES}/front");
    for sub in ["", "/status"] {
        let dry_run_path = format!("{path}{sub}?dryRun=All");
        let (code, denied) = call(&addr, "PATCH", &dry_run_path, "application/merge-patch+json", invalid).await?;
        assert_eq!(code, 422, "{denied}");
        assert_eq!(denied["details"]["causes"][0]["field"], "metadata.finalizers");
    }
    assert_eq!(get(&addr, &path).await?.1, service);
    let patch = |body: Value| {
        let addr = &addr;
        async move {
            call(addr, "PATCH", "/api/v1/namespaces/default/services/front/status",
                "application/strategic-merge-patch+json", &body.to_string()).await
        }
    };
    let (code, protected) = patch(json!({
        "metadata": {"finalizers": [FINALIZER]}, "spec": {"type": "ClusterIP"},
    })).await?;
    assert_eq!(code, 200, "{protected}");
    assert_eq!(protected["spec"], service["spec"]);
    assert_eq!(protected["metadata"]["finalizers"], json!([FINALIZER]));

    let (code, marked) = call(&addr, "DELETE", &path, "application/json", "").await?;
    assert_eq!(code, 200, "{marked}");
    let (code, held) = get(&addr, &path).await?;
    assert_eq!(code, 200, "{held}");
    assert!(held["metadata"]["deletionTimestamp"].is_string());
    let (code, denied) = patch(json!({"metadata": {"finalizers": ["example.net/too-late"]}})).await?;
    assert_eq!(code, 422, "{denied}");
    let (code, finalized) = patch(json!({"metadata": {"$deleteFromPrimitiveList/finalizers": [FINALIZER]}})).await?;
    assert_eq!(code, 200, "{finalized}");
    assert_eq!(finalized["metadata"]["finalizers"], json!([]));
    assert_eq!(get(&addr, &path).await?.0, 404);
    Ok(())
}

#[tokio::test]
async fn load_balancer_class_follows_service_type_transitions() -> Result<()> {
    let addr = start().await?;
    let base = "/api/v1/namespaces/default/services";
    let create = |kind, class: Value| json!({"metadata": {"name": "front"}, "spec": {
        "type": kind, "loadBalancerClass": class, "ports": [{"port": 80}]
    }});
    for (kind, class) in [("ClusterIP", json!("example.net/front")), ("LoadBalancer", json!("")), ("LoadBalancer", json!("Bad.Prefix/front")), ("LoadBalancer", json!(42))] {
        let (code, result) = post(&addr, base, create(kind, class)).await?;
        assert_eq!(code, 422, "{result}");
        assert_eq!(result["details"]["causes"][0]["field"], "spec.loadBalancerClass");
    }
    let (code, svc) = post(&addr, base, create("LoadBalancer", Value::Null)).await?;
    assert_eq!(code, 201, "{svc}");
    assert!(svc["spec"].get("loadBalancerClass").is_none());
    let class = "example.net/Front_1";
    let (code, result) = patch_service(&addr, "front", "", json!({"spec": {"loadBalancerClass": class}})).await?;
    assert_eq!(code, 422, "{result}");
    assert_eq!(patch_service(&addr, "front", "", json!({"spec": {"type": "ClusterIP"}})).await?.0, 200);
    let (code, svc) = patch_service(&addr, "front", "", json!({"spec": {"type": "LoadBalancer", "loadBalancerClass": class}})).await?;
    assert_eq!(code, 200, "{svc}");
    assert_eq!(svc["spec"]["loadBalancerClass"], class);
    for new_class in [Value::Null, json!("other"), json!("")] {
        let (code, result) = patch_service(&addr, "front", "", json!({"spec": {"loadBalancerClass": new_class}})).await?;
        assert_eq!(code, 422, "{result}");
        assert_eq!(result["details"]["causes"][0]["field"], "spec.loadBalancerClass");
    }
    let status = json!({"loadBalancer": {"ingress": [{"hostname": "front.example.net"}]}});
    assert_eq!(patch_service(&addr, "front", "/status", json!({"status": status})).await?.0, 200);
    let (code, result) = patch_service(&addr, "front", "", json!({"spec": {"type": "NodePort", "loadBalancerClass": "other"}})).await?;
    assert_eq!(code, 422, "{result}");
    let (code, svc) = patch_service(&addr, "front", "", json!({"spec": {"type": "NodePort"}})).await?;
    assert_eq!(code, 200, "{svc}");
    assert!(svc["spec"].get("loadBalancerClass").is_none());
    assert_eq!(svc["status"]["loadBalancer"], json!({}));
    Ok(())
}

#[tokio::test]
async fn external_load_balancer_node_ports_and_health_checks_allocate_independently() -> Result<()> {
    let addr = start().await?;
    let base = "/api/v1/namespaces/default/services";
    let manifest = json!({"metadata": {"name": "external"}, "spec": {
        "type": "LoadBalancer", "loadBalancerClass": "example.net/front", "externalTrafficPolicy": "Local",
        "allocateLoadBalancerNodePorts": false, "ports": [{"port": 80}]
    }});
    let (code, external) = post(&addr, base, manifest.clone()).await?;
    assert_eq!(code, 201, "{external}");
    assert!(external["spec"]["ports"][0].get("nodePort").is_none());
    let health = external["spec"]["healthCheckNodePort"].as_i64().context("missing health check port")?;
    let (code, replaced) = call(
        &addr,
        "PUT",
        &format!("{base}/external"),
        "application/json",
        &manifest.to_string(),
    )
    .await?;
    assert_eq!(code, 200, "{replaced}");
    assert_eq!(replaced["spec"]["healthCheckNodePort"], health);
    let node_port = |name, np| json!({"metadata": {"name": name}, "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": np}]}});
    let (code, result) = post(&addr, base, node_port("collision", health)).await?;
    assert_eq!(code, 422, "{result}");
    let (code, with_node_port) = patch_service(&addr, "external", "", json!({"spec": {"ports": [{"port": 80, "nodePort": 32080}]}})).await?;
    assert_eq!(code, 200, "{with_node_port}");
    assert_eq!(with_node_port["spec"]["ports"][0]["nodePort"], 32080);
    assert_eq!(with_node_port["spec"]["healthCheckNodePort"], health);
    let (code, result) = patch_service(&addr, "external", "", json!({"spec": {"healthCheckNodePort": 32081}})).await?;
    assert_eq!(code, 422, "{result}");
    let (code, cluster) = patch_service(&addr, "external", "", json!({"spec": {"externalTrafficPolicy": "Cluster", "ports": [{"port": 80}]}})).await?;
    assert_eq!(code, 200, "{cluster}");
    assert!(cluster["spec"].get("healthCheckNodePort").is_none());
    assert!(cluster["spec"]["ports"][0].get("nodePort").is_none());
    assert_eq!(post(&addr, base, node_port("reused", health)).await?.0, 201);
    assert_eq!(post(&addr, base, node_port("reused-data-port", 32080)).await?.0, 201);
    Ok(())
}

#[tokio::test]
async fn named_node_ports_survive_replacement_and_mixed_protocols_share_one() -> Result<()> {
    let addr = start().await?;
    let base = "/api/v1/namespaces/default/services";
    let web = format!("{base}/web");
    let replace = |body: Value| {
        let addr = addr.clone();
        let web = web.clone();
        async move { call(&addr, "PUT", &web, "application/json", &body.to_string()).await }
    };
    let created = json!({"metadata": {"name": "web"}, "spec": {"type": "NodePort", "ports": [
        {"name": "http", "port": 80, "protocol": "TCP"}
    ]}});
    let (code, svc) = post(&addr, base, created).await?;
    assert_eq!(code, 201, "{svc}");
    let node_port = svc["spec"]["ports"][0]["nodePort"].as_i64().context("allocated nodePort")?;
    let put = |port, protocol, name| json!({"metadata": {"name": "web"}, "spec": {"type": "NodePort", "ports": [
        {"name": name, "port": port, "protocol": protocol}
    ]}});
    let (code, renamed_port) = replace(put(81, "TCP", "http")).await?;
    assert_eq!(code, 200, "{renamed_port}");
    assert_eq!(renamed_port["spec"]["ports"][0]["nodePort"], node_port);
    let (code, renamed_protocol) = replace(put(81, "UDP", "http")).await?;
    assert_eq!(code, 200, "{renamed_protocol}");
    assert_eq!(renamed_protocol["spec"]["ports"][0]["nodePort"], node_port);
    let (code, renamed) = replace(put(81, "UDP", "https")).await?;
    assert_eq!(code, 200, "{renamed}");
    assert_ne!(renamed["spec"]["ports"][0]["nodePort"], node_port);

    let mixed = json!({"metadata": {"name": "dns"}, "spec": {"type": "NodePort", "ports": [
        {"name": "dns-tcp", "port": 53, "protocol": "TCP"},
        {"name": "dns-udp", "port": 53, "protocol": "UDP"}
    ]}});
    let (code, dns) = post(&addr, base, mixed).await?;
    assert_eq!(code, 201, "{dns}");
    let shared = dns["spec"]["ports"][0]["nodePort"].as_i64().context("tcp nodePort")?;
    assert_eq!(dns["spec"]["ports"][1]["nodePort"], shared);
    assert_ne!(shared, renamed["spec"]["ports"][0]["nodePort"]);
    let moved = json!({"metadata": {"name": "dns"}, "spec": {"type": "NodePort", "ports": [
        {"name": "dns-tcp", "port": 54, "protocol": "TCP"},
        {"name": "dns-udp", "port": 53, "protocol": "UDP"}
    ]}});
    let (code, kept) = call(&addr, "PUT", &format!("{base}/dns"), "application/json", &moved.to_string()).await?;
    assert_eq!(code, 200, "{kept}");
    assert_eq!(kept["spec"]["ports"][0]["nodePort"], shared);
    assert_eq!(kept["spec"]["ports"][1]["nodePort"], shared);
    let hinted = json!({"metadata": {"name": "hinted"}, "spec": {"type": "NodePort", "ports": [
        {"name": "dns-udp", "port": 53, "protocol": "UDP"},
        {"name": "dns-tcp", "port": 53, "protocol": "TCP", "nodePort": 30153}
    ]}});
    let (code, hinted) = post(&addr, base, hinted).await?;
    assert_eq!(code, 201, "{hinted}");
    assert_eq!(hinted["spec"]["ports"][0]["nodePort"], 30153);
    assert_eq!(hinted["spec"]["ports"][1]["nodePort"], 30153);
    let split = json!({"metadata": {"name": "split"}, "spec": {"type": "NodePort", "ports": [
        {"name": "http", "port": 80, "protocol": "TCP"},
        {"name": "https", "port": 443, "protocol": "TCP"}
    ]}});
    let (code, split) = post(&addr, base, split).await?;
    assert_eq!(code, 201, "{split}");
    assert_ne!(split["spec"]["ports"][0]["nodePort"], split["spec"]["ports"][1]["nodePort"]);
    Ok(())
}

/// An API server with the built-in observability store and the aggregator's
/// availability loop, and the store to feed node samples into.
async fn start_with_metrics() -> Result<(String, Arc<litek8s::obs::server::Obs>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    let config = litek8s::obs::server::ObsConfig {
        tiers: litek8s::obs::tsdb::parse_tiers("1s:1h,10s:1d")?,
        interval: Duration::from_secs(1),
        ..Default::default()
    };
    let obs = litek8s::obs::server::start(&state, config)?;
    tokio::spawn(litek8s::kube::aggregator::run(state.clone()));
    tokio::spawn(serve_listener(state, listener));
    Ok((addr, obs))
}

/// Two samples a node agent would have sent, one interval apart: n1 at
/// 2 busy cores and 3 GiB used, pods web (default) and db (data).
fn feed_node_samples(obs: &litek8s::obs::server::Obs) -> Result<()> {
    let l = |pairs: &[(&str, &str)]| -> Vec<(String, String)> { pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    let now = litek8s::obs::tsdb::now_ms();
    for (i, t) in [now - 1000, now].into_iter().enumerate() {
        let i = i as f64;
        let c = |name: &str, ns: &str, pod: &str| l(&[("__name__", name), ("node", "n1"), ("namespace", ns), ("pod", pod), ("container", "app")]);
        let cpu = |mode: &str| l(&[("__name__", "node_cpu_seconds_total"), ("node", "n1"), ("mode", mode)]);
        obs.db.append(
            "node/n1",
            t,
            vec![
                (cpu("user"), 100.0 + i * 1.5),
                (cpu("system"), 50.0 + i * 0.5),
                (cpu("idle"), 900.0 + i * 2.0),
                (l(&[("__name__", "node_memory_MemTotal_bytes"), ("node", "n1")]), 4.0 * (1u64 << 30) as f64),
                (l(&[("__name__", "node_memory_MemAvailable_bytes"), ("node", "n1")]), (1u64 << 30) as f64),
                (c("container_cpu_usage_seconds_total", "default", "web"), 10.0 + i * 0.25),
                (c("container_memory_working_set_bytes", "default", "web"), (64u64 << 20) as f64),
                (c("container_cpu_usage_seconds_total", "data", "db"), 20.0 + i * 0.5),
                (c("container_memory_working_set_bytes", "data", "db"), (128u64 << 20) as f64),
            ],
        )?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn metrics_api_serves_node_and_pod_metrics_from_the_store() -> Result<()> {
    let (addr, obs) = start_with_metrics().await?;
    let node = json!({"apiVersion": "v1", "kind": "Node", "metadata": {"name": "n1", "labels": {"role": "edge"}}});
    assert_eq!(post(&addr, "/api/v1/nodes", node).await?.0, 201);
    assert_eq!(post(&addr, "/api/v1/namespaces", json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": "data"}})).await?.0, 201);
    for (ns, name, app) in [("default", "web", "web"), ("data", "db", "db"), ("default", "idle", "idle")] {
        let pod = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "namespace": ns, "labels": {"app": app}},
            "spec": {"containers": [{"name": "app", "image": "nginx"}]}});
        assert_eq!(post(&addr, &format!("/api/v1/namespaces/{ns}/pods"), pod).await?.0, 201);
    }

    // Discovery, plain and aggregated, as kubectl top checks it.
    let (_, groups) = get(&addr, "/apis").await?;
    let group = groups["groups"].as_array().unwrap().iter().find(|g| g["name"] == "metrics.k8s.io").cloned().context("no metrics.k8s.io group")?;
    assert_eq!(group["preferredVersion"]["version"], "v1beta1");
    let (_, list) = get(&addr, "/apis/metrics.k8s.io/v1beta1").await?;
    let resources = list["resources"].as_array().unwrap();
    let nodes = resources.iter().find(|r| r["name"] == "nodes").context("no nodes")?;
    assert_eq!((nodes["kind"].as_str(), nodes["namespaced"].as_bool(), &nodes["verbs"]), (Some("NodeMetrics"), Some(false), &json!(["get", "list"])));
    assert!(resources.iter().any(|r| r["name"] == "pods" && r["kind"] == "PodMetrics" && r["namespaced"] == true));
    let (_, v2) = call_accept(&addr, "GET", "/apis", "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList", "", "").await?;
    assert!(v2["items"].as_array().unwrap().iter().any(|g| g["metadata"]["name"] == "metrics.k8s.io"), "{v2}");
    // A built-in group: no APIService object (so metrics-server's Helm
    // chart can create its own).
    let (code, _) = get(&addr, "/apis/apiregistration.k8s.io/v1/apiservices/v1beta1.metrics.k8s.io").await?;
    assert_eq!(code, 404);

    // Nothing sampled yet: empty lists, not errors.
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/nodes").await?;
    assert_eq!((code, v["kind"].as_str(), v["items"].as_array().map(Vec::len)), (200, Some("NodeMetricsList"), Some(0)));

    feed_node_samples(&obs)?;
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/nodes").await?;
    assert_eq!(code, 200, "{v}");
    let n1 = &v["items"][0];
    assert_eq!((n1["kind"].as_str(), n1["metadata"]["name"].as_str(), n1["metadata"]["labels"]["role"].as_str()), (Some("NodeMetrics"), Some("n1"), Some("edge")));
    assert_eq!((n1["usage"]["cpu"].as_str(), n1["usage"]["memory"].as_str(), n1["window"].as_str()), (Some("2000000000n"), Some("3145728Ki"), Some("1s")));
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/nodes/n1").await?;
    assert_eq!((code, v["usage"]["cpu"].as_str()), (200, Some("2000000000n")));
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/nodes/n2").await?;
    assert_eq!((code, v["reason"].as_str(), v["message"].as_str()), (404, Some("NotFound"), Some("nodemetrics.metrics.k8s.io \"n2\" not found")));

    // Pods: all namespaces, one namespace, by label, by field, one by name.
    let names = |v: &Value| -> Vec<String> { v["items"].as_array().unwrap().iter().map(|i| format!("{}/{}", i["metadata"]["namespace"].as_str().unwrap(), i["metadata"]["name"].as_str().unwrap())).collect() };
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/pods").await?;
    assert_eq!((code, v["kind"].as_str()), (200, Some("PodMetricsList")));
    assert_eq!(names(&v), ["data/db", "default/web"], "a pod without samples (idle) is left out");
    let (_, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/namespaces/default/pods").await?;
    assert_eq!(names(&v), ["default/web"]);
    let web = &v["items"][0];
    assert_eq!(web["containers"], json!([{"name": "app", "usage": {"cpu": "250000000n", "memory": "65536Ki"}}]));
    assert_eq!((web["metadata"]["labels"]["app"].as_str(), web["window"].as_str()), (Some("web"), Some("1s")));
    let (_, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/pods?labelSelector=app%3Ddb").await?;
    assert_eq!(names(&v), ["data/db"]);
    let (_, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/pods?fieldSelector=metadata.namespace%3Ddefault").await?;
    assert_eq!(names(&v), ["default/web"]);
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/namespaces/data/pods/db").await?;
    assert_eq!((code, v["containers"][0]["usage"]["cpu"].as_str()), (200, Some("500000000n")));
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/namespaces/default/pods/idle").await?;
    assert_eq!((code, v["message"].as_str()), (404, Some("podmetrics.metrics.k8s.io \"default/idle\" not found")));
    // kubectl get pods.metrics.k8s.io: a server-side table.
    let (_, t) = call_accept(&addr, "GET", "/apis/metrics.k8s.io/v1beta1/namespaces/default/pods", "application/json;as=Table;v=v1;g=meta.k8s.io,application/json", "", "").await?;
    assert_eq!((t["kind"].as_str(), &t["rows"][0]["cells"]), (Some("Table"), &json!(["web", "250000000n", "65536Ki", "1s"])));
    // Read-only, no watch.
    let (code, _) = call(&addr, "DELETE", "/apis/metrics.k8s.io/v1beta1/nodes/n1", "application/json", "").await?;
    assert_eq!(code, 405);

    // metrics-server's APIService takes the group over: requests go to its
    // Service (missing here: unavailable, out of discovery).
    let takeover = json!({"apiVersion": "apiregistration.k8s.io/v1", "kind": "APIService", "metadata": {"name": "v1beta1.metrics.k8s.io"},
        "spec": {"group": "metrics.k8s.io", "version": "v1beta1", "service": {"name": "metrics-server", "namespace": "kube-system"},
                 "insecureSkipTLSVerify": true, "groupPriorityMinimum": 100, "versionPriority": 100}});
    assert_eq!(post(&addr, "/apis/apiregistration.k8s.io/v1/apiservices", takeover).await?.0, 201);
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/nodes").await?;
    assert_eq!((code, v["reason"].as_str()), (503, Some("ServiceUnavailable")), "{v}");
    eventually("metrics.k8s.io out of discovery", || async {
        let (code, _) = get(&addr, "/apis/metrics.k8s.io/v1beta1").await?;
        Ok((code == 404).then_some(Value::Null))
    })
    .await?;
    let (_, api) = get(&addr, "/apis/apiregistration.k8s.io/v1/apiservices/v1beta1.metrics.k8s.io").await?;
    assert_eq!((api["status"]["conditions"][0]["status"].as_str(), api["status"]["conditions"][0]["reason"].as_str()), (Some("False"), Some("ServiceNotFound")));
    // metrics-server uninstalled: the store answers again.
    let (code, _) = call(&addr, "DELETE", "/apis/apiregistration.k8s.io/v1/apiservices/v1beta1.metrics.k8s.io", "application/json", "").await?;
    assert_eq!(code, 200);
    eventually("metrics.k8s.io served again", || async {
        let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1").await?;
        Ok((code == 200).then_some(v))
    })
    .await?;
    feed_node_samples(&obs)?;
    let (code, v) = get(&addr, "/apis/metrics.k8s.io/v1beta1/nodes/n1").await?;
    assert_eq!((code, v["kind"].as_str()), (200, Some("NodeMetrics")), "{v}");
    Ok(())
}

// ---------------------------------------------------------------------------
// Authentication and RBAC

/// A server in `mode`; the join token is an administrator's credential.
async fn start_authorized(mode: litek8s::kube::rbac::Mode) -> Result<(String, String, Arc<ApiState>)> {
    start_with_token_auth(mode, &TokenAuthConfig::default()).await
}

async fn start_with_token_auth(mode: litek8s::kube::rbac::Mode, config: &TokenAuthConfig) -> Result<(String, String, Arc<ApiState>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let mut state = ApiState::open(None, addr.clone(), false)?;
    state.set_authorization_mode(mode);
    state.configure_token_auth(config)?;
    let state = Arc::new(state);
    let token = state.join_token();
    tokio::spawn(serve_listener(state.clone(), listener));
    Ok((addr, token, state))
}

/// One request with extra headers; (status, JSON body).
async fn call_as(addr: &str, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> Result<(u16, Value)> {
    call_as_io(TcpStream::connect(addr).await?, addr, method, path, headers, body).await
}

async fn call_as_io(
    mut stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Result<(u16, Value)> {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let accept = if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("accept")) { "" } else { "Accept: application/json\r\n" };
    let content_type = if method == "PATCH" { "application/strategic-merge-patch+json" } else { "application/json" };
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{accept}Content-Type: {content_type}\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&body);
    stream.write_all(request.as_bytes()).await?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").context("malformed response")?;
    let status: u16 = head.split(' ').nth(1).context("no status")?.parse()?;
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunk(body) } else { body.to_string() };
    Ok((status, serde_json::from_str(&body).unwrap_or(Value::String(body))))
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn sa_token(addr: &str, admin: &str, ns: &str, sa: &str, audiences: &[&str]) -> Result<String> {
    let auth = bearer(admin);
    let h = [("Authorization", auth.as_str())];
    let (code, _) = call_as(addr, "POST", &format!("/api/v1/namespaces/{ns}/serviceaccounts"), &h, Some(json!({"metadata": {"name": sa}}))).await?;
    assert!(code == 201 || code == 409, "{code}");
    let spec = if audiences.is_empty() { json!({}) } else { json!({"audiences": audiences}) };
    let (code, tr) = call_as(addr, "POST", &format!("/api/v1/namespaces/{ns}/serviceaccounts/{sa}/token"), &h, Some(json!({"spec": spec}))).await?;
    assert_eq!(code, 201, "{tr}");
    Ok(tr["status"]["token"].as_str().context("no token")?.to_string())
}

#[tokio::test]
async fn agent_tokens_join_nodes_but_are_no_admin_credential() -> Result<()> {
    let (addr, admin, state) = start_authorized(litek8s::kube::rbac::Mode::Rbac).await?;
    let agent = bearer(&state.agent_token());
    let password = "0123456789abcdef0123";
    // Alone, the agent token reads nothing.
    assert_eq!(call_as(&addr, "GET", "/api/v1/secrets", &[("Authorization", agent.as_str())], None).await?.0, 401);
    let mut roots = rustls::RootCertStore::empty();
    use rustls::pki_types::pem::PemObject;
    let (_, ca) = get(&addr, "/cacerts").await?;
    roots.add(rustls::pki_types::CertificateDer::from_pem_slice(ca.as_str().context("no CA")?.as_bytes())?)?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?.with_root_certificates(roots).with_no_client_auth(),
    ));
    let connect = || async {
        Ok::<_, anyhow::Error>(tls.connect("kubernetes.default.svc".try_into()?, TcpStream::connect(&addr).await?).await?)
    };
    // It joins a node.
    let join = [("Authorization", agent.as_str()), ("x-litek8s-node-password", password)];
    let (code, joined) = call_as_io(connect().await?, &addr, "POST", "/apis/agent.litek8s.dev/v1/join", &join, Some(json!({"node": "n1"}))).await?;
    assert_eq!(code, 200, "{joined}");
    assert!(joined["podCidr"].as_str().is_some_and(|c| c.ends_with("/24")), "{joined}");
    // Joined (the join registers its Node), the node is system:node:n1: it
    // reads Nodes, not Secrets.
    let admin_h = bearer(&admin);
    let node = [("Authorization", agent.as_str()), ("x-litek8s-node-password", password), ("x-litek8s-node", "n1")];
    let (code, n1) = call_as(&addr, "GET", "/api/v1/nodes/n1", &node, None).await?;
    assert_eq!((code, n1["metadata"]["name"].as_str()), (200, Some("n1")), "{n1}");
    let (code, denied) = call_as(&addr, "GET", "/api/v1/namespaces/kube-system/secrets", &node, None).await?;
    assert_eq!(code, 403, "{denied}");
    assert!(denied["message"].as_str().is_some_and(|m| m.contains("system:node:n1")), "{denied}");
    let wrong = [("Authorization", agent.as_str()), ("x-litek8s-node-password", "another-password-0000"), ("x-litek8s-node", "n1")];
    assert_eq!(call_as(&addr, "GET", "/api/v1/nodes/n1", &wrong, None).await?.0, 401);
    // Another machine with the agent token cannot take the node's name.
    let other = [("Authorization", agent.as_str()), ("x-litek8s-node-password", "another-password-0000")];
    assert_eq!(call_as_io(connect().await?, &addr, "POST", "/apis/agent.litek8s.dev/v1/join", &other, Some(json!({"node": "n1"}))).await?.0, 403);
    // The join token keeps working for everything.
    assert_eq!(call_as(&addr, "GET", "/api/v1/secrets", &[("Authorization", admin_h.as_str())], None).await?.0, 200);
    Ok(())
}

#[tokio::test]
async fn rbac_authenticates_and_authorizes_requests() -> Result<()> {
    let (addr, admin, _state) = start_authorized(litek8s::kube::rbac::Mode::Rbac).await?;
    let admin_h = bearer(&admin);
    let admin_h = [("Authorization", admin_h.as_str())];
    // Anonymous: the public paths only.
    for path in ["/version", "/healthz", "/readyz", "/openid/v1/jwks", "/.well-known/openid-configuration"] {
        assert_eq!(get(&addr, path).await?.0, 200, "{path}");
    }
    for path in ["/api/v1/namespaces/default/secrets", "/api", "/metrics", "/litek8s/v1/memory"] {
        assert_eq!(get(&addr, path).await?.0, 401, "{path}");
    }
    assert_eq!(call_as(&addr, "GET", "/api/v1/secrets", &[("Authorization", "Bearer litek8s-no-client-auth")], None).await?.0, 401);
    assert_eq!(call_as(&addr, "GET", "/api/v1/secrets", &admin_h, None).await?.0, 200);
    // The identity HA servers forward is only trusted with the cluster secret.
    let forged = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, br#"{"username":"x","groups":["system:masters"]}"#);
    let spoof = [("x-litek8s-forwarded-user", forged.as_str()), ("x-litek8s-forwarded-auth", "guess")];
    assert_eq!(call_as(&addr, "GET", "/api/v1/secrets", &spoof, None).await?.0, 401);

    // A service account: discovery and self reviews, nothing else.
    let token = sa_token(&addr, &admin, "default", "ci", &[]).await?;
    let ci = bearer(&token);
    let ci = [("Authorization", ci.as_str())];
    assert_eq!(call_as(&addr, "GET", "/api", &ci, None).await?.0, 200);
    assert_eq!(call_as(&addr, "GET", "/apis/apps/v1", &ci, None).await?.0, 200);
    let (code, denied) = call_as(&addr, "GET", "/api/v1/namespaces/default/pods", &ci, None).await?;
    assert_eq!(code, 403);
    assert_eq!(
        denied["message"],
        "pods is forbidden: User \"system:serviceaccount:default:ci\" cannot list resource \"pods\" in API group \"\" in the namespace \"default\""
    );
    assert_eq!(denied["details"]["kind"], "pods");
    let (code, me) = call_as(&addr, "POST", "/apis/authentication.k8s.io/v1/selfsubjectreviews", &ci, Some(json!({}))).await?;
    assert_eq!(code, 201, "{me}");
    assert_eq!(me["status"]["userInfo"]["username"], "system:serviceaccount:default:ci");
    assert!(me["status"]["userInfo"]["groups"].as_array().unwrap().contains(&json!("system:serviceaccounts:default")));

    // Granted through a Role and RoleBinding.
    let role = json!({"metadata": {"name": "pods"}, "rules": [
        {"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list", "watch"]},
        {"apiGroups": [""], "resources": ["pods/exec"], "verbs": ["create"]},
        {"apiGroups": ["rbac.authorization.k8s.io"], "resources": ["roles", "rolebindings"], "verbs": ["create"]},
    ]});
    assert_eq!(call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/default/roles", &admin_h, Some(role)).await?.0, 201);
    let binding = json!({"metadata": {"name": "ci-pods"}, "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "pods"}, "subjects": [{"kind": "ServiceAccount", "name": "ci", "namespace": "default"}]});
    assert_eq!(call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/default/rolebindings", &admin_h, Some(binding)).await?.0, 201);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/pods", &ci, None).await?.0, 200);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/pods?watch=true&timeoutSeconds=1", &ci, None).await?.0, 200);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/kube-system/pods", &ci, None).await?.0, 403);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/secrets", &ci, None).await?.0, 403);
    assert_eq!(call_as(&addr, "DELETE", "/api/v1/namespaces/default/pods/x", &ci, None).await?.0, 403);

    // kubectl auth can-i
    let can = |verb: &str, resource: &str, sub: &str| json!({"spec": {"resourceAttributes": {"namespace": "default", "verb": verb, "resource": resource, "subresource": sub}}});
    let (_, r) = call_as(&addr, "POST", "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", &ci, Some(can("create", "pods", "exec"))).await?;
    assert_eq!(r["status"]["allowed"], true, "{r}");
    let (_, r) = call_as(&addr, "POST", "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", &ci, Some(can("get", "secrets", ""))).await?;
    assert_eq!(r["status"]["allowed"], false, "{r}");
    let (_, r) = call_as(&addr, "POST", "/apis/authorization.k8s.io/v1/selfsubjectrulesreviews", &ci, Some(json!({"spec": {"namespace": "default"}}))).await?;
    assert!(r["status"]["resourceRules"].as_array().unwrap().iter().any(|rule| rule["resources"] == json!(["pods/exec"])), "{r}");
    // SubjectAccessReview needs system:auth-delegator (the admin has it).
    let sar = json!({"spec": {"user": "system:serviceaccount:default:ci", "groups": ["system:serviceaccounts"], "resourceAttributes": {"namespace": "default", "verb": "list", "resource": "pods"}}});
    assert_eq!(call_as(&addr, "POST", "/apis/authorization.k8s.io/v1/subjectaccessreviews", &ci, Some(sar.clone())).await?.0, 403);
    let (_, r) = call_as(&addr, "POST", "/apis/authorization.k8s.io/v1/subjectaccessreviews", &admin_h, Some(sar)).await?;
    assert_eq!(r["status"]["allowed"], true, "{r}");

    // Escalation: a role or binding may only grant what its author holds.
    let wider = json!({"metadata": {"name": "secrets"}, "rules": [{"apiGroups": [""], "resources": ["secrets"], "verbs": ["get"]}]});
    let (code, e) = call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/default/roles", &ci, Some(wider)).await?;
    assert_eq!(code, 403, "{e}");
    assert!(e["message"].as_str().unwrap().contains("not currently held"), "{e}");
    let narrower = json!({"metadata": {"name": "read-pods"}, "rules": [{"apiGroups": [""], "resources": ["pods"], "verbs": ["get"]}]});
    assert_eq!(call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/default/roles", &ci, Some(narrower)).await?.0, 201);
    let to_admin = json!({"metadata": {"name": "root"}, "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": "cluster-admin"}, "subjects": [{"kind": "ServiceAccount", "name": "ci"}]});
    assert_eq!(call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/default/rolebindings", &ci, Some(to_admin)).await?.0, 403);

    // Impersonation needs the impersonate verb.
    let imp = [("Authorization", admin_h[0].1), ("Impersonate-User", "system:serviceaccount:default:ci")];
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/secrets", &imp, None).await?.0, 403);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/pods", &imp, None).await?.0, 200);
    let imp = [("Authorization", ci[0].1), ("Impersonate-User", "admin"), ("Impersonate-Group", "system:masters")];
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/secrets", &imp, None).await?.0, 403);

    // Tokens for other audiences, or of a deleted account, are rejected.
    let vault = sa_token(&addr, &admin, "default", "ci", &["vault"]).await?;
    assert_eq!(call_as(&addr, "GET", "/api", &[("Authorization", bearer(&vault).as_str())], None).await?.0, 401);
    assert_eq!(call_as(&addr, "DELETE", "/api/v1/namespaces/default/serviceaccounts/ci", &admin_h, None).await?.0, 200);
    assert_eq!(call_as(&addr, "GET", "/api", &ci, None).await?.0, 401);
    Ok(())
}

#[tokio::test]
async fn rbac_audit_logs_but_allows() -> Result<()> {
    let (addr, admin, _state) = start_authorized(litek8s::kube::rbac::Mode::RbacAudit).await?;
    assert_eq!(get(&addr, "/api/v1/namespaces/default/secrets").await?.0, 200);
    let token = sa_token(&addr, &admin, "default", "app", &[]).await?;
    assert_eq!(call_as(&addr, "GET", "/api/v1/secrets", &[("Authorization", bearer(&token).as_str())], None).await?.0, 200);
    // Reviews still answer what RBAC decides.
    let ssar = json!({"spec": {"resourceAttributes": {"namespace": "default", "verb": "get", "resource": "secrets"}}});
    let (_, r) = call_as(&addr, "POST", "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", &[("Authorization", bearer(&token).as_str())], Some(ssar)).await?;
    assert_eq!(r["status"]["allowed"], false, "{r}");
    Ok(())
}

#[tokio::test]
async fn token_review_uses_api_audiences_by_default() -> Result<()> {
    let config = TokenAuthConfig { kubernetes_authentication: true, ..Default::default() };
    let (addr, admin, _) = start_with_token_auth(litek8s::kube::rbac::Mode::Rbac, &config).await?;
    let account_token = sa_token(&addr, &admin, "default", "reviewed", &["vault", "backup"]).await?;
    let admin = bearer(&admin);
    let admin_headers = [("Authorization", admin.as_str())];
    let path = "/apis/authentication.k8s.io/v1/tokenreviews";
    let account_auth = bearer(&account_token);
    let (code, _) = call_as(&addr, "POST", path, &admin_headers, Some(json!({"spec": {}}))).await?;
    assert_eq!(code, 400);
    let (code, review) = call_as(&addr, "POST", path, &admin_headers, Some(json!({"spec": {"token": account_token}}))).await?;
    assert_eq!(code, 201, "{review}");
    assert!(review["status"]["error"].is_string(), "{review}");
    assert_ne!(review["status"]["authenticated"], true, "{review}");
    let (code, review) = call_as(&addr, "POST", path, &admin_headers, Some(json!({"spec": {"token": account_token, "audiences": ["other", "backup"]}}))).await?;
    assert_eq!(code, 201, "{review}");
    assert_eq!(review["status"]["audiences"], json!(["backup"]), "{review}");
    assert_eq!(review["status"]["user"]["username"], "system:serviceaccount:default:reviewed");
    assert_eq!(call_as(&addr, "GET", "/api", &[("Authorization", &account_auth)], None).await?.0, 401);
    assert_eq!(call_as(&addr, "GET", "/version", &[("Authorization", "Bearer unknown")], None).await?.0, 401);
    Ok(())
}

#[tokio::test]
async fn service_account_token_binding_is_validated_at_issuance_and_use() -> Result<()> {
    let config = TokenAuthConfig { kubernetes_authentication: true, ..Default::default() };
    let (addr, admin, _) = start_with_token_auth(litek8s::kube::rbac::Mode::Rbac, &config).await?;
    let admin = bearer(&admin);
    let headers = [("Authorization", admin.as_str())];
    let token_path = "/api/v1/namespaces/default/serviceaccounts/default/token";
    let send = |method, path, body| call_as(&addr, method, path, &headers, Some(body));
    let (code, error) = send("POST", token_path, json!({"spec": {"expirationSeconds": 599}})).await?;
    assert_eq!(code, 422, "{error}");
    let (code, error) = send("POST", token_path, json!({"metadata": {"namespace": "other"}})).await?;
    assert_eq!(code, 400, "{error}");
    let (code, error) = send("POST", token_path, json!({"metadata": {"name": "other"}})).await?;
    assert_eq!(code, 422, "{error}");
    let (code, error) = send("POST", token_path, json!({"spec": {"boundObjectRef": {"apiVersion": "v1", "kind": "ConfigMap", "name": "bound"}}})).await?;
    assert_eq!(code, 400, "{error}");

    let pods_path = "/api/v1/namespaces/default/pods";
    let accounts_path = "/api/v1/namespaces/default/serviceaccounts";
    assert_eq!(send("POST", accounts_path, json!({"metadata": {"name": "other"}})).await?.0, 201);
    let (code, pod) = send("POST", pods_path, json!({"metadata": {"name": "bound-pod"}, "spec": {"serviceAccountName": "other", "containers": [{"name": "main", "image": "busybox"}]}})).await?;
    assert_eq!(code, 201, "{pod}");
    let (code, error) = send("POST", token_path, json!({"spec": {"boundObjectRef": {"kind": "Pod", "apiVersion": "v1", "name": "bound-pod", "uid": pod["metadata"]["uid"]}}})).await?;
    assert_eq!(code, 400, "{error}");

    for (collection, kind) in [("/api/v1/namespaces/default/secrets", "Secret"), ("/api/v1/nodes", "Node")] {
        let object_path = format!("{collection}/bound");
        let (code, object) = call_as(&addr, "POST", collection, &headers, Some(json!({"metadata": {"name": "bound"}}))).await?;
        assert_eq!(code, 201, "{object}");
        let (code, error) = send("POST", token_path, json!({"spec": {"boundObjectRef": {"kind": kind, "name": "bound", "uid": "stale"}}})).await?;
        assert_eq!(code, 409, "{error}");
        let (code, token) = send("POST", token_path, json!({"spec": {"boundObjectRef": {"kind": kind, "apiVersion": "v1", "name": "bound", "uid": object["metadata"]["uid"]}}})).await?;
        assert_eq!(code, 201, "{token}");
        let token = token["status"]["token"].as_str().context("missing token")?;
        let bearer = bearer(token);
        let token_headers = [("Authorization", bearer.as_str())];
        assert_eq!(call_as(&addr, "GET", "/api", &token_headers, None).await?.0, 200);
        assert_eq!(call_as(&addr, "DELETE", &object_path, &headers, None).await?.0, 200);
        assert_eq!(call_as(&addr, "POST", collection, &headers, Some(json!({"metadata": {"name": "bound"}}))).await?.0, 201);
        assert_eq!(call_as(&addr, "GET", "/api", &token_headers, None).await?.0, 401);
        let (code, review) = send("POST", "/apis/authentication.k8s.io/v1/tokenreviews", json!({"spec": {"token": token}})).await?;
        assert_eq!(code, 201, "{review}");
        assert_ne!(review["status"]["authenticated"], true, "{review}");
        assert!(review["status"]["error"].as_str().is_some_and(|error| error.contains("invalidated")), "{review}");
    }
    Ok(())
}

#[tokio::test]
async fn legacy_token_semantics_are_the_default() -> Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), "static-key,legacy-user,user-uid\n")?;
    let config = TokenAuthConfig { token_file: Some(file.path().to_owned()), ..Default::default() };
    let (addr, admin, _) = start_with_token_auth(litek8s::kube::rbac::Mode::Rbac, &config).await?;
    let token = sa_token(&addr, &admin, "default", "legacy", &["vault"]).await?;
    let admin = bearer(&admin);
    let headers = [("Authorization", admin.as_str())];
    let path = "/apis/authentication.k8s.io/v1/tokenreviews";
    let (code, review) = call_as(&addr, "POST", path, &headers, Some(json!({"spec": {"token": token}}))).await?;
    assert_eq!(code, 201, "{review}");
    assert_eq!(review["status"]["authenticated"], true, "{review}");
    assert_eq!(review["status"]["audiences"], json!(["vault"]));
    let (code, review) = call_as(&addr, "POST", path, &headers, Some(json!({"spec": {"token": "static-key"}}))).await?;
    assert_eq!(code, 201, "{review}");
    assert_eq!(review["status"]["authenticated"], false, "{review}");
    assert_eq!(call_as(&addr, "GET", "/api", &[("Authorization", "Bearer static-key")], None).await?.0, 200);
    assert_eq!(call_as(&addr, "GET", "/version", &[("Authorization", "Bearer unknown")], None).await?.0, 200);
    let (code, request) = call_as(&addr, "POST", "/api/v1/namespaces/default/serviceaccounts/legacy/token", &headers,
        Some(json!({"spec": {"expirationSeconds": 599}}))).await?;
    assert_eq!(code, 201, "{request}");
    assert_eq!(request["spec"]["expirationSeconds"], 600);
    Ok(())
}

#[tokio::test]
async fn default_cluster_roles_and_aggregation() -> Result<()> {
    let (addr, admin, state) = start_authorized(litek8s::kube::rbac::Mode::Rbac).await?;
    tokio::spawn(litek8s::kube::rbac::run_aggregation(state));
    let h = bearer(&admin);
    let h = [("Authorization", h.as_str())];
    for name in ["cluster-admin", "admin", "edit", "view", "system:auth-delegator", "system:basic-user", "system:discovery", "system:public-info-viewer"] {
        assert_eq!(call_as(&addr, "GET", &format!("/apis/rbac.authorization.k8s.io/v1/clusterroles/{name}"), &h, None).await?.0, 200, "{name}");
    }
    let (_, view) = call_as(&addr, "GET", "/apis/rbac.authorization.k8s.io/v1/clusterroles/view", &h, None).await?;
    assert!(view["rules"].as_array().unwrap().iter().any(|r| r["resources"].as_array().unwrap().contains(&json!("pods"))), "{view}");
    let extra = json!({"metadata": {"name": "widgets-view", "labels": {"rbac.authorization.k8s.io/aggregate-to-view": "true"}}, "rules": [{"apiGroups": ["example.com"], "resources": ["widgets"], "verbs": ["get"]}]});
    assert_eq!(call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/clusterroles", &h, Some(extra)).await?.0, 201);
    // view, then edit (aggregates view), then admin (aggregates edit).
    for role in ["view", "edit", "admin"] {
        let mut found = false;
        for _ in 0..100 {
            let (_, r) = call_as(&addr, "GET", &format!("/apis/rbac.authorization.k8s.io/v1/clusterroles/{role}"), &h, None).await?;
            if r["rules"].as_array().unwrap().iter().any(|r| r["resources"] == json!(["widgets"])) {
                found = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(found, "{role} did not aggregate widgets-view");
    }
    // A user bound to `view` in a namespace reads pods there.
    let token = sa_token(&addr, &admin, "default", "viewer", &[]).await?;
    let binding = json!({"metadata": {"name": "viewer"}, "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": "view"}, "subjects": [{"kind": "ServiceAccount", "name": "viewer"}]});
    assert_eq!(call_as(&addr, "POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/default/rolebindings", &h, Some(binding)).await?.0, 201);
    let v = bearer(&token);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/pods", &[("Authorization", v.as_str())], None).await?.0, 200);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/default/secrets", &[("Authorization", v.as_str())], None).await?.0, 403);
    Ok(())
}

/// docs/specs/09-pod-certificates.md: what Agent Substrate needs from the
/// API: pods with podCertificate / clusterTrustBundle projections,
/// ClusterTrustBundles and PodCertificateRequests in v1 and v1beta1, and a
/// signer issuing through `/status`.
#[tokio::test]
async fn pod_certificates_and_cluster_trust_bundles() -> Result<()> {
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let addr = start().await?;
    let (_, discovery) = get(&addr, "/apis/certificates.k8s.io").await?;
    let versions: Vec<_> = discovery["versions"].as_array().unwrap().iter().map(|v| v["version"].clone()).collect();
    assert!(versions.contains(&json!("v1")) && versions.contains(&json!("v1beta1")), "{discovery}");

    let (code, node) = post(&addr, "/api/v1/nodes", json!({"metadata": {"name": "n1"}})).await?;
    assert_eq!(code, 201, "{node}");
    let (code, sa) = post(&addr, "/api/v1/namespaces/default/serviceaccounts", json!({"metadata": {"name": "agent"}})).await?;
    assert_eq!(code, 201, "{sa}");
    let pod = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "worker"}, "spec": {
        "nodeName": "n1", "serviceAccountName": "agent",
        "containers": [{"name": "c", "image": "busybox"}],
        "volumes": [{"name": "identity", "projected": {"sources": [
            {"podCertificate": {"signerName": "podidentity.podcert.ate.dev/identity", "keyType": "ECDSAP256",
                "maxExpirationSeconds": 86400, "credentialBundlePath": "credentials.pem",
                "userAnnotations": {"ate.dev/role": "worker"}}},
            {"clusterTrustBundle": {"signerName": "podidentity.podcert.ate.dev/identity", "labelSelector": {}, "path": "ca.pem"}},
            {"clusterTrustBundle": {"name": "egress-mitm", "path": "egress.pem", "optional": true}},
        ]}}],
    }});
    let (code, created) = post(&addr, "/api/v1/namespaces/default/pods?fieldValidation=Strict", pod.clone()).await?;
    assert_eq!(code, 201, "{created}");
    assert_eq!(created.pointer("/spec/volumes/0/projected/sources/0/podCertificate/keyType"), Some(&json!("ECDSAP256")));
    let mut bad = pod.clone();
    bad["metadata"]["name"] = json!("bad");
    bad["spec"]["volumes"][0]["projected"]["sources"][0]["podCertificate"]["keyType"] = json!("DSA");
    let (code, err) = post(&addr, "/api/v1/namespaces/default/pods", bad).await?;
    assert_eq!(code, 422, "{err}");
    assert!(err["message"].as_str().unwrap().contains("podCertificate.keyType: Unsupported value: \"DSA\""), "{err}");
    for (expiration, error_bound) in [(3599, Some(">= 3600")), (3600, None), (7862400, None), (7862401, Some("<= 7862400"))] {
        let mut candidate = pod.clone();
        candidate["metadata"]["name"] = json!(format!("expiration-{expiration}"));
        candidate["spec"]["volumes"][0]["projected"]["sources"][0]["podCertificate"]["maxExpirationSeconds"] = json!(expiration);
        let (code, result) = post(&addr, "/api/v1/namespaces/default/pods", candidate).await?;
        if let Some(bound) = error_bound {
            assert_eq!(code, 422, "{result}");
            assert!(result["message"].as_str().unwrap().contains(&format!("if provided, maxExpirationSeconds must be {bound}")), "{result}");
        } else {
            assert_eq!(code, 201, "{result}");
        }
    }

    // A ClusterTrustBundle through v1beta1, read back through v1.
    let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key)?;
    let ctb = json!({"apiVersion": "certificates.k8s.io/v1beta1", "kind": "ClusterTrustBundle",
        "metadata": {"name": "podidentity.podcert.ate.dev:identity:v1"},
        "spec": {"signerName": "podidentity.podcert.ate.dev/identity", "trustBundle": ca.pem()}});
    let (code, out) = post(&addr, "/apis/certificates.k8s.io/v1beta1/clustertrustbundles", ctb.clone()).await?;
    assert_eq!(code, 201, "{out}");
    let (code, v1) = get(&addr, "/apis/certificates.k8s.io/v1/clustertrustbundles/podidentity.podcert.ate.dev:identity:v1").await?;
    assert_eq!((code, v1["apiVersion"].clone()), (200, json!("certificates.k8s.io/v1")));
    let (_, list) = get(&addr, "/apis/certificates.k8s.io/v1beta1/clustertrustbundles?fieldSelector=spec.signerName%3Dpodidentity.podcert.ate.dev%2Fidentity").await?;
    assert_eq!(list["items"].as_array().map(Vec::len), Some(1));
    let mut misnamed = ctb.clone();
    misnamed["metadata"]["name"] = json!("other");
    let (code, err) = post(&addr, "/apis/certificates.k8s.io/v1/clustertrustbundles", misnamed).await?;
    assert_eq!(code, 422, "{err}");

    // The kubelet's request: a stub CSR for the pod's new key.
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut csr = rcgen::CertificateParams::default();
    csr.distinguished_name = rcgen::DistinguishedName::new();
    let csr = csr.serialize_request(&key)?;
    let mut pcr = json!({"apiVersion": "certificates.k8s.io/v1beta1", "kind": "PodCertificateRequest",
        "metadata": {"generateName": "worker-"},
        "spec": {"signerName": "podidentity.podcert.ate.dev/identity", "podName": "worker",
            "podUID": created["metadata"]["uid"], "serviceAccountName": "agent", "serviceAccountUID": sa["metadata"]["uid"],
            "nodeName": "n1", "nodeUID": node["metadata"]["uid"], "stubPKCS10Request": b64(csr.der()),
            "unverifiedUserAnnotations": {"ate.dev/role": "worker"}}});
    let base = "/apis/certificates.k8s.io/v1beta1/namespaces/default/podcertificaterequests";
    // As upstream, only nodes are held to real pods (litek8s nodes ask
    // through the hub): a client may name any pod, as Substrate's CLI does.
    let mut outside = pcr.clone();
    outside["spec"]["podName"] = json!("kubectl-ate");
    outside["spec"]["podUID"] = json!("not-a-pod");
    let (code, out) = post(&addr, base, outside).await?;
    assert_eq!(code, 201, "{out}");
    let (code, req) = post(&addr, &format!("{base}?fieldValidation=Strict"), pcr.clone()).await?;
    assert_eq!(code, 201, "{req}");
    assert_eq!(req["spec"]["maxExpirationSeconds"], json!(86400));
    let name = req["metadata"]["name"].as_str().unwrap().to_string();

    // A signer issues it through /status (v1, as Substrate does when it can).
    let now = chrono::Utc::now().timestamp();
    let mut leaf = rcgen::CertificateParams::new(Vec::<String>::new())?;
    leaf.not_before = time::OffsetDateTime::from_unix_timestamp(now)?;
    leaf.not_after = time::OffsetDateTime::from_unix_timestamp(now + 3 * 3600)?;
    let leaf = leaf.signed_by(&key, &ca, &ca_key)?;
    let ts = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let v1_base = "/apis/certificates.k8s.io/v1/namespaces/default/podcertificaterequests";
    let v1_path = format!("{v1_base}/{name}");
    let (code, discovery) = get(&addr, "/apis/certificates.k8s.io/v1").await?;
    assert_eq!(code, 200);
    for resource in ["podcertificaterequests", "podcertificaterequests/status"] {
        assert!(discovery["resources"].as_array().unwrap().iter().any(|entry| entry["name"] == resource && entry["namespaced"] == true));
    }
    let (_, mut current) = get(&addr, &v1_path).await?;
    assert_eq!(current["apiVersion"], json!("certificates.k8s.io/v1"));
    current["metadata"]["labels"] = json!({"spec-test": "update"});
    let (code, updated) = call(&addr, "PUT", &v1_path, "application/json", &current.to_string()).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["metadata"]["labels"]["spec-test"], "update");
    for (content_type, query, patch) in [
        ("application/merge-patch+json", "", json!({"metadata": {"labels": {"spec-test": "merge"}}})),
        ("application/strategic-merge-patch+json", "", json!({"metadata": {"labels": {"spec-test": "strategic"}}})),
        ("application/apply-patch+yaml", "?fieldManager=crud&force=true", json!({"apiVersion": "certificates.k8s.io/v1", "kind": "PodCertificateRequest", "metadata": {"name": name, "labels": {"spec-test": "apply"}}})),
        ("application/json-patch+json", "", json!([{"op": "add", "path": "/metadata/labels/spec-test", "value": "json-patch"}])),
    ] {
        let (code, updated) = call(&addr, "PATCH", &format!("{v1_path}{query}"), content_type, &patch.to_string()).await?;
        assert_eq!(code, 200, "{content_type}: {updated}");
        assert_eq!(updated["spec"], req["spec"]);
        current = updated;
    }
    current["status"] = json!({
        "conditions": [{"type": "Issued", "status": "True", "reason": "Issued", "message": "", "lastTransitionTime": ts(now)}],
        "certificateChain": leaf.pem(), "notBefore": ts(now), "notAfter": ts(now + 3 * 3600), "beginRefreshAt": ts(now + 2 * 3600),
    });
    let operations = current["status"].as_object().unwrap().iter().map(|(field, value)| {
        json!({"op": "add", "path": format!("/status/{field}"), "value": value})
    }).collect::<Vec<_>>();
    pcr["apiVersion"] = json!("certificates.k8s.io/v1");
    pcr["metadata"]["labels"] = json!({"status-test": "yes"});
    let (code, dry_run) = post(&addr, &format!("{v1_base}?dryRun=All"), pcr.clone()).await?;
    assert_eq!(code, 201, "{dry_run}");
    assert_eq!(dry_run["status"], json!({}));
    let status = json!({"status": current["status"]});
    for (content_type, query, mut patch) in [
        ("application/json-patch+json", "", json!(operations)),
        ("application/merge-patch+json", "", status.clone()),
        ("application/strategic-merge-patch+json", "", status.clone()),
        ("application/apply-patch+yaml", "?fieldManager=crud&force=true", status),
    ] {
        let (code, fresh) = post(&addr, &format!("{v1_base}?fieldValidation=Strict"), pcr.clone()).await?;
        assert_eq!(code, 201, "{fresh}");
        assert_eq!(fresh["status"], json!({}));
        let name = fresh["metadata"]["name"].as_str().unwrap();
        if content_type == "application/apply-patch+yaml" {
            patch["apiVersion"] = json!("certificates.k8s.io/v1");
            patch["kind"] = json!("PodCertificateRequest");
            patch["metadata"] = json!({"name": name});
        }
        let status_path = format!("{v1_base}/{name}/status");
        let (code, patched) = call(&addr, "PATCH", &format!("{status_path}{query}"), content_type, &patch.to_string()).await?;
        assert_eq!(code, 200, "{content_type}: {patched}");
        let (code, read) = get(&addr, &status_path).await?;
        assert_eq!(code, 200, "{read}");
        assert_eq!(read["status"], current["status"]);
    }
    let selection = format!("{v1_base}?labelSelector=status-test%3Dyes");
    let (code, list) = get(&addr, &selection).await?;
    assert_eq!(code, 200, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 4);
    assert_eq!(call(&addr, "DELETE", &selection, "application/json", "{}").await?.0, 200);
    assert_eq!(get(&addr, &selection).await?.1["items"], json!([]));

    pcr["metadata"] = json!({"name": "apply-pruned"});
    let apply_status_path = format!("{v1_base}/apply-pruned/status?fieldManager=crud");
    let (code, applied) = call(&addr, "PATCH", &format!("{v1_base}/apply-pruned?fieldManager=crud"), "application/apply-patch+yaml", &pcr.to_string()).await?;
    assert_eq!(code, 201, "{applied}");
    assert_eq!(applied["status"], json!({}));
    let mut apply = json!({"apiVersion": "certificates.k8s.io/v1", "kind": "PodCertificateRequest", "metadata": {"name": "apply-pruned"}, "status": {}});
    for _ in 0..2 {
        let (code, applied) = call(&addr, "PATCH", &apply_status_path, "application/apply-patch+yaml", &apply.to_string()).await?;
        assert_eq!(code, 200, "{applied}");
        assert_eq!(applied["status"], json!({}));
        apply.as_object_mut().unwrap().remove("status");
    }
    let (code, patched) = call(&addr, "PATCH", &format!("{v1_base}/apply-pruned/status"), "application/json-patch+json", &json!(operations).to_string()).await?;
    assert_eq!(code, 200, "{patched}");
    assert_eq!(patched["status"], current["status"]);

    let (code, issued) = call(&addr, "PUT", &format!("{v1_path}/status"), "application/json", &current.to_string()).await?;
    assert_eq!(code, 200, "{issued}");
    assert_eq!(issued["status"]["conditions"][0]["type"], json!("Issued"));
    // Issued is final.
    let mut again = issued.clone();
    again["status"]["beginRefreshAt"] = json!(ts(now + 2 * 3600 + 60));
    let (code, err) = call(&addr, "PUT", &format!("{v1_path}/status"), "application/json", &again.to_string()).await?;
    assert_eq!(code, 422, "{err}");
    // And the spec never changes.
    let mut respec = issued.clone();
    respec["spec"]["signerName"] = json!("example.com/other");
    let (code, err) = call(&addr, "PUT", &v1_path, "application/json", &respec.to_string()).await?;
    assert_eq!(code, 422, "{err}");
    assert_eq!(call(&addr, "DELETE", &v1_path, "application/json", "{}").await?.0, 200);
    assert_eq!(get(&addr, &v1_path).await?.0, 404);
    Ok(())
}

#[tokio::test]
async fn cluster_trust_bundle_v1_crud() -> Result<()> {
    let addr = start().await?;
    let base = "/apis/certificates.k8s.io/v1/clustertrustbundles";
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
    let make_pem = |name: &str| -> Result<String> {
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.distinguished_name.push(rcgen::DnType::CommonName, name);
        // The upstream fixture uses Go's zero-valued certificate dates.
        params.not_before = time::Date::from_calendar_date(1, time::Month::January, 1)?.midnight().assume_utc();
        params.not_after = params.not_before;
        Ok(params.self_signed(&key)?.pem())
    };
    let first = make_pem("initial")?;
    let next = make_pem("updated")?;
    let path = format!("{base}/crud-root");
    let initial = json!({"apiVersion": "certificates.k8s.io/v1", "kind": "ClusterTrustBundle",
        "metadata": {"name": "crud-root", "labels": {"crud": "yes"}}, "spec": {"trustBundle": first}});
    let (code, created) = post(&addr, &format!("{base}?fieldValidation=Strict"), initial.clone()).await?;
    assert_eq!(code, 201, "{created}");
    let (code, mut current) = get(&addr, &path).await?;
    assert_eq!(code, 200, "{current}");
    assert_eq!(current["spec"]["trustBundle"], first);
    current["spec"]["trustBundle"] = json!(next);
    let (code, updated) = call(&addr, "PUT", &path, "application/json", &current.to_string()).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["spec"]["trustBundle"], next);
    let patch = json!({"spec": {"trustBundle": next}});
    for (content_type, query, body) in [
        ("application/merge-patch+json", "", patch.clone()),
        ("application/strategic-merge-patch+json", "", patch),
        ("application/json-patch+json", "", json!([{"op": "replace", "path": "/spec/trustBundle", "value": next}])),
        ("application/apply-patch+yaml", "?fieldManager=crud&force=true", json!({
            "apiVersion": "certificates.k8s.io/v1", "kind": "ClusterTrustBundle",
            "metadata": {"name": "crud-root"}, "spec": {"trustBundle": next},
        })),
    ] {
        assert_eq!(call(&addr, "DELETE", &path, "application/json", "{}").await?.0, 200);
        assert_eq!(get(&addr, &path).await?.0, 404);
        let (code, created) = post(&addr, base, initial.clone()).await?;
        assert_eq!(code, 201, "{created}");
        let (code, patched) = call(&addr, "PATCH", &format!("{path}{query}"), content_type, &body.to_string()).await?;
        assert_eq!(code, 200, "{content_type}: {patched}");
        assert_eq!(patched["spec"]["trustBundle"], next);
        assert_ne!(patched["metadata"]["resourceVersion"], created["metadata"]["resourceVersion"]);
    }
    let selection = format!("{base}?labelSelector=crud%3Dyes");
    let (code, list) = get(&addr, &selection).await?;
    assert_eq!(code, 200, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["spec"]["trustBundle"], next);
    assert_eq!(call(&addr, "DELETE", &selection, "application/json", "{}").await?.0, 200);
    assert_eq!(get(&addr, &path).await?.0, 404);
    Ok(())
}

#[tokio::test]
async fn rejects_invalid_trust_bundle_projection_selector() -> Result<()> {
    let addr = start().await?;
    for (index, (selector, field)) in [
        (json!({"matchLabels": {"invalid key": "yes"}}), "matchLabels"),
        (json!({"matchLabels": {"valid-key": "invalid value"}}), "matchLabels"),
        (json!({"matchExpressions": [{"key": "valid-key", "operator": "Equals", "values": ["yes"]}]}), "matchExpressions[0].operator"),
        (json!({"matchExpressions": [{"key": "valid-key", "operator": "In"}]}), "matchExpressions[0].values"),
        (json!({"matchExpressions": [{"key": "valid-key", "operator": "Exists", "values": ["yes"]}]}), "matchExpressions[0].values"),
    ].into_iter().enumerate() {
        let pod = json!({"metadata": {"name": format!("invalid-selector-{index}")}, "spec": {
            "containers": [{"name": "c", "image": "busybox"}],
            "volumes": [{"name": "trust", "projected": {"sources": [
                {"clusterTrustBundle": {"signerName": "example.com/workload", "labelSelector": selector, "path": "ca.pem"}},
            ]}}],
        }});
        let (code, err) = post(&addr, "/api/v1/namespaces/default/pods?fieldValidation=Strict", pod).await?;
        assert_eq!(code, 422, "{err}");
        assert!(err["message"].as_str().unwrap().contains(&format!("clusterTrustBundle.labelSelector.{field}")), "{err}");
    }
    Ok(())
}

#[tokio::test]
async fn lists_select_and_paginate_stored_objects() -> Result<()> {
    // Built-in lists are served from the stored bytes (list_stored); the
    // result must be a regular List whatever the selectors and pages.
    let addr = start().await?;
    let base = "/api/v1/namespaces/default/configmaps";
    for i in 0..7 {
        let mut c = cm(&format!("c{i}"), json!({"i": i.to_string()}));
        c["metadata"]["labels"] = json!({"group": if i % 2 == 0 { "even" } else { "odd" }});
        let (code, _) = post(&addr, base, c).await?;
        assert_eq!(code, 201);
    }
    let names = |l: &Value| -> Vec<String> {
        l["items"].as_array().unwrap().iter().map(|o| o["metadata"]["name"].as_str().unwrap().to_string()).collect()
    };

    let (code, all) = get(&addr, base).await?;
    assert_eq!(code, 200);
    assert_eq!(all["kind"], "ConfigMapList");
    assert_eq!(all["apiVersion"], "v1");
    assert!(all["metadata"]["resourceVersion"].as_str().is_some_and(|rv| !rv.is_empty()));
    assert_eq!(names(&all), ["c0", "c1", "c2", "c3", "c4", "c5", "c6"]);
    assert_eq!(all["items"][3]["data"]["i"], "3");

    let (_, even) = get(&addr, &format!("{base}?labelSelector=group%3Deven")).await?;
    assert_eq!(names(&even), ["c0", "c2", "c4", "c6"]);
    let (_, none) = get(&addr, &format!("{base}?labelSelector=group+notin+%28even%2Codd%29")).await?;
    assert_eq!(names(&none), Vec::<String>::new());
    let (_, by_field) = get(&addr, &format!("{base}?fieldSelector=data.i%3D5")).await?;
    assert_eq!(names(&by_field), ["c5"]);
    let (_, by_name) = get(&addr, &format!("{base}?fieldSelector=metadata.name%3Dc4&labelSelector=group%3Dodd")).await?;
    assert_eq!(names(&by_name), Vec::<String>::new());

    // Pages of 3: same items and a single resourceVersion.
    let mut seen = Vec::new();
    let mut path = format!("{base}?limit=3");
    let mut first_rv = None;
    loop {
        let (code, page) = get(&addr, &path).await?;
        assert_eq!(code, 200);
        let rv = page["metadata"]["resourceVersion"].clone();
        assert_eq!(*first_rv.get_or_insert(rv.clone()), rv);
        seen.extend(names(&page));
        match page["metadata"]["continue"].as_str() {
            Some(c) => {
                assert!(page["metadata"]["remainingItemCount"].as_u64().is_some_and(|n| n > 0));
                path = format!("{base}?limit=3&continue={}", c.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D"));
            }
            None => break,
        }
    }
    assert_eq!(seen, names(&all));

    let selector = format!("{base}?labelSelector=group%3Deven");
    let (code, first_page) = get(&addr, &format!("{selector}&limit=2")).await?;
    assert_eq!(code, 200);
    assert_eq!(names(&first_page), ["c0", "c2"]);
    let cursor = first_page["metadata"]["continue"].as_str().unwrap()
        .replace('+', "%2B").replace('/', "%2F").replace('=', "%3D");
    let (code, rest) = get(&addr, &format!("{selector}&continue={cursor}")).await?;
    assert_eq!(code, 200);
    assert_eq!(names(&rest), ["c4", "c6"]);
    assert_eq!(rest["metadata"]["resourceVersion"], first_page["metadata"]["resourceVersion"]);

    // Cluster-scoped.
    let (_, ns) = get(&addr, "/api/v1/namespaces?fieldSelector=metadata.name%3Ddefault").await?;
    assert_eq!(names(&ns), ["default"]);
    assert_eq!(ns["kind"], "NamespaceList");
    Ok(())
}

#[tokio::test]
async fn pod_security_and_untrusted_namespaces() -> Result<()> {
    let addr = start().await?;
    let pod = |name: &str, spec: Value| json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name}, "spec": spec});
    let privileged = json!({"hostNetwork": true, "hostPID": true, "containers": [{"name": "c", "image": "busybox", "securityContext": {"privileged": true}}]});
    let bare = json!({"containers": [{"name": "c", "image": "busybox"}]});

    // Without labels nothing is refused, as before.
    assert_eq!(post(&addr, "/api/v1/namespaces/default/pods", pod("root", privileged.clone())).await?.0, 201);

    // The standard label, enforced with upstream's message.
    let (status, _) = post(&addr, "/api/v1/namespaces", json!({"metadata": {"name": "base", "labels": {"pod-security.kubernetes.io/enforce": "baseline"}}})).await?;
    assert_eq!(status, 201);
    let (status, body) = post(&addr, "/api/v1/namespaces/base/pods", pod("root", privileged.clone())).await?;
    assert_eq!(status, 403, "{body}");
    let message = body["message"].as_str().unwrap_or_default();
    assert!(message.starts_with("pods \"root\" is forbidden: violates PodSecurity \"baseline:latest\": host namespaces (hostNetwork=true, hostPID=true), privileged ("), "{message}");
    assert_eq!(post(&addr, "/api/v1/namespaces/base/pods", pod("plain", bare.clone())).await?.0, 201);
    let (status, body) = post(&addr, "/api/v1/namespaces", json!({"metadata": {"name": "typo", "labels": {"pod-security.kubernetes.io/enforce": "strict"}}})).await?;
    assert_eq!(status, 422, "{body}");

    // An untrusted namespace: the hostile pod is refused, the bare one is
    // made safe without its author saying anything.
    let (status, _) = post(&addr, "/api/v1/namespaces", json!({"metadata": {"name": "runs", "labels": {"litek8s.dev/isolation": "untrusted"}, "annotations": {"litek8s.dev/pids-limit": "128"}}})).await?;
    assert_eq!(status, 201);
    let (status, body) = post(&addr, "/api/v1/namespaces/runs/pods", pod("root", privileged)).await?;
    assert_eq!(status, 403, "{body}");
    assert!(body["message"].as_str().unwrap_or_default().contains("violates PodSecurity \"restricted:latest\""), "{body}");
    let host_path = json!({"containers": [{"name": "c", "image": "busybox"}], "volumes": [{"name": "host", "hostPath": {"path": "/"}}]});
    let (status, body) = post(&addr, "/api/v1/namespaces/runs/pods", pod("disk", host_path)).await?;
    assert_eq!(status, 403, "{body}");
    assert!(body["message"].as_str().unwrap_or_default().contains("hostPath volumes (volume \"host\")"), "{body}");

    let (status, made) = post(&addr, "/api/v1/namespaces/runs/pods", pod("turn", bare)).await?;
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["metadata"]["annotations"]["litek8s.dev/isolation"], "untrusted");
    assert_eq!(made["metadata"]["annotations"]["litek8s.dev/pids-limit"], "128");
    assert_eq!(made["spec"]["automountServiceAccountToken"], false);
    assert_eq!(made["spec"]["enableServiceLinks"], false);
    assert_eq!(made["spec"]["securityContext"]["runAsNonRoot"], true);
    assert_eq!(made["spec"]["securityContext"]["seccompProfile"]["type"], "RuntimeDefault");
    assert_eq!(made["spec"]["securityContext"]["appArmorProfile"]["type"], "RuntimeDefault");
    let c = &made["spec"]["containers"][0];
    assert_eq!(c["securityContext"]["allowPrivilegeEscalation"], false);
    assert_eq!(c["securityContext"]["capabilities"]["drop"], json!(["ALL"]));
    assert_eq!(c["resources"]["limits"], json!({"cpu": "1", "memory": "512Mi"}));
    // No ServiceAccount token volume.
    assert!(made["spec"]["volumes"].as_array().is_none_or(|v| v.is_empty()), "{}", made["spec"]["volumes"]);
    assert!(c["volumeMounts"].as_array().is_none_or(|v| v.is_empty()), "{c}");

    // The annotations are the server's: an update cannot lift the limit.
    let patch = r#"{"metadata":{"annotations":{"litek8s.dev/pids-limit":"100000","litek8s.dev/isolation":null,"mine":"1"}}}"#;
    let (status, patched) = call(&addr, "PATCH", "/api/v1/namespaces/runs/pods/turn", "application/merge-patch+json", patch).await?;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["metadata"]["annotations"]["litek8s.dev/pids-limit"], "128");
    assert_eq!(patched["metadata"]["annotations"]["litek8s.dev/isolation"], "untrusted");
    assert_eq!(patched["metadata"]["annotations"]["mine"], "1");
    // Nor claim the annotation where the namespace does not say so.
    let mut claimed = pod("claim", json!({"containers": [{"name": "c", "image": "busybox"}]}));
    claimed["metadata"]["annotations"] = json!({"litek8s.dev/isolation": "untrusted"});
    let (_, made) = post(&addr, "/api/v1/namespaces/default/pods", claimed).await?;
    assert!(made["metadata"]["annotations"].get("litek8s.dev/isolation").is_none(), "{made}");

    // A debug container is held to the same level.
    let ec = json!({"metadata": {"name": "turn"}, "spec": {"ephemeralContainers": [{"name": "dbg", "image": "busybox", "securityContext": {"privileged": true}}]}});
    let (status, body) = call(&addr, "PATCH", "/api/v1/namespaces/runs/pods/turn/ephemeralcontainers", "application/strategic-merge-patch+json", &ec.to_string()).await?;
    assert_eq!(status, 403, "{body}");
    Ok(())
}

#[tokio::test]
async fn hpa_quantity_tokens_survive_json_api_writes() -> Result<()> {
    let addr = start().await?;
    for (collection, body, quantity_path, exact, exponent) in [
        (
            "/apis/autoscaling/v2/namespaces/default/horizontalpodautoscalers",
            r#"{"apiVersion":"autoscaling/v2","kind":"HorizontalPodAutoscaler","metadata":{"name":"precise"},
                "spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"web"},"maxReplicas":4,
                "metrics":[{"type":"Resource","resource":{"name":"cpu","target":{"type":"AverageValue","averageValue":QUANTITY}}}]}}"#,
            "/spec/metrics/0/resource/target/averageValue",
            "1000001n",
            "1000001e-9",
        ),
        (
            "/api/v1/namespaces/default/pods",
            r#"{"apiVersion":"v1","kind":"Pod","metadata":{"name":"precise"},
                "spec":{"containers":[{"name":"app","image":"nginx","resources":{"requests":{"cpu":QUANTITY}}}]}}"#,
            "/spec/containers/0/resources/requests/cpu",
            "2m",
            "2e-3",
        ),
    ] {
        let path = format!("{collection}/precise");
        let apply_path = format!("{path}?fieldManager=precise&force=true");
        // Raw quantity decoding must reject unsupported exponents before
        // wrapping the token in a string or lossily rounding it to zero.
        for invalid in ["1e10000000000", "1e-10000000000"] {
            let invalid = body.replace("QUANTITY", invalid);
            let (code, error) = call(&addr, "POST", collection, "application/json", &invalid).await?;
            assert_eq!(code, 400, "{error}");
            assert!(error["message"].as_str().unwrap().contains("quantity exponent"), "{error}");
        }
        // v1.33.13's unstructured conversion rounds this down to 0.001.
        let token = "0.0010000000000000001025";
        for (method, url, content_type, expected, code) in [
            ("POST", collection, "application/json", exact, 201),
            ("PUT", &path, "application/json", exact, 200),
            ("PATCH", &path, "application/merge-patch+json", exact, 200),
            ("PATCH", &path, "application/strategic-merge-patch+json", "1m", 200),
            ("PATCH", &apply_path, "application/apply-patch+yaml", "1m", 200),
        ] {
            let (actual, object) = call(&addr, method, url, content_type, &body.replace("QUANTITY", token)).await?;
            assert_eq!(actual, code, "{method} {url} {content_type}: {object}");
            assert_eq!(object.pointer(quantity_path).and_then(Value::as_str), Some(expected), "{object}");
        }

        let (_, earlier) = get(&addr, &path).await?;
        let other_manager = format!("{path}?fieldManager=second");
        let (code, conflict) = call(
            &addr, "PATCH", &other_manager, "application/apply-patch+yaml", &body.replace("QUANTITY", token),
        ).await?;
        assert_eq!(code, 409, "{conflict}");
        let (_, unchanged) = get(&addr, &path).await?;
        assert_eq!(unchanged.pointer(quantity_path).and_then(Value::as_str), Some("1m"), "{unchanged}");
        assert_eq!(unchanged["metadata"]["generation"], earlier["metadata"]["generation"]);

        let (code, scaled) = call(&addr, "PATCH", &path, "application/strategic-merge-patch+json", &body.replace("QUANTITY", "0.000001")).await?;
        assert_eq!(code, 200, "{scaled}");
        let canonical = if quantity_path.starts_with("/spec/metrics/") { "1u" } else { "1m" };
        let test = format!(r#"[{{"op":"test","path":"{quantity_path}","value":"{canonical}"}}]"#);
        let (code, object) = call(&addr, "PATCH", &path, "application/json-patch+json", &test).await?;
        assert_eq!(code, 200, "{object}");

        for (index, marker) in ["", "---\n"].into_iter().enumerate() {
            let name = format!("yaml-precision-{index}");
            let payload = body.replace("precise", &name).replace("QUANTITY", token);
            let payload = format!("{marker}{payload}");
            let (code, created) = call(&addr, "POST", collection, "application/yaml", &payload).await?;
            assert_eq!(code, 201, "{created}");
            assert_eq!(created.pointer(quantity_path).and_then(Value::as_str), Some("1m"), "{created}");

            let yaml_path = format!("{collection}/{name}");
            let (code, replaced) = call(&addr, "PUT", &yaml_path, "application/yaml", &payload).await?;
            assert_eq!(code, 200, "{replaced}");
            assert_eq!(replaced.pointer(quantity_path).and_then(Value::as_str), Some("1m"), "{replaced}");

            let unsigned = "10000000000000000001";
            let payload = payload.replace(token, unsigned);
            let (code, replaced) = call(&addr, "PUT", &yaml_path, "application/yaml", &payload).await?;
            assert_eq!(code, 200, "{replaced}");
            assert_eq!(replaced.pointer(quantity_path).and_then(Value::as_str), Some(unsigned), "{replaced}");
        }

        let token = "100.000000000000000001E-5";
        let patch = format!(r#"[
            {{"op":"replace","path":"{quantity_path}","value":1}},
            {{"op":"test","path":"{quantity_path}","value":1}},
            {{"op":"replace","path":"{quantity_path}","value":{token}}},
            {{"op":"test","path":"{quantity_path}","value":{token}}}
        ]"#);
        let (code, object) = call(&addr, "PATCH", &path, "application/json-patch+json", &patch).await?;
        assert_eq!(code, 200, "{object}");
        assert_eq!(object.pointer(quantity_path).and_then(Value::as_str), Some(exponent), "{object}");
        let (code, stored) = get(&addr, &path).await?;
        assert_eq!(code, 200, "{stored}");
        assert_eq!(stored.pointer(quantity_path).and_then(Value::as_str), Some(exponent), "{stored}");

        let (code, object) = call(&addr, "PUT", &path, "application/json", &body.replace("QUANTITY", "1.5")).await?;
        assert_eq!(code, 200, "{object}");
        assert_eq!(object.pointer(quantity_path).and_then(Value::as_str), Some("1500m"), "{object}");
        let patch = format!(r#"[{{"op":"test","path":"{quantity_path}","value":"1500m"}}]"#);
        let (code, object) = call(&addr, "PATCH", &path, "application/json-patch+json", &patch).await?;
        assert_eq!(code, 200, "{object}");
        let patch = format!(r#"[{{"op":"test","path":"{quantity_path}","value":"1.5"}}]"#);
        let (code, object) = call(&addr, "PATCH", &path, "application/json-patch+json", &patch).await?;
        assert_eq!(code, 422, "{object}");
        let invalid = "1e-10000000000";
        for content_type in ["application/merge-patch+json", "application/strategic-merge-patch+json"] {
            let (code, error) = call(&addr, "PATCH", &path, content_type, &body.replace("QUANTITY", invalid)).await?;
            assert_eq!(code, 400, "{error}");
            assert!(error["message"].as_str().unwrap().contains("quantity exponent"), "{error}");
        }
        let patch = format!(r#"[{{"op":"replace","path":"{quantity_path}","value":{invalid}}}]"#);
        let (code, error) = call(&addr, "PATCH", &path, "application/json-patch+json", &patch).await?;
        assert_eq!(code, 422, "{error}");
        assert!(error["message"].as_str().unwrap().contains("quantity exponent"), "{error}");
        assert_eq!(get(&addr, &path).await?.1.pointer(quantity_path).and_then(Value::as_str), Some("1500m"));
    }
    Ok(())
}

#[tokio::test]
async fn hpa_v1_rejects_numeric_exponent_overflow_in_metric_annotations() -> Result<()> {
    let addr = start().await?;
    let collection = "/apis/autoscaling/v1/namespaces/default/horizontalpodautoscalers";
    let annotation = "autoscaling.alpha.kubernetes.io/metrics";
    let mut payload = json!({
        "apiVersion": "autoscaling/v1", "kind": "HorizontalPodAutoscaler",
        "metadata": {"name": "annotated"},
        "spec": {"scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "web"}, "maxReplicas": 4},
    });
    let metrics = r#"[{"type":"Resource","resource":{"name":"memory","targetAverageValue":QUANTITY}}]"#;
    payload["metadata"]["annotations"][annotation] = json!(metrics.replace("QUANTITY", "1e4294967296"));
    let (code, error) = post(&addr, collection, payload.clone()).await?;
    assert_eq!(code, 422, "{error}");
    assert!(error["message"].as_str().unwrap().contains("quantity exponent"), "{error}");
    payload["metadata"]["annotations"][annotation] = json!(metrics.replace("QUANTITY", "1048576"));
    let (code, created) = post(&addr, collection, payload.clone()).await?;
    assert_eq!(code, 201, "{created}");
    payload["metadata"]["annotations"][annotation] = json!(metrics.replace("QUANTITY", "1e-4294967296"));
    let path = format!("{collection}/annotated");
    let (code, error) = call(&addr, "PUT", &path, "application/json", &payload.to_string()).await?;
    assert_eq!(code, 422, "{error}");
    let (_, stored) = get(&addr, &path).await?;
    assert_eq!(stored["metadata"]["annotations"][annotation], created["metadata"]["annotations"][annotation]);
    assert!(stored["spec"]["targetCPUUtilizationPercentage"].is_null());
    Ok(())
}

#[tokio::test]
async fn hpa_versions_preserve_resource_metrics_and_behavior() -> Result<()> {
    let addr = start().await?;
    let v1 = "/apis/autoscaling/v1/namespaces/default/horizontalpodautoscalers";
    let v2 = "/apis/autoscaling/v2/namespaces/default/horizontalpodautoscalers";
    let memory = json!({"type": "Resource", "resource": {"name": "memory", "target": {"type": "AverageValue", "averageValue": "200Mi"}}});
    let behavior = json!({"scaleDown": {"selectPolicy": "Disabled", "stabilizationWindowSeconds": 120}});
    let initial = json!({
        "apiVersion": "autoscaling/v2", "kind": "HorizontalPodAutoscaler", "metadata": {"name": "api"},
        "spec": {
            "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "web"},
            "maxReplicas": 5, "metrics": [memory], "behavior": behavior,
        },
    });
    let (code, created) = post(&addr, v2, initial.clone()).await?;
    assert_eq!(code, 201, "{created}");
    assert_eq!(created["spec"]["minReplicas"], 1);
    let defaulted_behavior = json!({
        "scaleUp": {"selectPolicy": "Max", "stabilizationWindowSeconds": 0, "policies": [
            {"type": "Pods", "value": 4, "periodSeconds": 15},
            {"type": "Percent", "value": 100, "periodSeconds": 15}
        ]},
        "scaleDown": {"selectPolicy": "Disabled", "stabilizationWindowSeconds": 120, "policies": [
            {"type": "Percent", "value": 100, "periodSeconds": 15}
        ]}
    });
    assert_eq!(created["spec"]["behavior"], defaulted_behavior);
    let (code, v1obj) = get(&addr, &format!("{v1}/api")).await?;
    assert_eq!(code, 200, "{v1obj}");
    assert_eq!(v1obj["apiVersion"], "autoscaling/v1");
    assert!(v1obj["spec"]["metrics"].is_null());
    assert!(v1obj["spec"]["targetCPUUtilizationPercentage"].is_null());
    let annotation = v1obj["metadata"]["annotations"]["autoscaling.alpha.kubernetes.io/metrics"].as_str().context("v1 metrics annotation")?;
    let v1metric: Value = serde_json::from_str(annotation)?;
    assert_eq!(v1metric[0]["resource"]["targetAverageValue"], "200Mi");

    let (code, status) = call(&addr, "PATCH", &format!("{v2}/api/status"), "application/merge-patch+json",
        r#"{"status":{"currentReplicas":2,"desiredReplicas":3,"conditions":[{"type":"ScalingActive","status":"True","reason":"ValidMetricFound","message":"Resource usage"}]}}"#).await?;
    assert_eq!(code, 200, "{status}");
    let (code, updated) = call(&addr, "PATCH", &format!("{v1}/api"), "application/merge-patch+json",
        r#"{"spec":{"targetCPUUtilizationPercentage":50}}"#).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["status"]["desiredReplicas"], 3);
    let (code, list) = get(&addr, v2).await?;
    assert_eq!(code, 200, "{list}");
    let info = &list["items"][0];
    assert_eq!(info["spec"]["metrics"][0], memory);
    assert_eq!(info["spec"]["metrics"][1]["resource"]["target"]["averageUtilization"], 50);
    assert_eq!(info["spec"]["behavior"], defaulted_behavior);
    assert_eq!(info["status"]["conditions"][0]["reason"], "ValidMetricFound");
    assert_eq!(info["metadata"]["generation"], 2);

    let (code, watch) = get(&addr, &format!("{v1}?watch=true&resourceVersion=0&timeoutSeconds=1")).await?;
    assert_eq!(code, 200, "{watch}");
    let event: Value = match watch.as_str() {
        Some(stream) => serde_json::from_str(stream.lines().next().context("watch event")?)?,
        None => watch,
    };
    assert_eq!(event["object"]["apiVersion"], "autoscaling/v1");
    assert_eq!(event["object"]["spec"]["targetCPUUtilizationPercentage"], 50);

    let mut invalid = initial;
    invalid["metadata"]["name"] = json!("invalid");
    invalid["spec"]["minReplicas"] = json!(0);
    let (code, response) = post(&addr, v2, invalid).await?;
    assert_eq!(code, 422, "{response}");
    assert!(response["message"].as_str().unwrap_or_default().contains("spec.minReplicas"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn hpa_behavior_defaults_match_dry_run_and_committed_versions() -> Result<()> {
    let addr = start().await?;
    let annotation = "autoscaling.alpha.kubernetes.io/behavior";
    for version in ["v1", "v2"] {
        let collection = format!("/apis/autoscaling/{version}/namespaces/default/horizontalpodautoscalers");
        let mut object = json!({
            "metadata": {"name": format!("behavior-{version}")},
            "spec": {"maxReplicas": 5, "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "web"}}
        });
        if version == "v1" {
            object["metadata"]["annotations"][annotation] = json!(r#"{"ScaleDown":{"StabilizationWindowSeconds":null}}"#);
            for query in ["", "?dryRun=All"] {
                let (code, invalid) = call(&addr, "POST", &format!("{collection}{query}"), "application/json", &object.to_string()).await?;
                assert_eq!(code, 422, "{invalid}");
                assert!(invalid["message"].as_str().context("invalid policy message")?.contains("spec.behavior.scaleDown.policies"), "{invalid}");
            }
            object["metadata"]["annotations"][annotation] = json!(r#"{"ScaleDown":{"StabilizationWindowSeconds":null,"Policies":[{"Type":"Percent","Value":100,"PeriodSeconds":15}]}}"#);
        } else {
            object["spec"]["behavior"] = json!({"scaleDown": {"stabilizationWindowSeconds": null}});
        }
        let (code, dry) = call(&addr, "POST", &format!("{collection}?dryRun=All"), "application/json", &object.to_string()).await?;
        assert_eq!(code, 201, "{dry}");
        let (code, live) = post(&addr, &collection, object).await?;
        assert_eq!(code, 201, "{live}");
        if version == "v1" {
            let behavior: Value = serde_json::from_str(live["metadata"]["annotations"][annotation].as_str().context("v1 behavior")?)?;
            assert_eq!(behavior["ScaleUp"]["StabilizationWindowSeconds"], 0);
            assert_eq!(behavior["ScaleDown"].get("StabilizationWindowSeconds"), Some(&Value::Null));
            assert_eq!(dry["metadata"]["annotations"][annotation], live["metadata"]["annotations"][annotation]);
        } else {
            let behavior = &live["spec"]["behavior"];
            assert_eq!(behavior["scaleUp"]["stabilizationWindowSeconds"], 0);
            assert!(behavior["scaleDown"].get("stabilizationWindowSeconds").is_none());
            assert_eq!(dry["spec"]["behavior"], *behavior);
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn hpa_is_builtin_by_default_and_can_be_disabled() -> Result<()> {
    let root = tempfile::tempdir()?;
    let kubeconfig = root.path().join("kubeconfig");
    let command = || {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_litek8s"));
        cmd.kill_on_drop(true)
            .env("LITEK8S_HOME", root.path().join("home"))
            .args(["apiserver", "--listen", "127.0.0.1:0", "--no-node", "--no-cluster-dns",
                "--no-observability", "--in-cluster-port", "0", "--allow-http", "--authorization-mode", "AlwaysAllow"])
            .arg("--data-dir").arg(root.path().join("state"))
            .arg("--kubeconfig").arg(&kubeconfig)
            .stdout(std::process::Stdio::null());
        cmd
    };
    let mut disabled = command().arg("--hpa-controller=disabled").spawn()?;
    let addr = wait_cli_server(&kubeconfig).await?;
    let (code, integrations) = get(&addr, "/litek8s/v1/integrations").await?;
    assert_eq!(code, 200, "{integrations}");
    assert_eq!(integrations["hpaController"], "disabled");
    let deployments = "/apis/apps/v1/namespaces/default/deployments";
    let hpas = "/apis/autoscaling/v1/namespaces/default/horizontalpodautoscalers";
    let (code, response) = post(&addr, deployments, json!({
        "apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"manual"},
        "spec":{"replicas":1,"selector":{"matchLabels":{"app":"manual"}},"template":{
            "metadata":{"labels":{"app":"manual"}},"spec":{"containers":[{"name":"app","image":"nginx"}]},
        }},
    })).await?;
    assert_eq!(code, 201, "{response}");
    let (code, response) = post(&addr, hpas, json!({
        "apiVersion":"autoscaling/v1","kind":"HorizontalPodAutoscaler","metadata":{"name":"manual"},
        "spec":{"scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"manual"},"minReplicas":2,"maxReplicas":4},
    })).await?;
    assert_eq!(code, 201, "{response}");
    assert_eq!(response["spec"]["targetCPUUtilizationPercentage"], 80);

    let scale = format!("{deployments}/manual/scale");
    let (code, updated) = call(&addr, "PATCH", &scale, "application/merge-patch+json", r#"{"spec":{"replicas":5}}"#).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["spec"]["replicas"], 5);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (_, deployment) = get(&addr, &format!("{deployments}/manual")).await?;
            if deployment["status"]["observedGeneration"].is_number()
                && deployment["status"]["observedGeneration"] == deployment["metadata"]["generation"] {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    let (_, hpa) = get(&addr, &format!("{hpas}/manual")).await?;
    assert!(hpa["status"].is_null());
    assert_eq!(get(&addr, &scale).await?.1["spec"]["replicas"], 5);
    disabled.kill().await?;
    std::fs::remove_file(&kubeconfig)?;

    let mut builtin = command().spawn()?;
    let addr = wait_cli_server(&kubeconfig).await?;
    assert_eq!(get(&addr, "/litek8s/v1/integrations").await?.1["hpaController"], "builtin");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if get(&addr, &scale).await?.1["spec"]["replicas"] == 4 {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.context("default HPA controller did not reconcile the stored HPA")??;
    builtin.kill().await?;
    Ok(())
}

#[tokio::test]
async fn apf_http_overload_reconfiguration_and_watch_initialization() -> Result<()> {
    use litek8s::kube::rbac::Mode;

    let (addr, token, _) = start_authorized(Mode::AlwaysAllow).await?;
    let admin = bearer(&token);
    let privileged = [("Authorization", admin.as_str())];
    let api = "/apis/flowcontrol.apiserver.k8s.io/v1";
    let levels = format!("{api}/prioritylevelconfigurations");
    let schemas = format!("{api}/flowschemas");
    let pods = "/api/v1/namespaces/default/pods";
    let configmaps = "/api/v1/namespaces/default/configmaps";
    let watch_path = format!("{pods}?watch=True&resourceVersion=0&timeoutSeconds=0&sendInitialEvents=true&resourceVersionMatch=NotOlderThan");
    let (code, priority) = call_as(&addr, "POST", &levels, &privileged, Some(json!({
        "metadata": {"name": "apf-test"},
        "spec": {"type": "Limited", "limited": {"nominalConcurrencyShares": 1, "borrowingLimitPercent": 0,
            "limitResponse": {"type": "Queue",
            "queuing": {"queues": 1, "handSize": 1, "queueLengthLimit": 1}}}}
    }))).await?;
    assert_eq!(code, 201, "{priority}");
    let (code, flow) = call_as(&addr, "POST", &schemas, &privileged, Some(json!({
        "metadata": {"name": "apf-test"},
        "spec": {"priorityLevelConfiguration": {"name": "apf-test"}, "rules": [{
            "subjects": [{"kind": "User", "user": {"name": "system:anonymous"}}],
            "resourceRules": [{"apiGroups": [""], "resources": ["pods", "configmaps"], "verbs": ["*"], "namespaces": ["default"]}]
        }]}
    }))).await?;
    assert_eq!(code, 201, "{flow}");
    assert_eq!(flow["spec"]["matchingPrecedence"], 1000);
    let mut conflicting = flow.clone();
    conflicting["spec"]["rules"][0]["subjects"][0]["group"] = json!({"name": "system:authenticated"});
    let (code, error) = call_as(&addr, "PUT", &format!("{schemas}/apf-test"), &privileged, Some(conflicting)).await?;
    assert_eq!(code, 422, "{error}");
    assert!(error["message"].as_str().is_some_and(|message| message.contains("subjects[0].group")), "{error}");

    let wait_for = |metric, value| {
        let addr = addr.clone();
        let admin = admin.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                let expected = format!("litek8s_apf_{metric}{{priority_level=\"apf-test\"}} {value}");
                loop {
                    let (_, metrics) = call_as(&addr, "GET", "/metrics", &[("Authorization", &admin)], None).await?;
                    if metrics.as_str().unwrap_or_default().lines().any(|line| line == expected) {
                        return Ok::<_, anyhow::Error>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await?
        }
    };
    let open = |method, path: &str, length: usize| {
        let addr = addr.clone();
        let head = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n");
        async move {
            let mut stream = TcpStream::connect(addr).await?;
            stream.write_all(head.as_bytes()).await?;
            Ok::<_, anyhow::Error>(stream)
        }
    };

    // Stall an executing request before body collection so dispatch,
    // rejection and cancellation can be tested without CPU timing races.
    let active = open("POST", configmaps, 200).await?;
    wait_for("executing_requests", 1).await?;
    let request = format!("{pods}?timeout=2s");
    let mut timed = BufReader::new(open("GET", &request, 0).await?);
    wait_for("queued_requests", 1).await?;
    let mut status = String::new();
    tokio::time::timeout(Duration::from_millis(1200), timed.read_line(&mut status)).await??;
    assert!(status.starts_with("HTTP/1.1 429"), "{status}");
    drop(timed);
    wait_for("queued_requests", 0).await?;
    let queued = open("GET", &watch_path, 0).await?;
    wait_for("queued_requests", 1).await?;
    let rejected = open("GET", pods, 0).await?;
    let mut rejected = BufReader::new(rejected);
    let head = tokio::time::timeout(Duration::from_secs(5), async {
        let mut head = String::new();
        loop {
            let mut line = String::new();
            if rejected.read_line(&mut line).await? == 0 || line == "\r\n" {
                return Ok::<_, std::io::Error>(head.to_ascii_lowercase());
            }
            head.push_str(&line);
        }
    }).await??;
    assert!(head.starts_with("http/1.1 429"), "{head}");
    assert!(head.contains("retry-after: 1"), "{head}");
    for (header, object) in [
        ("x-kubernetes-pf-flowschema-uid", &flow),
        ("x-kubernetes-pf-prioritylevel-uid", &priority),
    ] {
        assert!(head.contains(&format!("{header}: {}", object["metadata"]["uid"].as_str().unwrap())), "{head}");
    }

    // An authenticated controller can write through its default priority
    // levels while this lane has a full queue.
    let controller = [("Authorization", admin.as_str()), ("Impersonate-User", "system:kube-controller-manager")];
    let (code, lease) = call_as(&addr, "POST", "/apis/coordination.k8s.io/v1/namespaces/kube-system/leases", &controller, Some(json!({
        "metadata": {"name": "apf-probe"}, "spec": {"holderIdentity": "apf-test"}
    }))).await?;
    assert_eq!(code, 201, "{lease}");
    let (code, cm) = call_as(&addr, "POST", configmaps, &controller, Some(cm("apf-probe", json!({})))).await?;
    assert_eq!(code, 201, "{cm}");

    drop(queued);
    wait_for("queued_requests", 0).await?;
    let queued = open("GET", &watch_path, 0).await?;
    wait_for("queued_requests", 1).await?;

    // A share-only update dispatches the pending watch while the earlier
    // request still occupies the first seat.
    let mut update = priority.clone();
    update["spec"]["limited"]["nominalConcurrencyShares"] = json!(8);
    let (code, level) = call_as(&addr, "PUT", &format!("{levels}/apf-test"), &privileged, Some(update)).await?;
    assert_eq!(code, 200, "{level}");
    let mut queued = BufReader::new(queued);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), queued.read_line(&mut line)).await??;
    assert!(line.starts_with("HTTP/1.1 200"), "{line}");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            line.clear();
            assert_ne!(queued.read_line(&mut line).await?, 0, "watch ended before its initial bookmark");
            if line.contains("k8s.io/initial-events-end") {
                return Ok::<_, std::io::Error>(());
            }
        }
    }).await??;

    // The live watch occupies no seat after sending its initialization.
    wait_for("queued_requests", 0).await?;
    wait_for("executing_requests", 1).await?;
    assert_eq!(get(&addr, pods).await?.0, 200);
    drop((active, queued));
    wait_for("executing_requests", 0).await?;
    Ok(())
}

#[tokio::test]
async fn deleting_legacy_pv_and_pvc_adopts_protection_for_every_propagation_policy() -> Result<()> {
    let addr = start().await?;
    let claims = "/api/v1/namespaces/default/persistentvolumeclaims";
    let volumes = "/api/v1/persistentvolumes";
    for source in ["bundled", "static", "hostpath"] {
        for (propagation, policy, propagation_finalizer) in [
            ("background", None, None),
            ("foreground", Some("Foreground"), Some("foregroundDeletion")),
            ("orphan", Some("Orphan"), Some("orphan")),
        ] {
            let name = format!("{source}-{propagation}");
            let (code, claim) = post(&addr, claims, json!({
                "metadata": {"name": name},
                "spec": {"volumeName": name, "accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}},
            })).await?;
            assert_eq!(code, 201, "{claim}");
            let mut volume = json!({
                "metadata": {"name": name},
                "spec": {
                    "accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"},
                    "claimRef": {"namespace": "default", "name": name, "uid": claim["metadata"]["uid"]},
                    "persistentVolumeReclaimPolicy": "Delete",
                    "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                        {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
                    ]}]}},
                }
            });
            match source {
                "bundled" => volume["spec"]["local"] = json!({"path": format!("/var/lib/litek8s/volumes/{name}")}),
                "static" => volume["spec"]["local"] = json!({"path": "/srv/data"}),
                "hostpath" => {
                    volume["spec"]["hostPath"] = json!({"path": "/srv/data", "type": "Directory"});
                }
                _ => unreachable!(),
            }
            let (code, pv) = post(&addr, volumes, volume).await?;
            assert_eq!(code, 201, "{pv}");
            let mut volume_protection = vec!["kubernetes.io/pv-protection"];
            if source == "bundled" {
                volume_protection.push("storage.litek8s.dev/local-volume-reclaim");
            }
            let opts = policy.map(|policy| json!({"propagationPolicy": policy}).to_string()).unwrap_or_default();
            for (path, protection) in [
                (format!("{claims}/{name}"), &["kubernetes.io/pvc-protection"][..]),
                (format!("{volumes}/{name}"), &volume_protection[..]),
            ] {
                let (code, legacy) = call(
                    &addr, "PATCH", &path, "application/merge-patch+json", r#"{"metadata":{"finalizers":null}}"#,
                ).await?;
                assert_eq!(code, 200, "{legacy}");
                assert!(legacy["metadata"]["finalizers"].is_null(), "{legacy}");

                let (code, marked) = call(&addr, "DELETE", &path, "application/json", &opts).await?;
                assert_eq!(code, 200, "{path}: {marked}");
                assert!(marked["metadata"]["deletionTimestamp"].is_string(), "{path}: {marked}");
                let mut expected: Vec<_> = protection.iter().map(|&finalizer| json!(finalizer)).collect();
                if let Some(finalizer) = propagation_finalizer {
                    expected.push(json!(finalizer));
                }
                assert_eq!(marked["metadata"]["finalizers"], json!(expected), "{path}");
                assert_eq!(get(&addr, &path).await?.1, marked);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn static_local_pv_backing_requires_durable_upgrade_selection() -> Result<()> {
    use litek8s::kube::store::ObjectKey;

    let dir = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = ApiState::open(Some(dir.path()), addr.clone(), false)?;
    let mut legacy = json!({
        "apiVersion": "v1", "kind": "PersistentVolume",
        "metadata": {"name": "legacy", "uid": "original-pv"},
        "spec": {
            "capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"],
            "persistentVolumeReclaimPolicy": "Retain", "local": {"path": "/srv/fixture"},
            "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
            ]}]}},
        }
    });
    state.store().create(ObjectKey::new("", "persistentvolumes", "", "legacy"), legacy.clone()).unwrap();
    drop(state);
    let state = Arc::new(ApiState::open(Some(dir.path()), addr.clone(), false)?);
    let server = tokio::spawn(serve_listener(state, listener));
    let volumes = "/api/v1/persistentvolumes";
    let path = format!("{volumes}/legacy");
    let key = "storage.litek8s.dev/local-backing";
    let merge = "application/merge-patch+json";
    assert_eq!(get(&addr, &path).await?.1["metadata"]["annotations"][key], Value::Null);
    let (code, enriched) = call(&addr, "PATCH", &path, merge, r#"{"metadata":{"labels":{"test":"on"}}}"#).await?;
    assert_eq!(code, 200, "{enriched}");
    assert_eq!(enriched["metadata"]["annotations"][key], Value::Null);

    legacy["metadata"] = json!({"name": "fresh", "annotations": {(key): "legacy-runtime"}});
    let (code, fresh) = post(&addr, volumes, legacy.clone()).await?;
    assert_eq!(code, 201, "{fresh}");
    assert_eq!(fresh["metadata"]["annotations"][key], "declared-path");
    legacy["metadata"] = json!({"name": "apply-fresh"});
    let (code, fresh) = call(&addr, "PATCH", &format!("{volumes}/apply-fresh?fieldManager=fixture"),
        "application/apply-patch+yaml", &legacy.to_string()).await?;
    assert_eq!(code, 201, "{fresh}");
    assert_eq!(fresh["metadata"]["annotations"][key], "declared-path");

    let choice = |value: Value| json!({"metadata": {"annotations": {(key): value}}}).to_string();
    let (code, invalid) = call(&addr, "PATCH", &path, merge, &choice(json!("other"))).await?;
    assert_eq!(code, 422, "{invalid}");
    let (code, selected) = call(&addr, "PATCH", &path, merge, &choice(json!("legacy-runtime"))).await?;
    assert_eq!(code, 200, "{selected}");
    assert_eq!(selected["metadata"]["uid"], "original-pv");
    assert_eq!(selected["metadata"]["annotations"][key], "legacy-runtime");

    let (code, invalid) = call(&addr, "PATCH", &path, merge, &choice(json!("declared-path"))).await?;
    assert_eq!(code, 422, "{invalid}");
    let (code, invalid) = call(&addr, "PATCH", &path, "application/json-patch+json",
        r#"[{"op":"remove","path":"/metadata/annotations/storage.litek8s.dev~1local-backing"}]"#).await?;
    assert_eq!(code, 422, "{invalid}");
    let (code, invalid) = call(&addr, "PATCH", &format!("{path}/status"), merge, &choice(Value::Null)).await?;
    assert_eq!(code, 422, "{invalid}");
    let mut put = selected;
    put["metadata"].as_object_mut().unwrap().remove("annotations");
    let (code, invalid) = call(&addr, "PUT", &path, "application/json", &put.to_string()).await?;
    assert_eq!(code, 422, "{invalid}");
    assert_eq!(get(&addr, &path).await?.1["metadata"]["annotations"][key], "legacy-runtime");
    server.abort();
    Ok(())
}

#[tokio::test]
async fn pvc_volume_name_can_only_be_set_once() -> Result<()> {
    let addr = start().await?;
    let claims = "/api/v1/namespaces/default/persistentvolumeclaims";
    let path = format!("{claims}/fixed");
    let (code, claim) = post(&addr, claims, json!({
        "metadata": {"name": "fixed"},
        "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}
    })).await?;
    assert_eq!(code, 201, "{claim}");

    let merge = "application/merge-patch+json";
    let (code, mut assigned) = call(&addr, "PATCH", &path, merge, r#"{"spec":{"volumeName":"disk"}}"#).await?;
    assert_eq!(code, 200, "{assigned}");
    for body in [r#"{"spec":{"volumeName":"elsewhere"}}"#, r#"{"spec":{"volumeName":null}}"#] {
        let (code, status) = call(&addr, "PATCH", &path, merge, body).await?;
        assert_eq!(code, 422, "{status}");
        assert_eq!(status["details"]["causes"][0]["field"], "spec.volumeName");
    }
    assigned["metadata"].as_object_mut().unwrap().remove("resourceVersion");
    assigned["spec"]["volumeName"] = json!("elsewhere");
    let (code, status) = call(&addr, "PUT", &path, "application/json", &assigned.to_string()).await?;
    assert_eq!(code, 422, "{status}");
    let (_, current) = get(&addr, &path).await?;
    assert_eq!(current["spec"]["volumeName"], "disk");
    Ok(())
}

#[tokio::test]
async fn claim_metadata_writes_preserve_the_volume_identity_used_for_reclaim() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(None, addr.clone(), false)?);
    let controllers = tokio::spawn(litek8s::kube::controllers::run(state.clone()));
    let server = tokio::spawn(serve_listener(state, listener));
    let claims = "/api/v1/namespaces/default/persistentvolumeclaims";
    let volumes = "/api/v1/persistentvolumes";
    let key = "storage.litek8s.dev/bound-volume-uid";
    let merge = "application/merge-patch+json";

    for (name, apply) in [("data", false), ("apply-data", true)] {
        let claim = json!({
            "apiVersion": "v1", "kind": "PersistentVolumeClaim",
            "metadata": {"name": name, "annotations": {(key): "injected"}},
            "spec": {"volumeName": "disk", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}},
        });
        let (code, created) = if apply {
            let path = format!("{claims}/{name}?fieldManager=fixture");
            call(&addr, "PATCH", &path, "application/apply-patch+yaml", &claim.to_string()).await?
        } else {
            post(&addr, claims, claim).await?
        };
        assert_eq!(code, 201, "{created}");
        assert!(created["metadata"]["annotations"].get(key).is_none(), "{created}");
    }

    let (code, pv) = post(&addr, volumes, json!({
        "metadata": {"name": "disk"},
        "spec": {
            "accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"},
            "claimRef": {"namespace": "default", "name": "data"},
            "persistentVolumeReclaimPolicy": "Delete",
            "local": {"path": "/var/lib/litek8s/volumes/disk"},
            "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
            ]}]}},
        },
    })).await?;
    assert_eq!(code, 201, "{pv}");
    let uid = &pv["metadata"]["uid"];
    let path = format!("{claims}/data");
    let mut bound = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (_, claim) = get(&addr, &path).await?;
            if claim["status"]["phase"] == "Bound" {
                return Ok::<_, anyhow::Error>(claim);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await??;
    assert_eq!(&bound["metadata"]["annotations"][key], uid);

    let spoofed = json!({"metadata": {"annotations": {(key): "wrong", "example.com/edit": "kept"}}});
    for path in [&path, &format!("{path}/status")] {
        let (code, updated) = call(&addr, "PATCH", path, merge, &spoofed.to_string()).await?;
        assert_eq!(code, 200, "{updated}");
        assert_eq!(&updated["metadata"]["annotations"][key], uid);
        assert_eq!(updated["metadata"]["annotations"]["example.com/edit"], "kept");
        bound = updated;
    }
    bound["metadata"].as_object_mut().unwrap().remove("annotations");
    let (code, omitted) = call(&addr, "PUT", &path, "application/json", &bound.to_string()).await?;
    assert_eq!(code, 200, "{omitted}");
    assert_eq!(&omitted["metadata"]["annotations"][key], uid);

    let (code, deleting) = call(&addr, "DELETE", &format!("{volumes}/disk"), "application/json", "").await?;
    assert!(matches!(code, 200 | 202), "{deleting}");
    let (_, current) = get(&addr, &format!("{volumes}/disk")).await?;
    assert!(current["metadata"]["finalizers"].as_array()
        .is_some_and(|finalizers| finalizers.contains(&json!("kubernetes.io/pv-protection"))));
    assert_eq!(&get(&addr, &path).await?.1["metadata"]["annotations"][key], uid);
    controllers.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn deleting_local_pv_can_switch_to_retain_only_while_protected() -> Result<()> {
    let addr = start().await?;
    let volumes = "/api/v1/persistentvolumes";
    let merge = "application/merge-patch+json";
    let retain = r#"{"spec":{"persistentVolumeReclaimPolicy":"Retain"}}"#;
    for name in ["protected", "reclaiming"] {
        let (code, pv) = post(&addr, volumes, json!({
            "metadata": {"name": name, "annotations": {"pv.kubernetes.io/provisioned-by": "litek8s.dev/local-path"}},
            "spec": {
                "capacity": {"storage": "1Gi"},
                "accessModes": ["ReadWriteOnce"],
                "persistentVolumeReclaimPolicy": "Delete",
                "local": {"path": format!("/var/lib/litek8s/volumes/{name}")},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
                ]}]}}
            }
        })).await?;
        assert_eq!(code, 201, "{pv}");
        let path = format!("{volumes}/{name}");
        let (code, terminating) = call(&addr, "DELETE", &path, "application/json", "").await?;
        assert!(matches!(code, 200 | 202), "{terminating}");
        assert!(terminating["metadata"]["deletionTimestamp"].is_string());
        if name == "protected" {
            let other_change = r#"{"spec":{"persistentVolumeReclaimPolicy":"Retain","storageClassName":"other"}}"#;
            let (code, status) = call(&addr, "PATCH", &path, merge, other_change).await?;
            assert_eq!(code, 400, "{status}");
            let (code, retained) = call(&addr, "PATCH", &path, merge, retain).await?;
            assert_eq!(code, 200, "{retained}");
            assert_eq!(retained["spec"]["persistentVolumeReclaimPolicy"], "Retain");
        } else {
            let remove_protection = r#"{"metadata":{"finalizers":["storage.litek8s.dev/local-volume-reclaim"]}}"#;
            let (code, reclaiming) = call(&addr, "PATCH", &path, merge, remove_protection).await?;
            assert_eq!(code, 200, "{reclaiming}");
            let restore_protection = r#"{"metadata":{"finalizers":["storage.litek8s.dev/local-volume-reclaim","kubernetes.io/pv-protection"]}}"#;
            let (code, status) = call(&addr, "PATCH", &path, merge, restore_protection).await?;
            assert_eq!(code, 422, "{status}");
            assert_eq!(status["details"]["causes"][0]["field"], "metadata.finalizers");
            let (code, status) = call(&addr, "PATCH", &path, merge, retain).await?;
            assert_eq!(code, 400, "{status}");
            let reassign = r#"{"metadata":{"annotations":{"pv.kubernetes.io/provisioned-by":"other.example.com"}}}"#;
            for resource in [path.clone(), format!("{path}/status")] {
                let (code, status) = call(&addr, "PATCH", &resource, merge, reassign).await?;
                assert_eq!(code, 422, "{status}");
                assert!(status["message"].as_str().unwrap_or_default().contains("provisioned-by"));
            }
            let (code, volume) = call(&addr, "PATCH", &path, merge, r#"{"metadata":{"annotations":{"note":"preserved"}}}"#).await?;
            assert_eq!(code, 200, "{volume}");
            assert_eq!(volume["metadata"]["annotations"]["pv.kubernetes.io/provisioned-by"], "litek8s.dev/local-path");
            assert_eq!(volume["metadata"]["annotations"]["note"], "preserved");
        }
    }
    Ok(())
}

#[tokio::test]
async fn local_pv_source_and_existing_affinity_cannot_change() -> Result<()> {
    let addr = start().await?;
    let volumes = "/api/v1/persistentvolumes";
    let path = format!("{volumes}/disk");
    let (code, volume) = post(&addr, volumes, json!({
        "metadata": {"name": "disk"},
        "spec": {
            "capacity": {"storage": "1Gi"},
            "accessModes": ["ReadWriteOnce"],
            "local": {"path": "/srv/original"},
            "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
            ]}]}}
        }
    })).await?;
    assert_eq!(code, 201, "{volume}");

    let merge = "application/merge-patch+json";
    let (code, status) = call(
        &addr, "PATCH", &path, merge, r#"{"spec":{"local":{"path":"/srv/other"}}}"#,
    ).await?;
    assert_eq!(code, 422, "{status}");
    assert_eq!(status["details"]["causes"][0]["field"], "spec.persistentvolumesource");

    let mut relocated = volume.clone();
    relocated["spec"]["nodeAffinity"]["required"]["nodeSelectorTerms"][0]["matchExpressions"][0]["values"] =
        json!(["other-worker"]);
    let (code, status) = call(&addr, "PUT", &path, "application/json", &relocated.to_string()).await?;
    assert_eq!(code, 422, "{status}");
    assert_eq!(status["details"]["causes"][0]["field"], "spec.nodeAffinity");

    let retain_and_reserve = r#"{"spec":{"persistentVolumeReclaimPolicy":"Retain","claimRef":{"namespace":"default","name":"fixed"},"volumeMode":"Filesystem"}}"#;
    let (code, retained) = call(&addr, "PATCH", &path, merge, retain_and_reserve).await?;
    assert_eq!(code, 200, "{retained}");
    assert_eq!(retained["spec"]["local"], volume["spec"]["local"]);
    assert_eq!(retained["spec"]["nodeAffinity"], volume["spec"]["nodeAffinity"]);
    assert_eq!(retained["spec"]["claimRef"]["name"], "fixed");
    assert_eq!(retained["spec"]["persistentVolumeReclaimPolicy"], "Retain");

    let change_mode = r#"{"spec":{"volumeMode":"Block"}}"#;
    let (code, status) = call(&addr, "PATCH", &path, merge, change_mode).await?;
    assert_eq!(code, 422, "{status}");
    assert_eq!(status["details"]["causes"][0]["field"], "spec.volumeMode");

    let provisioner = r#"{"metadata":{"annotations":{"pv.kubernetes.io/provisioned-by":"external.local.example"}}}"#;
    let (code, annotated) = call(&addr, "PATCH", &path, merge, provisioner).await?;
    assert_eq!(code, 200, "{annotated}");
    let (code, status) = call(
        &addr, "PATCH", &path, merge, r#"{"spec":{"local":{"path":"/srv/other"}}}"#,
    ).await?;
    assert_eq!(code, 422, "{status}");
    assert_eq!(status["details"]["causes"][0]["field"], "spec.persistentvolumesource");
    Ok(())
}

#[tokio::test]
async fn custom_scale_uses_discovered_paths_and_rejects_stale_writes() -> Result<()> {
    let addr = start().await?;
    let version = "/apis/scaling.example.test/v1";
    let objects = format!("{version}/namespaces/default/workerpools");
    let target = format!("{objects}/workers");
    let scale_path = format!("{target}/scale");
    let crds = "/apis/apiextensions.k8s.io/v1/customresourcedefinitions";
    let mut crd = json!({
        "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
        "metadata": {"name": "workerpools.scaling.example.test"},
        "spec": {"group": "scaling.example.test", "scope": "Namespaced",
            "names": {"kind": "WorkerPool", "plural": "workerpools"},
            "versions": [{"name": "v1", "served": true, "storage": true,
                "schema": {"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}},
                "subresources": {"status": {}, "scale": {
                    "specReplicasPath": ".spec.capacity.desired",
                    "statusReplicasPath": ".status.capacity.running",
                    "labelSelectorPath": ".status.workloadSelector"
                }}
            }]
        }
    });
    crd["spec"]["versions"][0]["subresources"]["scale"]["specReplicasPath"] = json!(".status.replicas");
    let (code, response) = post(&addr, crds, crd.clone()).await?;
    assert_eq!(code, 422, "{response}");
    crd["spec"]["versions"][0]["subresources"]["scale"]["specReplicasPath"] = json!(".spec.capacity.desired");
    let mut v2 = crd["spec"]["versions"][0].clone();
    v2["name"] = json!("v2");
    v2["storage"] = json!(false);
    v2["subresources"]["scale"]["specReplicasPath"] = json!(".spec.replicas");
    crd["spec"]["versions"].as_array_mut().unwrap().push(v2);
    for name in ["v3", "v4"] {
        crd["spec"]["versions"].as_array_mut().unwrap().push(json!({
            "name":name, "served":true, "storage":false,
            "schema":{"openAPIV3Schema":{"type":"object","x-kubernetes-preserve-unknown-fields":true}}
        }));
    }
    let (code, response) = post(&addr, crds, crd).await?;
    assert_eq!(code, 201, "{response}");
    let (_, discovery) = get(&addr, version).await?;
    assert!(discovery["resources"].as_array().unwrap().iter().any(|r|
        r["name"] == "workerpools/scale" && r["kind"] == "Scale" && r["namespaced"] == true
    ));

    let create = |desired: i64| json!({
        "apiVersion": "scaling.example.test/v1", "kind": "WorkerPool",
        "metadata": {"name": "workers"},
        "spec": {"capacity": {"desired": desired, "pool": "keep"}, "replicas": 100}
    });
    let (code, _) = post(&addr, &objects, json!({
        "apiVersion": "scaling.example.test/v1", "kind": "WorkerPool",
        "metadata": {"name": "workers"}
    })).await?;
    assert_eq!(code, 201);
    assert_eq!(get(&addr, &scale_path).await?.0, 500);
    let (_, before) = get(&addr, &target).await?;
    let missing_replicas = r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"workers"}}"#;
    let (code, response) = call(&addr, "PATCH", &format!("{scale_path}?fieldManager=apply-scale"),
        "application/apply-patch+yaml", missing_replicas).await?;
    assert_eq!(code, 400, "{response}");
    assert!(response["message"].as_str().unwrap().contains(".spec.capacity.desired"));
    assert_eq!(get(&addr, &target).await?.1, before);
    let (code, repaired) = call(&addr, "PATCH", &scale_path, "application/merge-patch+json",
        r#"{"spec":{"replicas":1}}"#).await?;
    assert_eq!(code, 200, "{repaired}");
    assert_eq!(repaired["status"], json!({"replicas": 0, "selector": ""}));
    let status = json!({"status": {"capacity": {"running": 1}, "workloadSelector": "app in (worker,batch),!paused"}});
    let (code, response) = call(&addr, "PATCH", &format!("{target}/status"), "application/merge-patch+json", &status.to_string()).await?;
    assert_eq!(code, 200, "{response}");
    let (_, mut stale) = get(&addr, &scale_path).await?;
    assert_eq!(stale["status"], json!({"replicas": 1, "selector": "app in (worker,batch),!paused"}));
    stale["spec"]["replicas"] = json!(9);

    // A parent edit wins over a stale Scale update.
    let (code, response) = call(&addr, "PATCH", &target, "application/merge-patch+json",
        r#"{"spec":{"capacity":{"pool":"edited"},"replicas":100}}"#).await?;
    assert_eq!(code, 200, "{response}");
    let (code, response) = call(&addr, "PUT", &scale_path, "application/json", &stale.to_string()).await?;
    assert_eq!(code, 409, "{response}");
    let (_, mut current) = get(&addr, &scale_path).await?;
    current["spec"]["replicas"] = json!(2);
    let (code, response) = call(&addr, "PUT", &format!("{scale_path}?fieldManager=scale-test"),
        "application/json", &current.to_string()).await?;
    assert_eq!(code, 200, "{response}");
    let (_, stored) = get(&addr, &target).await?;
    assert_eq!(stored["spec"], json!({"capacity": {"desired": 2, "pool": "edited"}, "replicas": 100}));
    assert_eq!(stored["status"], status["status"]);
    let fields = stored["metadata"]["managedFields"].as_array().unwrap().iter()
        .find(|m| m["manager"] == "scale-test" && m["subresource"] == "scale").unwrap();
    assert_eq!(fields["fieldsV1"], json!({"f:spec": {"f:capacity": {"f:desired": {}}}}));

    for (version, manager) in [("v3", "declared-version"), ("v4", "removed-version")] {
        let path = format!("{}?fieldManager={manager}", target.replace("/v1/", &format!("/{version}/")));
        let patch = json!({"metadata":{"annotations":{(manager): "keep"}}});
        let (code, response) = call(&addr, "PATCH", &path, "application/merge-patch+json", &patch.to_string()).await?;
        assert_eq!(code, 200, "{response}");
    }
    let (code, response) = call(&addr, "PATCH", &format!("{crds}/workerpools.scaling.example.test"),
        "application/json-patch+json", r#"[{"op":"remove","path":"/spec/versions/3"}]"#).await?;
    assert_eq!(code, 200, "{response}");
    let (_, stored) = get(&addr, &target).await?;
    let entries = stored["metadata"]["managedFields"].as_array().unwrap();
    assert!(entries.iter().any(|entry| entry["manager"] == "removed-version"));
    let declared = entries.iter().find(|entry| entry["manager"] == "declared-version").unwrap().clone();

    // The v2 Scale sees v1's ownership of its logical replica field.
    let v2_scale = scale_path.replace("/v1/", "/v2/");
    let apply = format!("{v2_scale}?fieldManager=apply-scale");
    let config = "apiVersion: autoscaling/v1
kind: Scale
metadata: {name: workers}
spec: {replicas: 6}";
    let (code, conflict) = call(&addr, "PATCH", &apply, "application/apply-patch+yaml", config).await?;
    assert_eq!(code, 409, "{conflict}");
    assert_eq!(conflict["details"]["causes"][0]["field"], ".spec.replicas");
    assert!(conflict["message"].as_str().unwrap().contains("scale-test"));
    let (code, updated) = call(&addr, "PATCH", &format!("{apply}&force=true"), "application/apply-patch+yaml", config).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["spec"]["replicas"], 6);
    let (_, stored) = get(&addr, &target).await?;
    let entries = stored["metadata"]["managedFields"].as_array().unwrap();
    assert!(entries.contains(&declared));
    assert!(!entries.iter().any(|entry| entry["manager"] == "removed-version"));
    assert!(!entries.iter().any(|entry| entry["manager"] == "scale-test"));
    let applied = entries.iter().find(|entry| entry["manager"] == "apply-scale").unwrap();
    assert_eq!(applied["apiVersion"], "scaling.example.test/v2");
    assert_eq!(applied["operation"], "Apply");
    assert_eq!(applied["subresource"], "scale");
    assert_eq!(applied["fieldsV1"], json!({"f:spec":{"f:replicas":{}}}));
    assert!(entries.iter().any(|entry| entry["apiVersion"] == "scaling.example.test/v1"
        && entry["fieldsV1"].pointer("/f:spec/f:replicas").is_some()
        && entry["fieldsV1"].pointer("/f:spec/f:capacity/f:pool").is_some()));
    assert_eq!(stored["spec"]["capacity"], json!({"desired":2,"pool":"edited"}));

    // Omitting a previously owned replica field prunes it to the Scale default.
    let (code, pruned) = call(&addr, "PATCH", &apply, "application/apply-patch+yaml", missing_replicas).await?;
    assert_eq!(code, 200, "{pruned}");
    assert_eq!(pruned["spec"]["replicas"], 0);
    assert!(!get(&addr, &target).await?.1["metadata"]["managedFields"].as_array().unwrap()
        .iter().any(|entry| entry["manager"] == "apply-scale"));

    let (code, response) = call(&addr, "DELETE", &target, "application/json", "{}").await?;
    assert_eq!(code, 200, "{response}");
    let (code, replacement) = post(&addr, &objects, create(3)).await?;
    assert_eq!(code, 201, "{replacement}");
    assert_ne!(replacement["metadata"]["uid"], current["metadata"]["uid"]);
    // A UID alone can also pin an update to the old object.
    current["metadata"].as_object_mut().unwrap().remove("resourceVersion");
    let (code, response) = call(&addr, "PUT", &scale_path, "application/json", &current.to_string()).await?;
    assert_eq!(code, 409, "{response}");
    assert_eq!(get(&addr, &scale_path).await?.1["spec"]["replicas"], 3);
    Ok(())
}


#[tokio::test]
async fn builtin_scale_apply_conflicts_forces_and_shares_ownership() -> Result<()> {
    let addr = start().await?;
    let deployments = "/apis/apps/v1/namespaces/default/deployments";
    let target = format!("{deployments}/ssa");
    let scale = format!("{target}/scale");
    let (code, deployment) = post(&addr, &format!("{deployments}?fieldManager=parent"), json!({
        "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "ssa"},
        "spec": {
            "replicas": 2,
            "selector": {"matchLabels": {"app":"ssa"}},
            "template": {"metadata":{"labels":{"app":"ssa"}},"spec":{"containers":[{"name":"web","image":"nginx"}]}}
        }
    })).await?;
    assert_eq!(code, 201, "{deployment}");

    let yaml = |replicas| format!("apiVersion: autoscaling/v1
kind: Scale
metadata: {{name: ssa}}
spec: {{replicas: {replicas}}}");
    let media = "application/apply-patch+yaml";
    let apply = format!("{scale}?fieldManager=scale-owner");
    let (code, conflict) = call(&addr, "PATCH", &apply, media, &yaml(5)).await?;
    assert_eq!(code, 409, "{conflict}");
    assert_eq!(conflict["details"]["causes"][0]["field"], ".spec.replicas");
    assert!(conflict["message"].as_str().unwrap().contains("parent"));

    let force = format!("{apply}&force=true");
    let (code, preview) = call(&addr, "PATCH", &format!("{force}&dryRun=All"), media, &yaml(5)).await?;
    assert_eq!(code, 200, "{preview}");
    assert_eq!(preview["spec"]["replicas"], 5);
    assert_eq!(get(&addr, &target).await?.1["metadata"]["managedFields"], deployment["metadata"]["managedFields"]);

    let (code, result) = call(&addr, "PATCH", &force, media, &yaml(5)).await?;
    assert_eq!(code, 200, "{result}");
    let coowner = format!("{scale}?fieldManager=coowner");
    let (code, same) = call(&addr, "PATCH", &coowner, media, &yaml(5)).await?;
    assert_eq!(code, 200, "{same}");
    let (_, stored) = get(&addr, &target).await?;
    let fields = stored["metadata"]["managedFields"].as_array().unwrap();
    for manager in ["scale-owner", "coowner"] {
        let entry = fields.iter().find(|entry| entry["manager"] == manager).unwrap();
        assert_eq!(entry["operation"], "Apply");
        assert_eq!(entry["subresource"], "scale");
        assert_eq!(entry["fieldsV1"], json!({"f:spec":{"f:replicas":{}}}));
    }
    let parent = fields.iter().find(|entry| entry["manager"] == "parent").unwrap();
    assert!(parent["fieldsV1"].pointer("/f:spec/f:replicas").is_none());
    assert!(parent["fieldsV1"].pointer("/f:spec/f:template").is_some());

    let omit = "apiVersion: autoscaling/v1
kind: Scale
metadata: {name: ssa}";
    let (code, omitted) = call(&addr, "PATCH", &coowner, media, omit).await?;
    assert_eq!(code, 200, "{omitted}");
    assert_eq!(omitted["spec"]["replicas"], 5);
    let (code, omitted) = call(&addr, "PATCH", &apply, media, omit).await?;
    assert_eq!(code, 200, "{omitted}");
    assert_eq!(omitted["spec"]["replicas"], 0);
    Ok(())
}

#[tokio::test]
async fn pod_resize_discovery_and_authorization_use_the_subresource() -> Result<()> {
    let (addr, admin, _) = start_authorized(litek8s::kube::rbac::Mode::Rbac).await?;
    let token = sa_token(&addr, &admin, "default", "resize-client", &[]).await?;
    let admin = bearer(&admin);
    let client = bearer(&token);
    let admin = [("Authorization", admin.as_str())];
    let client = [("Authorization", client.as_str())];
    let (code, discovery) = call_as(&addr, "GET", "/api/v1", &admin, None).await?;
    assert_eq!(code, 200, "{discovery}");
    let verbs = json!(["get", "patch", "update"]);
    assert!(discovery["resources"].as_array().unwrap().iter().any(|r| {
        r["name"] == "pods/resize" && r["kind"] == "Pod" && r["verbs"] == verbs && r["namespaced"] == true
    }));
    let aggregated = [admin[0], ("Accept", "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList")];
    let (code, discovery) = call_as(&addr, "GET", "/api", &aggregated, None).await?;
    assert_eq!(code, 200, "{discovery}");
    assert!(discovery["items"].as_array().unwrap().iter()
        .flat_map(|g| g["versions"].as_array().into_iter().flatten())
        .flat_map(|v| v["resources"].as_array().into_iter().flatten())
        .filter(|r| r["resource"] == "pods")
        .flat_map(|r| r["subresources"].as_array().into_iter().flatten())
        .any(|s| s["subresource"] == "resize" && s["verbs"] == verbs
            && s["responseKind"] == json!({"group":"", "version":"v1", "kind":"Pod"})), "{discovery}");

    let role_path = "/apis/rbac.authorization.k8s.io/v1/namespaces/default/roles";
    let bindings_path = "/apis/rbac.authorization.k8s.io/v1/namespaces/default/rolebindings";
    let role = |name, resource| json!({"metadata": {"name": name}, "rules": [
        {"apiGroups": [""], "resources": [resource], "verbs": ["get", "patch", "update"]},
    ]});
    assert_eq!(call_as(&addr, "POST", role_path, &admin, Some(role("parent", "pods"))).await?.0, 201);
    let bind = |name| json!({"metadata": {"name": name},
        "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": name},
        "subjects": [{"kind": "ServiceAccount", "name": "resize-client", "namespace": "default"}]});
    assert_eq!(call_as(&addr, "POST", bindings_path, &admin, Some(bind("parent"))).await?.0, 201);

    let pods = "/api/v1/namespaces/default/pods";
    let parent = "/api/v1/namespaces/default/pods/scale-app";
    let resize = "/api/v1/namespaces/default/pods/scale-app/resize";
    let spec = json!({"apiVersion":"v1", "kind":"Pod", "metadata":{"name":"scale-app"},
        "spec":{"containers":[{"name":"main","image":"nginx","resources":{"requests":{"cpu":"20m","memory":"35Mi"}}}]}});
    let (code, mut pod) = call_as(&addr, "POST", pods, &admin, Some(spec)).await?;
    assert_eq!(code, 201, "{pod}");
    assert_eq!(pod["metadata"]["generation"], 1);
    assert_eq!(call_as(&addr, "GET", parent, &client, None).await?.0, 200);
    for method in ["GET", "PATCH", "PUT"] {
        let (code, denied) = call_as(&addr, method, resize, &client, None).await?;
        assert_eq!(code, 403, "{method}: {denied}");
        assert!(denied["message"].as_str().is_some_and(|msg| msg.contains("pods/resize")), "{denied}");
    }

    assert_eq!(call_as(&addr, "POST", role_path, &admin, Some(role("resize", "pods/resize"))).await?.0, 201);
    assert_eq!(call_as(&addr, "POST", bindings_path, &admin, Some(bind("resize"))).await?.0, 201);
    pod["spec"]["containers"][0]["resources"]["requests"] = json!({"cpu":"25m", "memory":"40Mi"});
    pod["spec"]["containers"][0]["image"] = json!("different:test");
    pod["metadata"]["labels"] = json!({"injected": "label"});
    pod["status"] = json!({"phase": "Failed"});
    let stale = pod.clone();
    let (code, updated) = call_as(&addr, "PUT", resize, &client, Some(pod)).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["metadata"]["generation"], 2);
    assert_eq!(updated["spec"]["containers"][0]["resources"]["requests"], json!({"cpu":"25m", "memory":"40Mi"}));
    assert_eq!(updated["spec"]["containers"][0]["image"], "nginx");
    assert_ne!(updated["status"]["phase"], "Failed");
    assert!(updated["metadata"].get("labels").is_none());
    assert_eq!(call_as(&addr, "GET", parent, &client, None).await?, call_as(&addr, "GET", resize, &client, None).await?);
    assert_eq!(call_as(&addr, "PUT", resize, &client, Some(stale)).await?.0, 409);
    let body = json!({"spec":{"containers":[{"name":"main","resources":{"requests":{"cpu":"0.03"}}}]}});
    let (code, patched) = call_as(&addr, "PATCH", resize, &client, Some(body)).await?;
    assert_eq!(code, 200, "{patched}");
    assert_eq!(patched["metadata"]["generation"], 3);
    Ok(())
}

async fn resize_worker(addr: &str) -> Result<()> {
    let (code, node) = post(addr, "/api/v1/nodes", json!({"metadata":{"name":"worker"}})).await?;
    assert_eq!(code, 201, "{node}");
    let status = json!({"status":{"allocatable":{"cpu":"1","memory":"512Mi"}}});
    let (code, node) = call(addr, "PATCH", "/api/v1/nodes/worker/status",
        "application/merge-patch+json", &status.to_string()).await?;
    assert_eq!(code, 200, "{node}");
    Ok(())
}

#[tokio::test]
async fn pod_resize_rejects_order_only_strategic_patch_and_reports_each_position() -> Result<()> {
    let addr = start().await?;
    let pods = "/api/v1/namespaces/default/pods";
    let pod = json!({"metadata":{"name":"app"}, "spec":{"containers":[
        {"name":"one","image":"nginx","resources":{"requests":{"cpu":"20m"}}},
        {"name":"two","image":"nginx","resources":{"requests":{"cpu":"20m"}}}
    ]}});
    let (code, original) = post(&addr, pods, pod).await?;
    assert_eq!(code, 201, "{original}");
    let patch = json!({"spec":{"$setElementOrder/containers":[{"name":"two"},{"name":"one"}]}});
    let (code, denied) = call(&addr, "PATCH", &format!("{pods}/app/resize"),
        "application/strategic-merge-patch+json", &patch.to_string()).await?;
    assert_eq!(code, 422, "{denied}");
    let error = "Forbidden: containers may not be renamed or reordered on resize";
    assert!(denied["message"].as_str().unwrap().contains(&format!(
        "spec.containers[0].name: {error}, spec.containers[1].name: {error}"
    )), "{denied}");
    for i in 0..2 {
        assert_eq!(denied["details"]["causes"][i]["field"], format!("spec.containers[{i}].name"));
    }
    assert_eq!(get(&addr, &format!("{pods}/app")).await?.1, original);
    Ok(())
}

#[tokio::test]
async fn pod_resize_checks_node_capacity_without_charging_other_pods() -> Result<()> {
    let addr = start().await?;
    resize_worker(&addr).await?;
    let pods = "/api/v1/namespaces/default/pods";
    let resize = format!("{pods}/app/resize");
    let media = "application/strategic-merge-patch+json";
    for name in ["other", "app"] {
        let pod = json!({"metadata":{"name":name}, "spec":{"nodeName":"worker","containers":[
            {"name":"c1","image":"nginx","resources":{"requests":{"cpu":"200m","memory":"64Mi"}}},
            {"name":"c2","image":"nginx","resources":{"requests":{"cpu":"200m","memory":"64Mi"}}}
        ]}});
        assert_eq!(post(&addr, pods, pod).await?.0, 201);
    }
    let patch = |cpu, memory| json!({"spec":{"containers":[
        {"name":"c1","resources":{"requests":{"cpu":cpu,"memory":memory}}}
    ]}}).to_string();
    let original = get(&addr, &resize).await?.1;
    for (cpu, memory, resource) in [("801m", "448Mi", "cpu"), ("800m", "449Mi", "memory")] {
        let (code, denied) = call(&addr, "PATCH", &resize, media, &patch(cpu, memory)).await?;
        assert_eq!(code, 403, "{denied}");
        assert_eq!(denied["reason"], "Forbidden");
        assert_eq!(denied["details"]["causes"][0]["reason"], "NodeCapacity");
        assert!(denied["message"].as_str().unwrap().contains(
            &format!("node didn't have enough allocatable resources: {resource},")), "{denied}");
        assert_eq!(get(&addr, &resize).await?.1, original);
    }
    // Fits the node alone. Other Pods can defer actuation but cannot bar admission.
    let (code, accepted) = call(&addr, "PATCH", &resize, media, &patch("800m", "448Mi")).await?;
    assert_eq!(code, 200, "{accepted}");
    Ok(())
}

#[tokio::test]
async fn pod_resize_reports_single_limit_range_error_for_equal_request_and_limit() -> Result<()> {
    let addr = start().await?;
    let range = json!({"metadata":{"name":"bounds"},"spec":{"limits":[{"type":"Container",
        "min":{"cpu":"50m","memory":"50Mi"}, "max":{"cpu":"500m","memory":"500Mi"}
    }]}});
    assert_eq!(post(&addr, "/api/v1/namespaces/default/limitranges", range).await?.0, 201);
    let pod = json!({"metadata":{"name":"app"},"spec":{"containers":[
        {"name":"c1","image":"nginx","resources":{
            "requests":{"cpu":"100m","memory":"100Mi"},"limits":{"cpu":"100m","memory":"100Mi"}
        }}
    ]}});
    let (code, original) = post(&addr, "/api/v1/namespaces/default/pods", pod).await?;
    assert_eq!(code, 201, "{original}");
    let resize = "/api/v1/namespaces/default/pods/app/resize";
    for (resource, amount, detail) in [
        ("cpu", "600m", "maximum cpu usage per Container is 500m, but limit is 600m"),
        ("memory", "750Mi", "maximum memory usage per Container is 500Mi, but limit is 750Mi"),
        ("cpu", "10m", "minimum cpu usage per Container is 50m, but request is 10m"),
        ("memory", "10Mi", "minimum memory usage per Container is 50Mi, but request is 10Mi"),
    ] {
        let body = json!({"spec":{"containers":[{"name":"c1","resources":{
            "requests":{(resource):amount},"limits":{(resource):amount}
        }}]}});
        let (code, denied) = call(&addr, "PATCH", resize, "application/strategic-merge-patch+json", &body.to_string()).await?;
        assert_eq!(code, 403, "{denied}");
        assert_eq!(denied["message"], format!(r#"pods "app" is forbidden: {detail}"#));
        assert_eq!(get(&addr, resize).await?.1, original);
    }
    Ok(())
}

#[tokio::test]
async fn pod_resize_budget_admission_preserves_identity_and_validates_combined_patch() -> Result<()> {
    let addr = start().await?;
    resize_worker(&addr).await?;
    let pods = "/api/v1/namespaces/default/pods";
    let media = "application/strategic-merge-patch+json";
    for (name, initial) in [("existing", json!({"requests":{"cpu":"200m"}})), ("added", json!({}))] {
        let pod = json!({"metadata":{"name":name}, "spec":{"nodeName":"worker","resources":initial,
            "containers":[{"name":"app","image":"nginx","resources":{"requests":{"cpu":"100m"}}}]}});
        let (code, original) = post(&addr, pods, pod).await?;
        assert_eq!(code, 201, "{original}");
        let resize = format!("{pods}/{name}/resize");
        let body = json!({"spec":{"resources":{"requests":{"cpu":"300m"}}}});
        let (code, updated) = call(&addr, "PATCH", &resize, media, &body.to_string()).await?;
        assert_eq!(code, 200, "{updated}");
        assert_eq!(updated["metadata"]["uid"], original["metadata"]["uid"]);
        assert_eq!(updated["metadata"]["generation"], 2);
        assert_eq!(updated["spec"]["resources"]["requests"]["cpu"], "300m");
        assert_eq!(updated["status"]["allocatedResources"]["cpu"], if name == "existing" { "200m" } else { "100m" });
        let same = json!({"spec":{"resources":{"requests":{"cpu":"0.3"}}}});
        let (code, unchanged) = call(&addr, "PATCH", &resize, media, &same.to_string()).await?;
        assert_eq!(code, 200, "{unchanged}");
        assert_eq!(unchanged["metadata"]["generation"], 2);
        for (spec, expected) in [
            (json!({"resources":{"requests":{"cpu":"50m"}}}), 422),
            (json!({"resources":{"requests":{"cpu":null}}}), 422),
            (json!({"resources":{"requests":{"cpu":"2"}}}), 403),
            (json!({"resources":{"requests":{"cpu":"-1m"}}}), 422),
            (json!({"resources":{"requests":{"cpu":"100m","example.com/device":"1"}}}), 422),
            (json!({"resources":{"limits":{"cpu":"200m"}}}), 422),
            (json!({"resources":{"limits":{"cpu":"300m","memory":"64Mi"}}}), 422),
            (json!({"resources":{"limits":{"cpu":"400m"}},"containers":[{"name":"app","resources":{"limits":{"cpu":"500m"}}}]}), 422),
        ] {
            let (code, denied) = call(&addr, "PATCH", &resize, media, &json!({"spec":spec}).to_string()).await?;
            assert_eq!(code, expected, "{denied}");
            assert_eq!(get(&addr, &resize).await?.1["spec"], updated["spec"]);
        }
        let combined = json!({"spec":{"resources":{"limits":{"memory":"64Mi"},"requests":{"cpu":"500m"}},
            "containers":[{"name":"app","image":"ignored","resources":{"requests":{"cpu":"400m","memory":"8Mi"}}}]}});
        let (code, result) = call(&addr, "PATCH", &resize, media, &combined.to_string()).await?;
        assert_eq!(code, 200, "{result}");
        assert_eq!(result["metadata"]["generation"], 3);
        assert_eq!(result["spec"]["containers"][0]["image"], "nginx");
        assert_eq!(result["spec"]["resources"]["requests"]["memory"], "8Mi");
        assert_eq!(result["status"]["allocatedResources"], updated["status"]["allocatedResources"]);
    }
    Ok(())
}

#[tokio::test]
async fn pod_resize_budget_respects_quota_limit_ranges_and_runtime() -> Result<()> {
    let addr = start().await?;
    resize_worker(&addr).await?;
    let ns = "/api/v1/namespaces/default";
    let media = "application/merge-patch+json";
    let resize = format!("{ns}/pods/app/resize");
    let patch = |cpu: &str, limit: &str| json!({"spec":{"resources":{
        "requests":{"cpu":cpu},"limits":{"cpu":limit}
    }}}).to_string();
    let pod = json!({"metadata":{"name":"app"},"spec":{"nodeName":"worker",
        "resources":{"requests":{"cpu":"100m"},"limits":{"cpu":"200m"}},
        "containers":[{"name":"app","image":"nginx"}]}});
    assert_eq!(post(&addr, &format!("{ns}/pods"), pod).await?.0, 201);
    let quota = json!({"metadata":{"name":"budget"},"spec":{"hard":{"requests.cpu":"300m"}}});
    assert_eq!(post(&addr, &format!("{ns}/resourcequotas"), quota).await?.0, 201);
    let range = json!({"metadata":{"name":"bounds"},"spec":{"limits":[{
        "type":"Pod","min":{"cpu":"50m"},"max":{"cpu":"500m"},"maxLimitRequestRatio":{"cpu":"4"}
    }]}});
    assert_eq!(post(&addr, &format!("{ns}/limitranges"), range).await?.0, 201);
    for (cpu, limit, cause) in [
        ("400m", "400m", "quota"), ("40m", "100m", "minimum"),
        ("200m", "600m", "maximum"), ("100m", "500m", "ratio"),
    ] {
        let (code, denied) = call(&addr, "PATCH", &resize, media, &patch(cpu, limit)).await?;
        assert_eq!(code, 403, "{denied}");
        assert!(denied["message"].as_str().unwrap().contains(cause), "{denied}");
    }
    let (code, resized) = call(&addr, "PATCH", &resize, media, &patch("300m", "500m")).await?;
    assert_eq!(code, 200, "{resized}");
    let runtime = json!({"status":{"nodeInfo":{"containerRuntimeVersion":"containerd://2.0"}}});
    assert_eq!(call(&addr, "PATCH", "/api/v1/nodes/worker/status", media, &runtime.to_string()).await?.0, 200);
    let (code, denied) = call(&addr, "PATCH", &resize, media, &patch("200m", "300m")).await?;
    assert_eq!(code, 403, "{denied}");
    assert_eq!(denied["details"]["causes"][0]["reason"], "UnsupportedPlatform");
    Ok(())
}

#[tokio::test]
async fn pod_resize_strategic_patch_updates_only_container_cpu_and_memory() -> Result<()> {
    let addr = start().await?;
    resize_worker(&addr).await?;
    let pods = "/api/v1/namespaces/default/pods";
    let resize = "/api/v1/namespaces/default/pods/app/resize";
    let parent = "/api/v1/namespaces/default/pods/app";
    let strategic = "application/strategic-merge-patch+json";
    let pod = json!({"metadata":{"name":"app","labels":{"keep":"true"}}, "spec":{"nodeName":"worker","containers":[
        {"name":"c1","image":"nginx","resources":{"requests":{"cpu":"20m"}}},
        {"name":"c2","image":"nginx","resources":{"requests":{"memory":"35Mi"}}},
        {"name":"c3","image":"nginx","resources":{"requests":{"cpu":"20m","memory":"35Mi"}}},
        {"name":"c4","image":"nginx","resources":{"requests":{"cpu":"20m"}}},
        {"name":"c5","image":"nginx","resources":{"requests":{"memory":"35Mi"}}},
        {"name":"tiny","image":"nginx","resources":{"requests":{"cpu":"2m"},"limits":{"cpu":"10m"}}},
    ]}});
    assert_eq!(post(&addr, pods, pod).await?.0, 201);
    let body = json!({"spec":{"containers":[
        {"name":"c1","resources":{"requests":{"cpu":"25m"},"limits":{"cpu":"35m"}}},
        {"name":"c2","resources":{"requests":{"memory":"30Mi"},"limits":{"memory":"45Mi"}}},
        {"name":"c3","resources":{"requests":{"memory":"30Mi"}}},
        {"name":"c4","resources":{"requests":{"cpu":"15m","memory":"35Mi"}}},
        {"name":"c5","resources":{"requests":{"cpu":"20m","memory":"40Mi"}}},
        {"name":"tiny","resources":{"requests":{"cpu":"1m"},"limits":{"cpu":"5m"}}},
    ]}});
    let (code, resized) = call(&addr, "PATCH", resize, strategic, &body.to_string()).await?;
    assert_eq!(code, 200, "{resized}");
    assert_eq!(resized["metadata"]["generation"], 2);
    assert_eq!(resized["spec"]["containers"][1]["resources"], json!({"requests":{"memory":"30Mi"},"limits":{"memory":"45Mi"}}));
    assert_eq!(resized["spec"]["containers"][2]["resources"]["requests"], json!({"cpu":"20m","memory":"30Mi"}));
    assert_eq!(resized["spec"]["containers"][5]["resources"]["requests"]["cpu"], "1m");
    assert_eq!(resized["status"]["containerStatuses"][0]["allocatedResources"], json!({"cpu":"20m"}));

    let same = json!({"spec":{"containers":[{"name":"tiny","resources":{"requests":{"cpu":"0.001"},"limits":{"cpu":"5e-3"}}}]}});
    let (code, same) = call(&addr, "PATCH", resize, strategic, &same.to_string()).await?;
    assert_eq!(code, 200, "{same}");
    assert_eq!(same["metadata"]["generation"], 2);
    assert_eq!(same["spec"]["containers"][5]["resources"], resized["spec"]["containers"][5]["resources"]);

    for (change, want) in [
        (json!({"resources":{"requests":{"cpu":"36m"}}}), "less than or equal to cpu limit"),
        (json!({"resources":{"requests":{"cpu":"-1m"}}}), "non-negative resource quantity"),
        (json!({"resources":{"limits":{"cpu":null}}}), "resource limits cannot be removed"),
        (json!({"resources":{"requests":{"example.com/device":"1"}}}), "only cpu and memory resources are mutable"),
        (json!({"resizePolicy":[{"resourceName":"cpu","restartPolicy":"RestartContainer"}]}), "resizePolicy is immutable"),
        (json!({"$patch":"delete"}), "containers may not be added, removed, reordered, or renamed"),
    ] {
        let mut change = change;
        change["name"] = json!("c1");
        let body = json!({"spec":{"containers":[change]}});
        let (code, invalid) = call(&addr, "PATCH", resize, strategic, &body.to_string()).await?;
        assert_eq!(code, 422, "{invalid}");
        assert!(invalid["message"].as_str().unwrap().contains(want), "{invalid}");
    }
    let body = json!({"spec":{"containers":[{"name":"c1","resources":{"requests":{"cpu":"30m"}}}]}});
    assert_eq!(call(&addr, "PATCH", parent, strategic, &body.to_string()).await?.0, 422);
    assert_eq!(get(&addr, parent).await?.1["spec"], resized["spec"]);
    Ok(())
}

#[tokio::test]
async fn authentication_reload_follows_replacement_and_keeps_the_last_valid_policy() -> Result<()> {
    use std::os::unix::fs::symlink;
    use tokio::time::{sleep, timeout};

    let root = tempfile::tempdir()?;
    let kubeconfig = root.path().join("kubeconfig");
    let config = root.path().join("auth.yaml");
    let first = root.path().join("first");
    let next = root.path().join("next");
    let previous = root.path().join("previous");
    let document = |public: bool| {
        let mut paths = vec![json!({"path": "/readyz"})];
        if public { paths.push(json!({"path": "/version"})); }
        json!({
            "apiVersion":"apiserver.config.k8s.io/v1beta1", "kind":"AuthenticationConfiguration",
            "anonymous":{"enabled":true, "conditions": paths}
        }).to_string()
    };
    std::fs::write(&first, document(true))?;
    symlink(&first, &config)?;
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_litek8s"))
        .kill_on_drop(true)
        .env("LITEK8S_HOME", root.path().join("home"))
        .args(["apiserver", "--listen", "127.0.0.1:0", "--no-node", "--no-cluster-dns",
            "--no-observability", "--in-cluster-port", "0", "--allow-http"])
        .arg("--authentication-config").arg(&config)
        .arg("--data-dir").arg(root.path().join("state"))
        .arg("--kubeconfig").arg(&kubeconfig)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let addr = wait_cli_server(&kubeconfig).await?;
    let bound = Duration::from_secs(if cfg!(target_os = "linux") { 2 } else { 7 });
    let status = async |expected| -> Result<()> {
        timeout(bound, async {
            loop {
                if get(&addr, "/version").await?.0 == expected { return Ok(()); }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("anonymous access did not converge")?
    };
    let failed = async |lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStderr>>| -> Result<()> {
        timeout(bound, async {
            while let Some(line) = lines.next_line().await? {
                if line.contains("invalid authentication configuration reload") { return Ok(()); }
            }
            anyhow::bail!("API server exited before reporting a failed reload")
        }).await.context("missing authentication reload error")?
    };
    status(200).await?;
    std::fs::write(&first, document(false))?;
    status(401).await?;
    std::fs::write(&next, "invalid")?;
    std::fs::rename(&next, &first)?;
    failed(&mut stderr).await?;
    assert_eq!(get(&addr, "/version").await?.0, 401);
    std::fs::write(&previous, document(true))?;
    symlink(&previous, &next)?;
    std::fs::rename(&next, &config)?;
    status(200).await?;
    std::fs::remove_file(&previous)?;
    failed(&mut stderr).await?;
    assert_eq!(get(&addr, "/version").await?.0, 200);
    std::fs::write(&previous, document(false))?;
    status(401).await?;
    server.kill().await?;
    Ok(())
}

#[tokio::test]
async fn fresh_plugin_policy_survives_restart_and_legacy_state_stays_opt_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    let kubeconfig = root.path().join("kubeconfig");
    let state = root.path().join("state");
    for (i, (flags, expected)) in [
        (&[][..], true),
        (&["--disable-csi", "--disable-dra"][..], false),
        (&[][..], true),
        (&[][..], false),
        (&["--enable-dra", "--enable-csi"][..], true),
        (&[][..], false),
    ].into_iter().enumerate() {
        if i == 3 { std::fs::remove_file(state.join("server-plugin-defaults"))?; }
        let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_litek8s"))
            .kill_on_drop(true)
            .env("LITEK8S_HOME", root.path().join("home"))
            .args(["apiserver", "--listen", "127.0.0.1:0", "--no-node", "--no-cluster-dns",
                "--no-observability", "--in-cluster-port", "0", "--allow-http", "--authorization-mode", "AlwaysAllow"])
            .args(flags)
            .arg("--data-dir").arg(&state)
            .arg("--kubeconfig").arg(&kubeconfig)
            .stdout(std::process::Stdio::null())
            .spawn()?;
        let addr = wait_cli_server(&kubeconfig).await?;
        let (code, modes) = get(&addr, "/litek8s/v1/integrations").await?;
        assert_eq!(code, 200);
        assert_eq!(modes["enableDra"], expected, "iteration {i}");
        assert_eq!(modes["enableCsi"], expected, "iteration {i}");
        assert!(!state.join("node-agent").exists());
        server.kill().await?;
        std::fs::remove_file(&kubeconfig)?;
    }
    Ok(())
}

#[tokio::test]
async fn dra_v1_external_allocation_survives_restart_with_scheduling_disabled() -> Result<()> {
    let root = tempfile::tempdir()?;
    let kubeconfig = root.path().join("kubeconfig");
    let spawn = || {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_litek8s"))
            .kill_on_drop(true)
            .env("LITEK8S_HOME", root.path().join("home"))
            .args(["apiserver", "--disable-dra", "--listen", "127.0.0.1:0", "--no-node", "--no-cluster-dns",
                "--no-observability", "--in-cluster-port", "0", "--allow-http", "--authorization-mode", "AlwaysAllow"])
            .arg("--data-dir").arg(root.path().join("state"))
            .arg("--kubeconfig").arg(&kubeconfig)
            .stdout(std::process::Stdio::null())
            .spawn()
    };
    let mut server = spawn()?;
    let addr = wait_cli_server(&kubeconfig).await?;
    let collection = "/apis/resource.k8s.io/v1/namespaces/default/resourceclaims";
    let item = format!("{collection}/external");
    let (code, created) = post(&addr, collection, json!({
        "apiVersion": "resource.k8s.io/v1", "kind": "ResourceClaim", "metadata": {"name": "external"},
        "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "dra.example.com"}}]}},
    })).await?;
    assert_eq!(code, 201, "{created}");
    let status = json!({
        "allocation": {"devices": {"results": [{"request": "gpu", "driver": "dra.example.com", "pool": "pool", "device": "gpu0"}]}},
        "reservedFor": [{"resource": "pods", "name": "consumer", "uid": "external-consumer"}],
    });
    let (code, allocated) = call(&addr, "PATCH", &format!("{item}/status"), "application/merge-patch+json",
        &json!({"status": status}).to_string()).await?;
    assert_eq!(code, 200, "{allocated}");
    let (code, marked) = call(&addr, "PATCH", &item, "application/merge-patch+json",
        r#"{"metadata":{"labels":{"origin":"external"}}}"#).await?;
    assert_eq!(code, 200, "{marked}");
    assert!(marked.pointer("/metadata/finalizers").is_none());
    server.kill().await?;
    std::fs::remove_file(&kubeconfig)?;

    let mut restarted = spawn()?;
    let addr = wait_cli_server(&kubeconfig).await?;
    let (code, read) = get(&addr, &item).await?;
    assert_eq!(code, 200, "{read}");
    assert_eq!(read["status"], allocated["status"]);
    assert_eq!(get(&addr, "/litek8s/v1/integrations").await?.1["enableDra"], false);
    restarted.kill().await?;
    Ok(())
}

#[tokio::test]
async fn dra_v1_crud_is_available_without_a_driver() -> Result<()> {
    let addr = start().await?;
    let root = "/apis/resource.k8s.io/v1";
    let group = get(&addr, "/apis/resource.k8s.io").await?.1;
    assert_eq!(group["preferredVersion"]["version"], "v1");
    assert_eq!(get(&addr, "/apis/resource.k8s.io/v1beta1").await?.0, 404);
    let resources = get(&addr, root).await?.1;
    let resources: Vec<_> = resources["resources"].as_array().unwrap().iter()
        .map(|entry| entry["name"].as_str().unwrap()).collect();
    assert_eq!(resources.len(), 7);

    let request = json!({"name": "req-0", "exactly": {"deviceClassName": "dra.example.com"}});
    let claim = json!({"devices": {"requests": [request]}});
    let cases = [
        ("deviceclasses", "DeviceClass", json!({"selectors": [{"cel": {"expression": "false"}}]}),
            json!({"spec": {"selectors": [{"cel": {"expression": "1 == 0"}}]}})),
        ("devicetaintrules", "DeviceTaintRule", json!({"taint": {"key": "testing", "effect": "None"}}),
            json!({"spec": {"taint": {"effect": "NoExecute"}}})),
        ("namespaces/default/resourceclaims", "ResourceClaim", claim.clone(),
            json!({"metadata": {"labels": {"patched": "yes"}}})),
        ("namespaces/default/resourceclaimtemplates", "ResourceClaimTemplate", json!({"spec": claim}),
            json!({"metadata": {"labels": {"patched": "yes"}}})),
        ("resourceslices", "ResourceSlice", json!({
            "driver": "dra.example.com", "pool": {"name": "cluster", "generation": 1, "resourceSliceCount": 1},
            "nodeName": "no-such-node"
        }), json!({"spec": {"devices": [{"name": "device-0"}]}})),
    ];
    for (resource, kind, spec, patch) in cases {
        let plural = resource.rsplit('/').next().unwrap();
        assert!(resources.contains(&plural));
        let path = format!("{root}/{resource}");
        let mut body = json!({
            "apiVersion": "resource.k8s.io/v1", "kind": kind,
            "metadata": {"name": "test", "labels": {"e2e": "dra"}},
            "spec": spec,
        });
        if kind == "ResourceClaim" {
            body["status"] = json!({"allocation": {}});
        }
        let (code, created) = post(&addr, &format!("{path}?fieldValidation=Strict"), body).await?;
        assert_eq!(code, 201, "{kind}: {created}");
        assert_eq!(created["apiVersion"], "resource.k8s.io/v1");
        let item = format!("{path}/test");
        let (code, read) = get(&addr, &item).await?;
        assert_eq!(code, 200);
        assert_eq!(read, created);
        let (_, list) = get(&addr, &format!("{path}?labelSelector=e2e=dra")).await?;
        assert_eq!(list["items"], json!([created]));

        let mut updated = created.clone();
        updated["metadata"]["labels"]["updated"] = json!("yes");
        let (code, response) = call(&addr, "PUT", &item, "application/json", &updated.to_string()).await?;
        assert_eq!(code, 200, "{kind}: {response}");
        assert_eq!(response["metadata"]["labels"]["updated"], "yes");
        let (code, patched) = call(&addr, "PATCH", &item, "application/strategic-merge-patch+json", &patch.to_string()).await?;
        assert_eq!(code, 200, "{kind}: {patched}");
        assert_ne!(patched["metadata"]["resourceVersion"], created["metadata"]["resourceVersion"]);

        let status = format!("{item}/status");
        match kind {
            "ResourceClaim" => {
                assert!(resources.contains(&"resourceclaims/status"));
                assert_eq!(created["status"], json!({}));
                let exact = &created["spec"]["devices"]["requests"][0]["exactly"];
                assert_eq!(exact["allocationMode"], "ExactCount");
                assert_eq!(exact["count"], 1);
                assert_eq!(call(&addr, "PATCH", &status, "application/merge-patch+json",
                    r#"{"status":{"allocation":[]}}"#).await?.0, 422);
                let condition = json!({"op": "add", "path": "/status/allocation", "value": {}});
                let (code, response) = call(&addr, "PATCH", &status, "application/json-patch+json", &json!([condition]).to_string()).await?;
                assert_eq!(code, 200, "{response}");
                assert!(response["status"]["allocation"].is_object());
                assert_eq!(response["spec"], created["spec"]);
                let config = json!({"apiVersion": "resource.k8s.io/v1", "kind": kind,
                    "metadata": {"name": "test", "labels": {"discard": "yes"}},
                    "status": {"allocation": {}}
                });
                let (code, response) = call(&addr, "PATCH", &format!("{status}?fieldManager=allocator&force=true"),
                    "application/apply-patch+yaml", &config.to_string()).await?;
                assert_eq!(code, 200, "{response}");
                assert!(response["metadata"]["labels"].get("discard").is_none());
                let (code, invalid) = call(&addr, "PATCH", &status, "application/merge-patch+json",
                    r#"{"status":{"allocation":{"devices":{"results":[{"request":"req-0","driver":"dra.example.com","pool":"cluster","device":"other"}]}}}}"#).await?;
                assert_eq!(code, 422, "{invalid}");
                assert!(invalid["message"].as_str().unwrap().contains("immutable"));
            }
            "DeviceTaintRule" => {
                assert!(resources.contains(&"devicetaintrules/status"));
                assert!(created["spec"]["taint"]["timeAdded"].is_string());
                assert_eq!(patched["metadata"]["generation"], 2);
                let mut update = patched.clone();
                update["spec"]["taint"]["key"] = json!("ignored");
                update["metadata"]["labels"]["discard"] = json!("yes");
                update["status"] = json!({"conditions": [{
                    "type": "Testing", "status": "True", "lastTransitionTime": "2026-01-01T00:00:00Z",
                    "reason": "E2E_test_running", "message": "Testing"
                }]});
                let (code, response) = call(&addr, "PUT", &status, "application/json", &update.to_string()).await?;
                assert_eq!(code, 200, "{response}");
                assert_eq!(response["status"], update["status"]);
                assert_eq!(response["spec"], patched["spec"]);
                assert_eq!(response["metadata"]["labels"], patched["metadata"]["labels"]);
                update["metadata"]["resourceVersion"] = response["metadata"]["resourceVersion"].clone();
                update["status"]["conditions"][0]["status"] = json!("Invalid");
                assert_eq!(call(&addr, "PUT", &status, "application/json", &update.to_string()).await?.0, 422);
            }
            "ResourceClaimTemplate" => {
                assert_eq!(created["spec"]["spec"]["devices"]["requests"][0]["exactly"]["count"], 1);
                assert_eq!(call(&addr, "PATCH", &item, "application/merge-patch+json",
                    r#"{"spec":{"spec":{"devices":{"requests":[]}}}}"#).await?.0, 422);
            }
            "ResourceSlice" => {
                assert_eq!(patched["spec"]["devices"], json!([{"name": "device-0"}]));
                assert_eq!(patched["metadata"]["generation"], 2);
                let (_, selected) = get(&addr, &format!("{path}?fieldSelector=spec.pool.name=cluster,spec.driver=dra.example.com")).await?;
                assert_eq!(selected["items"], json!([patched]));
            }
            _ => {}
        }
        let (code, deleted) = call(&addr, "DELETE", &format!("{path}?labelSelector=e2e=dra"), "application/json", "").await?;
        assert_eq!(code, 200, "{kind}: {deleted}");
        assert_eq!(get(&addr, &item).await?.0, 404);
    }
    Ok(())
}

#[tokio::test]
async fn dra_v1_reads_legacy_wal_and_projects_list_watch_and_status() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = ObjectKey::new("resource.k8s.io", "resourceclaims", "default", "legacy");
    let slice_key = ObjectKey::new("resource.k8s.io", "resourceslices", "", "legacy");
    let allocation = json!({"devices": {"results": [{
        "request": "gpu", "driver": "dra.example.com", "pool": "worker", "device": "a"
    }]}});
    let original_rv = {
        let state = ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?;
        let original = state.store().create(key.clone(), json!({
            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
            "metadata": {"name": "legacy", "namespace": "default", "uid": "older",
                "finalizers": ["resource.kubernetes.io/delete-protection"]},
            "spec": {"devices": {"requests": [
                {"name": "gpu", "deviceClassName": "dra.example.com"},
                {"name": "alternatives", "firstAvailable": [{"name": "fallback", "deviceClassName": "dra.example.com"}]}
            ]}},
            "status": {"allocation": allocation, "reservedFor": [{"resource": "pods", "name": "holder", "uid": "holder"}]}
        })).expect("store beta claim");
        state.store().create(slice_key.clone(), json!({
            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceSlice",
            "metadata": {"name": "legacy", "uid": "old-slice"},
            "spec": {"driver": "dra.example.com", "pool": {"name": "worker", "generation": 1, "resourceSliceCount": 1},
                "nodeName": "worker", "devices": [{"name": "a", "basic": {"attributes": {"model": {"string": "gpu"}},
                    "capacity": {"memory": {"value": "2Gi"}}}}]}
        })).expect("store beta slice");
        resource_version(&original).unwrap()
    };

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?.to_string();
    let state = Arc::new(ApiState::open(Some(dir.path()), addr.clone(), false)?);
    let _server = tokio::spawn(serve_listener(state.clone(), listener));
    let collection = "/apis/resource.k8s.io/v1/namespaces/default/resourceclaims";
    let path = format!("{collection}/legacy");
    let (code, before) = get(&addr, &path).await?;
    assert_eq!(code, 200);
    assert_eq!(resource_version(&before), Some(original_rv));
    let requests = &before["spec"]["devices"]["requests"];
    assert_eq!(requests[0]["exactly"]["deviceClassName"], "dra.example.com");
    assert!(requests[0].get("deviceClassName").is_none());
    assert_eq!(requests[1]["firstAvailable"][0]["count"], 1);
    assert!(requests[1].get("exactly").is_none());
    assert_eq!(before["status"]["allocation"], allocation);
    let (_, list) = get(&addr, collection).await?;
    assert_eq!(list["items"], json!([before]));
    assert_eq!(state.store().get(&key).unwrap()["apiVersion"], "resource.k8s.io/v1beta1");
    let watch_event = |watch: Value| -> Result<Value> {
        match watch.as_str() {
            Some(stream) => Ok(serde_json::from_str(stream.lines().next().context("watch event")?)?),
            None => Ok(watch),
        }
    };
    let (_, watch) = get(&addr, &format!("{collection}?watch=true&resourceVersion=0&timeoutSeconds=1")).await?;
    let initial = watch_event(watch)?;
    assert_eq!(initial["type"], "ADDED");
    assert_eq!(initial["object"], before);

    let slice = get(&addr, "/apis/resource.k8s.io/v1/resourceslices/legacy").await?.1;
    let device = &slice["spec"]["devices"][0];
    assert_eq!(device["attributes"]["model"]["string"], "gpu");
    assert_eq!(device["capacity"]["memory"]["value"], "2Gi");
    assert!(device.get("basic").is_none());
    let watch_rv = state.store().current_rv();
    let (code, updated) = call(&addr, "PATCH", &path, "application/merge-patch+json",
        r#"{"metadata":{"labels":{"changed":"yes"},"finalizers":[]},"status":{"allocation":null}}"#).await?;
    assert_eq!(code, 200, "{updated}");
    assert_eq!(updated["status"], before["status"]);
    assert_eq!(updated["metadata"]["finalizers"], before["metadata"]["finalizers"]);
    assert_eq!(state.store().get(&key).unwrap()["apiVersion"], "resource.k8s.io/v1");

    let (_, watch) = get(&addr, &format!("{collection}?watch=true&resourceVersion={watch_rv}&timeoutSeconds=1")).await?;
    let event = watch_event(watch)?;
    assert_eq!(event["type"], "MODIFIED");
    assert_eq!(event["object"], updated);
    let (code, reported) = call(&addr, "PATCH", &format!("{path}/status"), "application/merge-patch+json",
        r#"{"status":{"devices":[{"driver":"dra.example.com","pool":"worker","device":"a"}]}}"#).await?;
    assert_eq!(code, 200, "{reported}");
    assert_eq!(reported["spec"], before["spec"]);
    assert_eq!(reported["status"]["allocation"], allocation);
    let (code, invalid) = call(&addr, "PATCH", &format!("{path}/status"), "application/merge-patch+json",
        r#"{"status":{"allocation":null}}"#).await?;
    assert_eq!(code, 422, "{invalid}");
    Ok(())
}

#[tokio::test]
async fn dra_v1_status_requires_binding_permission_in_rbac_mode() -> Result<()> {
    let (addr, admin, _) = start_authorized(litek8s::kube::rbac::Mode::Rbac).await?;
    let token = sa_token(&addr, &admin, "default", "claim-status", &[]).await?;
    let admin = bearer(&admin);
    let token = bearer(&token);
    let owner = [("Authorization", admin.as_str())];
    let editor = [("Authorization", token.as_str())];
    let rbac = "/apis/rbac.authorization.k8s.io/v1/namespaces/default";
    let (code, response) = call_as(&addr, "POST", &format!("{rbac}/roles"), &owner, Some(json!({
        "metadata": {"name": "claim-status"},
        "rules": [{"apiGroups": ["resource.k8s.io"], "resources": ["resourceclaims/status"], "verbs": ["update"]}]
    }))).await?;
    assert_eq!(code, 201, "{response}");
    let (code, response) = call_as(&addr, "POST", &format!("{rbac}/rolebindings"), &owner, Some(json!({
        "metadata": {"name": "claim-status"},
        "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "claim-status"},
        "subjects": [{"kind": "ServiceAccount", "name": "claim-status", "namespace": "default"}]
    }))).await?;
    assert_eq!(code, 201, "{response}");

    let claims = "/apis/resource.k8s.io/v1/namespaces/default/resourceclaims";
    let (code, mut claim) = call_as(&addr, "POST", claims, &owner, Some(json!({
        "metadata": {"name": "gpu"},
        "spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "dra.example.com"}}]}}
    }))).await?;
    assert_eq!(code, 201, "{claim}");
    claim["status"]["allocation"] = json!({});
    let status = format!("{claims}/gpu/status");
    let (code, denied) = call_as(&addr, "PUT", &status, &editor, Some(claim.clone())).await?;
    assert_eq!(code, 422, "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("resourceclaims/binding"));
    let (_, unchanged) = call_as(&addr, "GET", &status, &owner, None).await?;
    assert_eq!(unchanged["status"], json!({}));
    let (code, allocated) = call_as(&addr, "PUT", &status, &owner, Some(claim)).await?;
    assert_eq!(code, 200, "{allocated}");
    assert!(allocated["status"]["allocation"].is_object());
    Ok(())
}

#[tokio::test]
async fn isolated_namespaces_pair_identities_and_revoke_watches() -> Result<()> {
    let (addr, token, api) = start_authorized(litek8s::kube::rbac::Mode::Rbac).await?;
    let auth = bearer(&token);
    let root = [("Authorization", auth.as_str())];
    let enroll = |name: &str| json!({"metadata":{"name":name,"labels":{"litek8s.dev/isolation":"isolated"},
        "annotations":{"litek8s.dev/allowed-images":"busybox:1.36.1"}}});
    let create = |path, body| call_as(&addr, "POST", path, &root, Some(body));
    let (code, err) = create("/api/v1/namespaces", enroll("blue")).await?;
    assert_eq!(code, 403, "{err}");
    let node_key = ObjectKey::new("", "nodes", "", "worker");
    let mut node = json!({"metadata":{"name":"worker","uid":"worker-uid","annotations":{
        "litek8s.dev/workload-guard-ready":"true","litek8s.dev/namespace-isolation-ready":"true"}},
        "status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"2","memory":"2Gi","pods":"50"}}});
    api.store().create(node_key.clone(), node.clone()).unwrap();
    let mut identities = Vec::new();
    let pod = json!({"metadata":{"name":"app"},"spec":{"containers":[{"name":"app","image":"busybox:1.36.1"}]}});
    let mut blue_uid = Value::Null;
    for ns in ["blue", "green"] {
        let (code, namespace) = create("/api/v1/namespaces", enroll(ns)).await?;
        assert_eq!(code, 201, "{namespace}");
        assert_eq!(namespace["metadata"]["labels"]["litek8s.dev/namespace-uid"], namespace["metadata"]["uid"]);
        if ns == "blue" {
            blue_uid = namespace["metadata"]["uid"].clone();
        }
        identities.push(bearer(&sa_token(&addr, &token, ns, "client", &[]).await?));
        let prefix = format!("/api/v1/namespaces/{ns}");
        let role = format!("/apis/rbac.authorization.k8s.io/v1/namespaces/{ns}");
        let (code, error) = call_as(&addr, "POST", &format!("{prefix}/pods"), &root, Some(pod.clone())).await?;
        assert_eq!(code, 403, "{error}");
        for (path, body) in [
            (format!("{role}/roles"), json!({"metadata":{"name":"client"},"rules":[{"apiGroups":["*"],"resources":["*"],"verbs":["*"]}]})),
            (format!("{role}/rolebindings"), json!({"metadata":{"name":"client"},"roleRef":{"apiGroup":"rbac.authorization.k8s.io","kind":"Role","name":"client"},
                "subjects":[{"kind":"ServiceAccount","name":"client","namespace":ns}]})),
            (format!("{prefix}/resourcequotas"), json!({"metadata":{"name":"budget"},"spec":{"hard":{
                "pods":"4","requests.cpu":"2","requests.memory":"1Gi","limits.cpu":"4","limits.memory":"2Gi","count/deployments.apps":"2"}}})),
            (format!("{prefix}/secrets"), json!({"metadata":{"name":"sentinel"},"stringData":{"value":ns}})),
        ] {
            let (code, obj) = call_as(&addr, "POST", &path, &root, Some(body)).await?;
            assert_eq!(code, 201, "{path} {obj}");
        }
        let actor = [("Authorization", identities.last().unwrap().as_str())];
        let (code, made) = call_as(&addr, "POST", &format!("{prefix}/pods"), &actor, Some(pod.clone())).await?;
        assert_eq!(code, 201, "{made}");
        assert_eq!(made["spec"]["automountServiceAccountToken"], false);
        assert_eq!(made["metadata"]["annotations"]["litek8s.dev/isolated-owner"], namespace["metadata"]["annotations"]["litek8s.dev/isolated-owner"]);
        assert_eq!(call_as(&addr, "GET", &format!("{prefix}/secrets/sentinel"), &actor, None).await?.0, 200);
        let (code, err) = call_as(&addr, "POST", &format!("{prefix}/serviceaccounts/client/token"), &root,
            Some(json!({"spec":{"audiences":["vault"]}}))).await?;
        assert_eq!(code, 403, "{err}");
    }
    let blue = [("Authorization", identities[0].as_str())];
    let green = [("Authorization", identities[1].as_str())];
    for (actor, peer) in [(&blue, "green"), (&green, "blue")] {
        for path in ["secrets", "secrets/sentinel", "pods?watch=true&timeoutSeconds=1", "pods/app/log", "pods/app/exec"] {
            let (code, msg) = call_as(&addr, "GET", &format!("/api/v1/namespaces/{peer}/{path}"), actor, None).await?;
            assert_eq!(code, 403, "{path} {msg}");
        }
    }
    for (method, path) in [
        ("GET", "/api/v1/secrets"), ("GET", "/api/v1/namespaces/blue/pods/app/log"),
        ("GET", "/apis/metrics.k8s.io/v1beta1/namespaces/blue/pods"), ("GET", "/metrics"),
        ("POST", "/api/v1/namespaces/blue/serviceaccounts/client/token"),
        ("POST", "/api/v1/namespaces/blue/pods/app/binding"),
        ("PATCH", "/api/v1/namespaces/blue/pods/app/ephemeralcontainers"),
        ("PATCH", "/api/v1/namespaces/blue"), ("DELETE", "/api/v1/namespaces/blue/resourcequotas/budget"),
        ("POST", "/apis/rbac.authorization.k8s.io/v1/namespaces/blue/rolebindings"),
        ("POST", "/apis/networking.k8s.io/v1/namespaces/blue/networkpolicies"),
    ] {
        let (code, obj) = call_as(&addr, method, path, &blue, None).await?;
        assert_eq!(code, 403, "{path} {obj}");
    }
    for change in [
        json!({"serviceAccountName":"client"}), json!({"automountServiceAccountToken":true}),
        json!({"nodeName":"worker"}), json!({"imagePullSecrets":[{"name":"sentinel"}]}),
        json!({"volumes":[{"name":"input","secret":{"secretName":"sentinel"}}]}),
        json!({"volumes":[{"name":"input","persistentVolumeClaim":{"claimName":"data"}}]}),
        json!({"containers":[{"name":"app","image":"private:cached","imagePullPolicy":"Never"}]}),
    ] {
        let mut candidate = pod.clone();
        candidate["metadata"]["name"] = json!("candidate");
        candidate["spec"].as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        let (code, obj) = call_as(&addr, "POST", "/api/v1/namespaces/blue/pods", &blue, Some(candidate)).await?;
        assert_eq!(code, 403, "{change} {obj}");
    }
    let (code, err) = call_as(&addr, "PATCH", "/api/v1/namespaces/blue/pods/app", &blue,
        Some(json!({"spec":{"containers":[{"name":"app","image":"private:cached"}]}}))).await?;
    assert_eq!(code, 403, "{err}");
    // Even the operator cannot place unguarded Pods or remove the policy.
    node["metadata"]["annotations"]["litek8s.dev/namespace-isolation-ready"] = json!("false");
    api.store().update(node_key.clone(), node.clone(), None).unwrap();
    let (code, err) = call_as(&addr, "POST", "/api/v1/namespaces/blue/pods/app/binding", &root,
        Some(json!({"metadata":{"name":"app"},"target":{"kind":"Node","name":"worker"}}))).await?;
    assert_eq!(code, 403, "{err}");
    node["metadata"]["annotations"]["litek8s.dev/namespace-isolation-ready"] = json!("true");
    api.store().update(node_key, node, None).unwrap();
    let (code, err) = call_as(&addr, "PATCH", "/api/v1/namespaces/blue", &root,
        Some(json!({"metadata":{"labels":{"litek8s.dev/isolation":"trusted"}}}))).await?;
    assert_eq!(code, 403, "{err}");
    let mut watch = BufReader::new(TcpStream::connect(&addr).await?);
    let rv = api.store().current_rv();
    watch.get_mut().write_all(format!("GET /api/v1/namespaces/blue/secrets?watch=true&resourceVersion={rv}&timeoutSeconds=20 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {}\r\nConnection: close\r\n\r\n", identities[0]).as_bytes()).await?;
    let mut line = String::new();
    watch.read_line(&mut line).await?;
    assert!(line.contains("200"), "{line}");
    loop {
        line.clear();
        assert!(watch.read_line(&mut line).await? > 0);
        if line == "\r\n" { break; }
    }
    assert_eq!(call_as(&addr, "DELETE", "/apis/rbac.authorization.k8s.io/v1/namespaces/blue/rolebindings/client", &root, None).await?.0, 200);
    assert_eq!(create("/api/v1/namespaces/blue/secrets", json!({"metadata":{"name":"after-revocation"}})).await?.0, 201);
    let mut rest = String::new();
    tokio::time::timeout(Duration::from_secs(3), watch.read_to_string(&mut rest)).await??;
    assert!(!rest.contains("after-revocation"), "{rest}");
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/blue/secrets", &blue, None).await?.0, 403);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/green/secrets", &green, None).await?.0, 200);
    let (code, _) = call_as(&addr, "DELETE", "/api/v1/namespaces/blue", &root, None).await?;
    assert!((200..300).contains(&code));
    let (code, ns) = create("/api/v1/namespaces", enroll("blue")).await?;
    assert_eq!(code, 201, "{ns}");
    assert_ne!(ns["metadata"]["uid"], blue_uid);
    let _new = sa_token(&addr, &token, "blue", "client", &[]).await?;
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/blue/secrets", &blue, None).await?.0, 401);
    assert_eq!(call_as(&addr, "GET", "/api/v1/namespaces/blue/secrets/sentinel", &root, None).await?.0, 404);
    Ok(())
}
