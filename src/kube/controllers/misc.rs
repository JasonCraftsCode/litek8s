//! Small controllers: Service status and endpoints, per-namespace bootstrap
//! objects, and reclaiming the volumes of deleted claims.

use serde_json::{Value, json};

use super::Requeue;
use super::util::{self, s};
use crate::kube::defaults::ROOT_CA_CONFIGMAP;
use crate::kube::ip::{Family, pod_ips};
use crate::kube::selector::LabelSelector;
use crate::kube::server::{ApiError, ApiState};

const SERVICE_NAME_LABEL: &str = "kubernetes.io/service-name";
const MANAGED_BY: &str = "endpoints.kubernetes.io/managed-by";
const ENDPOINTS_MANAGER: &str = "endpoint-controller";
const SLICE_MANAGER: &str = "endpointslice-controller.k8s.io";
const MIRROR_MANAGER: &str = "endpointslicemirroring-controller.k8s.io";
const SLICE_MANAGER_PATH: &str = "/metadata/labels/endpointslice.kubernetes.io~1managed-by";

/// The address of the first ready node, which LoadBalancer Services get as
/// their ingress (like k3s's servicelb): its ExternalIP when it has one
/// (`--node-external-ip`, a cloud VM behind 1:1 NAT), else its InternalIP, so
/// external-dns never publishes a private address it could avoid.
fn node_address(api: &ApiState) -> Option<String> {
    // The dev cluster exposes LoadBalancers on the developer's localhost.
    if let Ok(ip) = std::env::var("LITEK8S_LOADBALANCER_IP") {
        if !ip.is_empty() {
            return Some(ip);
        }
    }
    let (nodes, _) = api.store().list("", "nodes", None);
    nodes
        .iter()
        .filter(|n| util::condition_true(n, "Ready"))
        .chain(nodes.iter())
        .find_map(|n| {
            let addresses = n.pointer("/status/addresses")?.as_array()?;
            ["ExternalIP", "InternalIP"]
                .iter()
                .find_map(|kind| addresses.iter().find(|a| s(a, "/type") == *kind))
                .map(|a| s(a, "/address").to_string())
        })
}

pub(crate) fn reconcile_service(api: &ApiState, ns: &str, name: &str) -> Result<Requeue, ApiError> {
    let Some(svc) = api.get_object("", "services", ns, name) else {
        // Endpoints carry no owner reference; remove them with the Service.
        let managed = |e: &Value| util::labels_of(e).get(MANAGED_BY).and_then(Value::as_str) == Some(ENDPOINTS_MANAGER);
        if api.get_object("", "endpoints", ns, name).is_some_and(|e| managed(&e)) {
            let _ = api.delete_named("", "endpoints", ns, name);
        }
        return Ok(None);
    };
    if util::is_deleting(&svc) {
        // Being deleted in the foreground, the garbage collector removes its
        // EndpointSlices first: recreating them would block it forever.
        return Ok(None);
    }
    if api.node_integrations.service_dataplane.is_builtin()
        && crate::kube::service::owned_load_balancer(&svc, api.integrations().loadbalancer_owner)
    {
        if let Some(ip) = node_address(api) {
            let want = json!({"loadBalancer": {"ingress": [{"ip": ip, "ipMode": "VIP"}]}});
            let mut status = svc.get("status").cloned().unwrap_or_else(|| json!({}));
            if status.get("loadBalancer") != want.get("loadBalancer") {
                status["loadBalancer"] = want["loadBalancer"].clone();
                util::write_status(api, "", "services", &svc, status)?;
            }
        }
    }
    let selector = svc.pointer("/spec/selector").and_then(Value::as_object).filter(|m| !m.is_empty());
    let Some(selector) = selector else {
        if api.get_object("", "endpoints", ns, name).is_some_and(|e| s(&e, "/metadata/labels/endpoints.kubernetes.io~1managed-by") == ENDPOINTS_MANAGER) {
            api.delete_named("", "endpoints", ns, name)?;
        }
        mirror_endpoints(api, &svc)?;
        return Ok(None);
    };
    let selector = LabelSelector::from_object(Some(&json!({"matchLabels": selector}))).unwrap_or_default();
    let (pods, _) = api.store().values("", "pods", Some(ns));
    let pods: Vec<Value> = pods
        .filter(|p| selector.matches(p) && !util::is_terminal(p) && pod_ips(p).next().is_some())
        .collect();
    sync_endpoints(api, &svc, &pods)?;
    Ok(None)
}

/// A Service port's target on one pod: a number, or a named container port.
fn target_port(port: &Value, pod: Option<&Value>) -> Option<i64> {
    match port.get("targetPort") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(name)) => {
            if let Ok(n) = name.parse() {
                return Some(n);
            }
            let spec = pod?.get("spec")?;
            let sidecars = spec.get("initContainers").and_then(Value::as_array).into_iter().flatten()
                .filter(|container| container["restartPolicy"] == "Always");
            spec.get("containers")?.as_array()?.iter().chain(sidecars)
                .flat_map(|c| c.get("ports").and_then(Value::as_array).into_iter().flatten())
                .find(|p| s(p, "/name") == name && crate::kube::service::same_protocol(port, p))
                .and_then(|p| p.get("containerPort").and_then(Value::as_i64))
        }
        _ => port.get("port").and_then(Value::as_i64),
    }
}

fn sync_endpoints(api: &ApiState, svc: &Value, pods: &[Value]) -> Result<(), ApiError> {
    let (ns, name) = util::ns_name(svc);
    let ports: Vec<&Value> = svc.pointer("/spec/ports").and_then(Value::as_array).map(|p| p.iter().collect()).unwrap_or_default();
    // Named target ports resolve per pod, so pods are grouped by the ports
    // they serve: one Endpoints subset (and one EndpointSlice) per group.
    let ports_of = |pod: &Value| -> Vec<Value> {
        ports
            .iter()
            .filter_map(|p| {
                let mut port = json!({
                    "port": target_port(p, Some(pod))?,
                    "protocol": p.get("protocol").cloned().unwrap_or_else(|| json!("TCP")),
                });
                if let Some(n) = p.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
                    port["name"] = json!(n);
                }
                if let Some(a) = p.get("appProtocol") {
                    port["appProtocol"] = a.clone();
                }
                Some(port)
            })
            .collect()
    };
    let mut groups: Vec<(Vec<Value>, Vec<&Value>)> = Vec::new();
    for pod in pods {
        let ps = ports_of(pod);
        if ps.is_empty() && !ports.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(g, _)| *g == ps) {
            Some((_, members)) => members.push(pod),
            None => groups.push((ps, vec![pod])),
        }
    }
    let families: Vec<_> = Family::BOTH.into_iter().filter(|family| {
        svc.pointer("/spec/ipFamilies").and_then(Value::as_array)
            .map_or(*family == Family::V4, |values| values.iter().any(|v| v == family.name()))
    }).collect();
    let primary = if s(svc, "/spec/ipFamilies/0") == "IPv6" { Family::V6 } else { Family::V4 };
    let address = |p: &Value, ip: std::net::IpAddr| {
        let mut a = json!({
            "ip": ip.to_string(),
            "nodeName": s(p, "/spec/nodeName"),
            "targetRef": {"kind": "Pod", "namespace": ns, "name": util::name(p), "uid": util::uid(p)},
        });
        if s(p, "/spec/subdomain") == name && !s(p, "/spec/hostname").is_empty() {
            a["hostname"] = json!(s(p, "/spec/hostname"));
        }
        a
    };
    let publish_not_ready = svc["spec"]["publishNotReadyAddresses"] == true;
    // The legacy Endpoints API publishes the primary family.
    let subsets: Vec<Value> = groups.iter().filter_map(|(ps, members)| {
        let mut addresses = Vec::new();
        let mut not_ready = Vec::new();
        for p in members.iter().filter(|p| publish_not_ready || !util::is_deleting(p)) {
            if let Some(ip) = pod_ips(p).find(|ip| Family::of(*ip) == primary) {
                let bucket = if publish_not_ready || util::is_ready(p) { &mut addresses } else { &mut not_ready };
                bucket.push(address(p, ip));
            }
        }
        if addresses.is_empty() && not_ready.is_empty() {
            return None;
        }
        let mut subset = json!({"ports": ps});
        if !addresses.is_empty() { subset["addresses"] = Value::Array(addresses); }
        if !not_ready.is_empty() { subset["notReadyAddresses"] = Value::Array(not_ready); }
        Some(subset)
    }).collect();
    match api.get_object("", "endpoints", &ns, &name) {
        Some(existing) => {
            let labeled = existing["metadata"]["labels"][MANAGED_BY] == ENDPOINTS_MANAGER;
            let current = existing.get("subsets").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            if current != subsets || !labeled {
                let mut updated = existing;
                updated["subsets"] = Value::Array(subsets);
                if !updated["metadata"].get("labels").is_some_and(Value::is_object) {
                    updated["metadata"]["labels"] = json!({});
                }
                updated["metadata"]["labels"][MANAGED_BY] = json!(ENDPOINTS_MANAGER);
                api.update_object("", "endpoints", updated)?;
            }
        }
        None => {
            let mut labels = svc.pointer("/metadata/labels").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
            labels[MANAGED_BY] = json!(ENDPOINTS_MANAGER);
            let mut ep = json!({"apiVersion": "v1", "kind": "Endpoints", "metadata": {"name": name, "labels": labels}});
            ep["subsets"] = Value::Array(subsets);
            api.create_object("", "endpoints", Some(&ns), ep)?;
        }
    }

    // The older Auto annotation takes precedence. Its capacity-based
    // allocation is distinct from trafficDistribution's per-endpoint hints.
    let annotations = &svc["metadata"]["annotations"];
    let topology = annotations.get("service.kubernetes.io/topology-aware-hints")
        .or_else(|| annotations.get("service.kubernetes.io/topology-mode"))
        .and_then(Value::as_str);
    let preference = s(svc, "/spec/trafficDistribution");
    let prefer_local = matches!(preference, "PreferClose" | "PreferSameZone" | "PreferSameNode")
        && !matches!(topology, Some("Auto" | "auto"));
    // Node updates already enqueue Services. Share one lookup per node
    // across ports and IP families for this reconciliation only.
    let mut zones = std::collections::HashMap::new();
    let mut wanted = Vec::new();
    for family in families {
        let start = wanted.len();
        for (ps, members) in &groups {
            let endpoints: Vec<_> = members.iter().filter_map(|p| {
                let ip = pod_ips(p).find(|ip| Family::of(*ip) == family)?;
                let mut e = address(p, ip);
                e.as_object_mut().unwrap().remove("ip");
                e["addresses"] = json!([ip.to_string()]);
                let serving = util::condition_true(p, "Ready");
                let terminating = util::is_deleting(p);
                let ready = publish_not_ready || (serving && !terminating);
                e["conditions"] = json!({"ready": ready, "serving": serving, "terminating": terminating});
                let node = s(p, "/spec/nodeName");
                if prefer_local && !node.is_empty() {
                    let zone = zones.entry(node).or_insert_with(|| {
                        api.get_object("", "nodes", "", node)
                            .map(|n| s(&n, "/metadata/labels/topology.kubernetes.io~1zone").to_string())
                            .unwrap_or_default()
                    });
                    if !zone.is_empty() {
                        e["zone"] = json!(zone);
                        if ready {
                            e["hints"]["forZones"] = json!([{"name": zone}]);
                        }
                    }
                    if ready && preference == "PreferSameNode" {
                        e["hints"]["forNodes"] = json!([{"name": node}]);
                    }
                }
                Some(e)
            }).collect();
            if endpoints.is_empty() { continue; }
            let ports: Vec<Value> = ps.iter().cloned().map(|mut p| {
                if p.get("name").is_none() { p["name"] = json!(""); }
                p
            }).collect();
            wanted.push((family, Value::Array(endpoints), Value::Array(ports)));
        }
        if wanted.len() == start {
            wanted.push((family, json!([]), json!([])));
        }
    }
    sync_slices(api, svc, SLICE_MANAGER, wanted)
}

/// Reuse a slice only for the same address family. addressType is immutable.
fn sync_slices(
    api: &ApiState, svc: &Value, manager: &str, wanted: Vec<(Family, Value, Value)>,
) -> Result<(), ApiError> {
    let (ns, name) = util::ns_name(svc);
    let uid = util::uid(svc);
    let slices = api.store().service_slices(&ns, &name);
    let mut mine: Vec<Value> = slices.into_iter().filter(|sl| {
        matches!(s(sl, SLICE_MANAGER_PATH), SLICE_MANAGER | MIRROR_MANAGER)
            && util::controlled_by(sl, &uid)
    }).collect();
    for (family, endpoints, ports) in wanted {
        let candidates = || mine.iter().enumerate().filter(|(_, sl)| sl["addressType"] == family.name() && s(sl, SLICE_MANAGER_PATH) == manager);
        let pos = candidates().find(|(_, sl)| sl["ports"] == ports).or_else(|| candidates().next()).map(|(i, _)| i);
        match pos {
            Some(i) => {
                let mut slice = mine.remove(i);
                if slice["endpoints"] != endpoints || slice["ports"] != ports {
                    slice["endpoints"] = endpoints;
                    slice["ports"] = ports;
                    api.update_object("discovery.k8s.io", "endpointslices", slice)?;
                }
            }
            None => {
                let slice = json!({
                    "apiVersion": "discovery.k8s.io/v1",
                    "kind": "EndpointSlice",
                    "metadata": {
                        "generateName": format!("{name}-"),
                        "labels": {SERVICE_NAME_LABEL: name, "endpointslice.kubernetes.io/managed-by": manager},
                        "ownerReferences": [util::owner_ref(svc)],
                    },
                    "addressType": family.name(),
                    "endpoints": endpoints,
                    "ports": ports,
                });
                api.create_object("discovery.k8s.io", "endpointslices", Some(&ns), slice)?;
            }
        }
    }
    for stale in mine {
        let _ = api.delete_named("discovery.k8s.io", "endpointslices", &ns, &util::name(&stale));
    }
    Ok(())
}

/// Objects every namespace has: the cluster CA bundle for in-cluster clients.
pub(crate) fn reconcile_namespace(api: &ApiState, ns: &str) -> Result<Requeue, ApiError> {
    let Some(namespace) = api.get_object("", "namespaces", "", ns) else {
        return Ok(None);
    };
    if util::is_deleting(&namespace) {
        return Ok(api.resume_namespace_deletion(namespace)?.then_some(std::time::Duration::from_secs(1)));
    }
    let Some(tls) = api.tls() else {
        return Ok(None);
    };
    if ns == "kube-system" {
        // What aggregated API servers (metrics-server, ...) read to trust
        // the API server and its front proxy.
        let auth = json!({
            "client-ca-file": tls.ca_pem(),
            "requestheader-client-ca-file": tls.metrics_proxy_ca(),
            "requestheader-allowed-names": "[\"front-proxy-client\"]",
            "requestheader-extra-headers-prefix": "[\"X-Remote-Extra-\"]",
            "requestheader-group-headers": "[\"X-Remote-Group\"]",
            "requestheader-username-headers": "[\"X-Remote-User\"]",
        });
        if let Some(mut cm) = api.get_object("", "configmaps", ns, "extension-apiserver-authentication") {
            // Upgrade the original bootstrap bundle and preserve operator-owned data.
            if (cm["data"]["requestheader-client-ca-file"] == tls.ca_pem()
                || cm["data"]["requestheader-client-ca-file"] == tls.legacy_proxy_ca())
                && cm["data"]["requestheader-allowed-names"] == "[\"front-proxy-client\"]"
            {
                cm["data"]["requestheader-client-ca-file"] = json!(tls.metrics_proxy_ca());
                api.update_object("", "configmaps", cm)?;
            }
        } else {
            let cm = json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {"name": "extension-apiserver-authentication"},
                "data": auth,
            });
            api.create_object("", "configmaps", Some(ns), cm)?;
        }
    }
    let data = json!({"ca.crt": tls.ca_pem()});
    match api.get_object("", "configmaps", ns, ROOT_CA_CONFIGMAP) {
        Some(cm) if cm.get("data") == Some(&data) => {}
        Some(cm) => {
            let mut updated = cm.clone();
            updated["data"] = data;
            api.update_object("", "configmaps", updated)?;
        }
        None => {
            let cm = json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {"name": ROOT_CA_CONFIGMAP, "annotations": {"kubernetes.io/description": "Contains a CA bundle that can be used to verify the kube-apiserver when using internal endpoints such as the internal service IP or kubernetes.default.svc. No other usage is guaranteed across distributions of Kubernetes clusters."}},
                "data": data,
            });
            api.create_object("", "configmaps", Some(ns), cm)?;
        }
    }
    Ok(None)
}

/// ResourceQuota: `status.hard` mirrors the spec, `status.used` is what the
/// namespace uses now.
pub(crate) fn reconcile_quota(api: &ApiState, ns: &str, name: &str) -> Result<Requeue, ApiError> {
    let Some(quota) = api.get_object("", "resourcequotas", ns, name) else { return Ok(None) };
    let used = crate::kube::quota::used(api.store(), &quota);
    let hard = quota.pointer("/spec/hard").cloned().unwrap_or_else(|| json!({}));
    util::write_status(api, "", "resourcequotas", &quota, json!({"hard": hard, "used": used}))?;
    Ok(None)
}

/// EndpointSlice mirroring: a selector-less Service's hand-written
/// Endpoints get matching EndpointSlices.
fn mirror_endpoints(api: &ApiState, svc: &Value) -> Result<(), ApiError> {
    let (ns, name) = util::ns_name(svc);
    let ep = api.get_object("", "endpoints", &ns, &name);
    let skip = ep.as_ref().is_some_and(|e| util::labels_of(e).get("endpointslice.kubernetes.io/skip-mirror").and_then(Value::as_str) == Some("true"));
    let mut wanted = Vec::new();
    if !skip {
        for subset in ep.as_ref().and_then(|e| e.get("subsets")).and_then(Value::as_array).into_iter().flatten() {
            let mut v4 = Vec::new();
            let mut v6 = Vec::new();
            for (field, ready) in [("addresses", true), ("notReadyAddresses", false)] {
                for a in subset.get(field).and_then(Value::as_array).into_iter().flatten() {
                    let Ok(ip) = s(a, "/ip").parse::<std::net::IpAddr>() else { continue; };
                    let mut e = json!({"addresses": [ip.to_string()], "conditions": {"ready": ready}});
                    for k in ["hostname", "nodeName", "targetRef"] {
                        if let Some(v) = a.get(k) { e[k] = v.clone(); }
                    }
                    if ip.is_ipv4() { v4.push(e); } else { v6.push(e); }
                }
            }
            let ports = subset.get("ports").cloned().unwrap_or_else(|| json!([]));
            for (family, endpoints) in [(Family::V4, v4), (Family::V6, v6)] {
                if !endpoints.is_empty() {
                    wanted.push((family, json!(endpoints), ports.clone()));
                }
            }
        }
    }
    sync_slices(api, svc, MIRROR_MANAGER, wanted)
}

pub(super) fn pdb_uses_scale(pdb: &Value) -> bool {
    pdb["spec"]["minAvailable"].is_string() || !pdb["spec"]["maxUnavailable"].is_null()
}

/// A relative budget protects the desired size of the workload. During a
/// rollout, the old and new ReplicaSets share one Deployment target.
fn pdb_scale(api: &ApiState, ns: &str, pods: &[&Value]) -> Option<i64> {
    use std::collections::HashSet;

    fn controller(obj: &Value) -> Option<&Value> {
        obj["metadata"]["ownerReferences"].as_array()?.iter().find(|r| r["controller"] == true)
    }
    let lookup = |group, resource, reference: &Value| {
        let obj = api.get_object(group, resource, ns, s(reference, "/name"))?;
        (reference["uid"].is_string() && obj["metadata"]["uid"] == reference["uid"]).then_some(obj)
    };
    let mut seen = HashSet::new();
    let mut counted = HashSet::new();
    let mut expected = 0i64;
    for pod in pods {
        let Some(reference) = controller(pod) else {
            // Keep the existing per-Pod policy for standalone workloads.
            expected += i64::from(util::is_active(pod));
            continue;
        };
        let version = s(reference, "/apiVersion");
        let group = version.split_once('/').map_or("", |(group, _)| group);
        let kind = s(reference, "/kind");
        let (group, resource) = match (group, kind) {
            ("", "ReplicationController") => ("", "replicationcontrollers"),
            ("apps" | "extensions", "ReplicaSet") => ("apps", "replicasets"),
            ("apps", "StatefulSet") => ("apps", "statefulsets"),
            _ => {
                // Other controllers have no built-in replica target here.
                expected += i64::from(util::is_active(pod));
                continue;
            }
        };
        if !seen.insert((resource, s(reference, "/name"), s(reference, "/uid"))) {
            continue;
        }
        let mut owner = lookup(group, resource, reference)?;
        if kind == "ReplicaSet" && let Some(parent) = controller(&owner)
            && parent["kind"] == "Deployment"
            && matches!(s(parent, "/apiVersion").split_once('/'), Some(("apps" | "extensions", _)))
        {
            owner = lookup("apps", "deployments", parent)?;
        }
        if counted.insert(util::uid(&owner)) {
            expected = expected.checked_add(util::i(&owner, "/spec/replicas").unwrap_or(1).max(0))?;
        }
    }
    Some(expected)
}

/// PodDisruptionBudget status: how many matching pods are healthy and how
/// many may be disrupted now.
pub(crate) fn reconcile_pdb(api: &ApiState, ns: &str, name: &str) -> Result<Requeue, ApiError> {
    let Some(pdb) = api.get_object("policy", "poddisruptionbudgets", ns, name) else { return Ok(None) };
    let selector = LabelSelector::from_object(pdb.pointer("/spec/selector"));
    let (pods, _) = api.store().list("", "pods", Some(ns));
    let pods: Vec<&Value> = pods
        .iter()
        .filter(|p| selector.as_ref().is_some_and(|s| s.matches(p)))
        .collect();
    let scale = if pdb_uses_scale(&pdb) {
        pdb_scale(api, ns, &pods)
    } else {
        Some(pods.iter().filter(|p| util::is_active(p)).count() as i64)
    };
    // Never charge an old Pod against a replacement controller's scale.
    let expected = scale.unwrap_or(0);
    // An eviction reserves a disruption before it can delete the Pod. A
    // reconcile in that window must not grant the same allowance again.
    // As in Kubernetes, return the slot after two minutes if deletion fails.
    let now = util::now();
    let mut disrupted = serde_json::Map::new();
    let mut recheck = None;
    let mut healthy = 0i64;
    for pod in pods.into_iter().filter(|p| util::is_active(p)) {
        let name = s(pod, "/metadata/name");
        if let Some(stamp) = pdb["status"]["disruptedPods"].get(name).and_then(Value::as_str)
            && let Some(at) = util::parse_time(stamp)
            && let Some(expires) = at.checked_add_signed(chrono::Duration::minutes(2))
            && expires > now
        {
            disrupted.insert(name.to_string(), json!(stamp));
            recheck = Some(recheck.map_or(expires, |t| expires.min(t)));
        } else if util::is_ready(pod) {
            healthy += 1;
        }
    }
    let desired = match (pdb.pointer("/spec/minAvailable"), pdb.pointer("/spec/maxUnavailable")) {
        (Some(min), _) => util::int_or_percent(Some(min), expected, true, 0),
        (None, Some(max)) => (expected - util::int_or_percent(Some(max), expected, true, 0)).max(0),
        (None, None) => expected,
    };
    let allowed = if expected > 0 { (healthy - desired).max(0) } else { 0 };
    let mut conditions = util::conditions_of(&pdb);
    let (status, reason, message) = if scale.is_none() {
        ("False", "SyncFailed", "Cannot determine the scale of a selected Pod's controller")
    } else if allowed > 0 {
        ("True", "SufficientPods", "")
    } else {
        ("False", "InsufficientPods", "")
    };
    util::set_condition(&mut conditions, "DisruptionAllowed", status, reason, message);
    let mut new_status = json!({
        "currentHealthy": healthy,
        "desiredHealthy": desired,
        "expectedPods": expected,
        "disruptionsAllowed": allowed,
        "observedGeneration": util::i(&pdb, "/metadata/generation").unwrap_or(1),
        "conditions": conditions,
    });
    if !disrupted.is_empty() {
        new_status["disruptedPods"] = Value::Object(disrupted);
    }
    util::write_status(api, "policy", "poddisruptionbudgets", &pdb, new_status)?;
    Ok(recheck.and_then(|at| (at - now).to_std().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::ObjectKey;

    fn api() -> ApiState {
        ApiState::open(None, "127.0.0.1:0".into(), false).unwrap()
    }

    fn service(api: &ApiState, name: &str, spec: Value) -> Value {
        api.create_object("", "services", Some("default"), json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name}, "spec": spec}))
            .unwrap()
    }

    fn web_service(api: &ApiState, target: Value) {
        service(api, "web", json!({"selector": {"app": "web"}, "ports": [{"name": "http", "port": 80, "targetPort": target}]}));
    }

    /// A pod with `labels` and container `ports`, given `ip` (when not empty)
    /// and Ready as `ready`.
    fn pod(api: &ApiState, name: &str, labels: Value, ports: Value, ip: &str, ready: bool) -> Value {
        let p = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "labels": labels},
            "spec": {"containers": [{"name": "c", "image": "nginx:1", "ports": ports}]}});
        let created = api.create_object("", "pods", Some("default"), p).unwrap();
        let mut status = json!({"phase": "Running", "conditions": [{"type": "Ready", "status": if ready { "True" } else { "False" }}]});
        if !ip.is_empty() {
            status["podIP"] = json!(ip);
        }
        util::write_status(api, "", "pods", &created, status).unwrap();
        api.get_object("", "pods", "default", name).unwrap()
    }

    fn web_pod(api: &ApiState, name: &str, ip: &str, ready: bool) -> Value {
        pod(api, name, json!({"app": "web"}), json!([]), ip, ready)
    }

    fn endpoints(api: &ApiState, name: &str) -> Option<Value> {
        api.get_object("", "endpoints", "default", name)
    }

    fn ips(addresses: &Value) -> Vec<String> {
        addresses.as_array().into_iter().flatten().map(|a| s(a, "/ip").to_string()).collect()
    }

    fn slices(api: &ApiState, service: &str) -> Vec<Value> {
        let (all, _) = api.store().list("discovery.k8s.io", "endpointslices", Some("default"));
        all.into_iter().filter(|sl| util::labels_of(sl).get(SERVICE_NAME_LABEL).and_then(Value::as_str) == Some(service)).collect()
    }

    fn slice_ips(slice: &Value) -> Vec<String> {
        slice["endpoints"].as_array().unwrap().iter().map(|e| s(e, "/addresses/0").to_string()).collect()
    }

    fn ready_node(api: &ApiState, name: &str, ip: &str, ready: bool) {
        let created = api.create_object("", "nodes", None, json!({"apiVersion": "v1", "kind": "Node", "metadata": {"name": name}})).unwrap();
        let status = json!({"addresses": [{"type": "Hostname", "address": name}, {"type": "InternalIP", "address": ip}],
            "conditions": [{"type": "Ready", "status": if ready { "True" } else { "False" }}]});
        util::write_status(api, "", "nodes", &created, status).unwrap();
    }

    #[test]
    fn readiness_gate_switches_service_endpoints_without_a_container_change() {
        let api = api();
        web_service(&api, json!(8080));
        let mut pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "blue", "labels": {"app": "web"}},
            "spec": {"containers": [{"name": "c", "image": "nginx:1"}],
                     "readinessGates": [{"conditionType": "example.org/serve"}]}
        })).unwrap();
        pod["status"] = json!({"phase": "Running", "podIP": "10.42.0.1", "conditions": [
            {"type": "Ready", "status": "True"}, {"type": "ContainersReady", "status": "True"}
        ]});
        for gate in [None, Some("True"), Some("False")] {
            if let Some(status) = gate {
                crate::kube::patch::strategic_merge_patch(&mut pod, &json!({
                    "status": {"conditions": [{"type": "example.org/serve", "status": status}]}
                }));
            }
            pod = api.update_status("", "pods", pod).unwrap();
            assert!(util::condition_true(&pod, "ContainersReady"));
            reconcile_service(&api, "default", "web").unwrap();
            let ready = gate == Some("True");
            let subset = &endpoints(&api, "web").unwrap()["subsets"][0];
            assert_eq!(ips(&subset[if ready { "addresses" } else { "notReadyAddresses" }]), ["10.42.0.1"]);
            let slice = &slices(&api, "web")[0];
            assert_eq!(slice["endpoints"][0]["conditions"], json!({
                "ready": ready, "serving": ready, "terminating": false
            }));
        }
    }

    #[test]
    fn endpoints_list_matching_pods_split_by_readiness() {
        let api = api();
        web_service(&api, json!(8080));
        web_pod(&api, "a", "10.42.0.1", true);
        web_pod(&api, "b", "10.42.0.2", false);
        pod(&api, "other", json!({"app": "db"}), json!([]), "10.42.0.3", true);
        web_pod(&api, "no-ip", "", true);
        let done = web_pod(&api, "done", "10.42.0.4", true);
        util::write_status(&api, "", "pods", &done, json!({"phase": "Succeeded", "podIP": "10.42.0.4"})).unwrap();
        reconcile_service(&api, "default", "web").unwrap();

        let ep = endpoints(&api, "web").unwrap();
        assert_eq!(util::labels_of(&ep).get(MANAGED_BY), Some(&json!(ENDPOINTS_MANAGER)));
        let subsets = ep["subsets"].as_array().unwrap();
        assert_eq!(subsets.len(), 1);
        assert_eq!(ips(&subsets[0]["addresses"]), ["10.42.0.1"]);
        assert_eq!(ips(&subsets[0]["notReadyAddresses"]), ["10.42.0.2"]);
        assert_eq!(subsets[0]["ports"], json!([{"name": "http", "port": 8080, "protocol": "TCP"}]));
        assert_eq!(subsets[0]["addresses"][0]["targetRef"]["name"], "a");
        assert_eq!(subsets[0]["addresses"][0]["targetRef"]["uid"], json!(util::uid(&api.get_object("", "pods", "default", "a").unwrap())));
    }

    #[test]
    fn endpoint_slices_mirror_the_endpoints_with_their_labels() {
        let api = api();
        service(&api, "web", json!({"selector": {"app": "web"}, "ports": [{"port": 80, "appProtocol": "http"}]}));
        web_pod(&api, "a", "10.42.0.1", true);
        web_pod(&api, "b", "10.42.0.2", false);
        reconcile_service(&api, "default", "web").unwrap();

        let svc = api.get_object("", "services", "default", "web").unwrap();
        let sl = slices(&api, "web");
        assert_eq!(sl.len(), 1);
        let slice = &sl[0];
        assert_eq!(util::labels_of(slice).get("endpointslice.kubernetes.io/managed-by"), Some(&json!("endpointslice-controller.k8s.io")));
        assert!(util::controlled_by(slice, &util::uid(&svc)));
        assert_eq!(slice["addressType"], "IPv4");
        // No targetPort: the port itself; slice ports always have a name.
        assert_eq!(slice["ports"], json!([{"name": "", "port": 80, "protocol": "TCP", "appProtocol": "http"}]));
        assert_eq!(slice_ips(slice), ["10.42.0.1", "10.42.0.2"]);
        assert_eq!(slice["endpoints"][0]["conditions"], json!({"ready": true, "serving": true, "terminating": false}));
        assert_eq!(slice["endpoints"][1]["conditions"], json!({"ready": false, "serving": false, "terminating": false}));
        assert_eq!(slice["endpoints"][0]["targetRef"]["name"], "a");
        let ep = endpoints(&api, "web").unwrap();
        assert!(ep["subsets"][0]["ports"][0].get("name").is_none());

        // Reconciling again changes nothing.
        let rv = s(slice, "/metadata/resourceVersion").to_string();
        let ep_rv = s(&ep, "/metadata/resourceVersion").to_string();
        reconcile_service(&api, "default", "web").unwrap();
        assert_eq!(s(&slices(&api, "web")[0], "/metadata/resourceVersion"), rv);
        assert_eq!(s(&endpoints(&api, "web").unwrap(), "/metadata/resourceVersion"), ep_rv);
    }

    #[test]
    fn traffic_distribution_tracks_ready_endpoints_and_node_labels() {
        let api = api();
        let mut node = api.create_object("", "nodes", None, json!({
            "apiVersion": "v1", "kind": "Node", "metadata": {"name": "worker", "labels": {"topology.kubernetes.io/zone": "east"}}
        })).unwrap();
        let mut svc = service(&api, "web", json!({
            "selector": {"app": "web"}, "ports": [{"port": 80}], "trafficDistribution": "PreferSameNode"
        }));
        for (name, ready, ip) in [("a", true, "10.42.0.1"), ("b", false, "10.42.0.2")] {
            let pod = api.create_object("", "pods", Some("default"), json!({
                "apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "labels": {"app": "web"}},
                "spec": {"nodeName": "worker", "containers": [{"name": "c", "image": "nginx:1"}]}
            })).unwrap();
            let status = json!({"phase": "Running", "podIP": ip, "conditions": [{"type": "Ready", "status": if ready { "True" } else { "False" }}]});
            util::write_status(&api, "", "pods", &pod, status).unwrap();
        }
        let reconcile = || {
            reconcile_service(&api, "default", "web").unwrap();
            slices(&api, "web").remove(0)
        };
        let sl = reconcile();
        let ready = &sl["endpoints"][0];
        assert_eq!(ready["zone"], "east");
        assert_eq!(ready["hints"], json!({"forNodes": [{"name": "worker"}], "forZones": [{"name": "east"}]}));
        assert!(sl["endpoints"][1].get("hints").is_none());
        assert!(endpoints(&api, "web").unwrap()["subsets"][0]["addresses"][0].get("hints").is_none());
        assert_eq!(reconcile(), sl);

        node["metadata"]["labels"]["topology.kubernetes.io/zone"] = json!("west");
        node = api.update_object("", "nodes", node).unwrap();
        assert_eq!(reconcile()["endpoints"][0]["hints"]["forZones"][0]["name"], "west");
        node["metadata"]["labels"] = json!({});
        node = api.update_object("", "nodes", node).unwrap();
        assert_eq!(reconcile()["endpoints"][0]["hints"], json!({"forNodes": [{"name": "worker"}]}));

        svc["spec"]["trafficDistribution"] = json!("PreferSameZone");
        svc = api.update_object("", "services", svc).unwrap();
        assert!(reconcile()["endpoints"][0].get("hints").is_none());
        node["metadata"]["labels"]["topology.kubernetes.io/zone"] = json!("east");
        api.update_object("", "nodes", node).unwrap();
        for mode in ["PreferSameZone", "PreferClose"] {
            svc["spec"]["trafficDistribution"] = json!(mode);
            svc = api.update_object("", "services", svc).unwrap();
            assert_eq!(reconcile()["endpoints"][0]["hints"], json!({"forZones": [{"name": "east"}]}));
        }
        svc["metadata"]["annotations"] = json!({"service.kubernetes.io/topology-mode": "Auto"});
        svc = api.update_object("", "services", svc).unwrap();
        assert!(reconcile()["endpoints"][0].get("hints").is_none());
        svc["metadata"]["annotations"] = json!({});
        svc["spec"].as_object_mut().unwrap().remove("trafficDistribution");
        api.update_object("", "services", svc).unwrap();
        assert!(reconcile()["endpoints"][0].get("hints").is_none());
    }

    #[test]
    fn dual_stack_reconciliation_keeps_families_separate_on_downgrade() {
        let mut api = api();
        api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        service(&api, "web", json!({
            "selector": {"app": "web"}, "ports": [{"port": 80}],
            "ipFamilies": ["IPv6", "IPv4"], "ipFamilyPolicy": "RequireDualStack",
        }));
        let pod = web_pod(&api, "a", "10.42.0.2", true);
        let mut status = pod["status"].clone();
        status["podIPs"] = json!([{"ip": "10.42.0.2"}, {"ip": "fd42::2"}]);
        util::write_status(&api, "", "pods", &pod, status).unwrap();
        reconcile_service(&api, "default", "web").unwrap();
        let all = slices(&api, "web");
        assert_eq!(all.len(), 2);
        for (family, ip) in [("IPv4", "10.42.0.2"), ("IPv6", "fd42::2")] {
            let slice = all.iter().find(|s| s["addressType"] == family).unwrap();
            assert_eq!(slice_ips(slice), [ip]);
        }
        let v6 = all.into_iter().find(|s| s["addressType"] == "IPv6").unwrap();
        assert_eq!(ips(&endpoints(&api, "web").unwrap()["subsets"][0]["addresses"]), ["fd42::2"]);
        let mut svc = api.get_object("", "services", "default", "web").unwrap();
        svc["spec"]["ipFamilyPolicy"] = json!("SingleStack");
        api.update_object("", "services", svc).unwrap();
        reconcile_service(&api, "default", "web").unwrap();
        assert_eq!(slices(&api, "web"), [v6]);
    }

    #[test]
    fn dual_stack_slices_keep_serving_and_terminating_conditions_independent() {
        let mut api = api();
        api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        let mut svc = service(&api, "web", json!({
            "selector": {"app": "web"}, "ports": [{"port": 80}], "ipFamilyPolicy": "RequireDualStack",
        }));
        for (name, ip, ready) in [("draining", 2, true), ("unready", 3, false)] {
            let key = ObjectKey::new("", "pods", "default", name);
            let mut pod = web_pod(&api, name, &format!("10.42.0.{ip}"), ready);
            pod["status"]["podIPs"] = json!([{"ip": format!("10.42.0.{ip}")}, {"ip": format!("fd42::{ip}")}]);
            if ready {
                pod["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
            }
            api.store().update(key, pod, None).unwrap();
        }
        for publish in [false, true] {
            svc["spec"]["publishNotReadyAddresses"] = json!(publish);
            svc = api.update_object("", "services", svc).unwrap();
            reconcile_service(&api, "default", "web").unwrap();
            let all = slices(&api, "web");
            assert_eq!(all.len(), 2);
            for (family, ips) in [("IPv4", ["10.42.0.2", "10.42.0.3"]), ("IPv6", ["fd42::2", "fd42::3"])] {
                let slice = all.iter().find(|s| s["addressType"] == family).unwrap();
                assert_eq!(slice_ips(slice), ips);
                assert_eq!(slice["endpoints"][0]["conditions"], json!({"ready": publish, "serving": true, "terminating": true}));
                assert_eq!(slice["endpoints"][1]["conditions"], json!({"ready": publish, "serving": false, "terminating": false}));
            }
            let ep = endpoints(&api, "web").unwrap();
            let subset = &ep["subsets"][0];
            if publish {
                assert_eq!(ips(&subset["addresses"]), ["10.42.0.2", "10.42.0.3"]);
                assert!(subset.get("notReadyAddresses").is_none());
            } else {
                assert!(subset.get("addresses").is_none());
                assert_eq!(ips(&subset["notReadyAddresses"]), ["10.42.0.3"]);
            }
        }
    }

    #[test]
    fn named_target_ports_group_pods_by_the_port_they_serve() {
        let api = api();
        web_service(&api, json!("web"));
        pod(&api, "a", json!({"app": "web"}), json!([{"name": "web", "containerPort": 8080}]), "10.42.0.1", true);
        pod(&api, "b", json!({"app": "web"}), json!([{"name": "web", "containerPort": 9090}]), "10.42.0.2", true);
        pod(&api, "c", json!({"app": "web"}), json!([{"name": "web", "containerPort": 8080}]), "10.42.0.3", true);
        // Without the named port the pod cannot serve the Service.
        pod(&api, "d", json!({"app": "web"}), json!([{"name": "metrics", "containerPort": 9100}]), "10.42.0.4", true);
        reconcile_service(&api, "default", "web").unwrap();

        let ep = endpoints(&api, "web").unwrap();
        let mut by_port: Vec<(i64, Vec<String>)> =
            ep["subsets"].as_array().unwrap().iter().map(|ss| (ss["ports"][0]["port"].as_i64().unwrap(), ips(&ss["addresses"]))).collect();
        by_port.sort();
        assert_eq!(by_port, vec![(8080, vec!["10.42.0.1".to_string(), "10.42.0.3".to_string()]), (9090, vec!["10.42.0.2".to_string()])]);
        let mut slice_ports: Vec<(i64, Vec<String>)> =
            slices(&api, "web").iter().map(|sl| (sl["ports"][0]["port"].as_i64().unwrap(), slice_ips(sl))).collect();
        slice_ports.sort();
        assert_eq!(slice_ports, by_port);

        // One group gone: its slice is removed.
        api.delete_named("", "pods", "default", "b").unwrap();
        reconcile_service(&api, "default", "web").unwrap();
        let sl = slices(&api, "web");
        assert_eq!(sl.len(), 1);
        assert_eq!(sl[0]["ports"][0]["port"], 8080);
    }

    #[test]
    fn named_ports_match_protocol_and_include_only_restartable_init_containers() {
        let pod = json!({"spec":{
            "containers":[{"ports":[{"name":"dns","containerPort":8053}]}],
            "initContainers":[
                {"ports":[{"name":"dns","protocol":"UDP","containerPort":1053}]},
                {"restartPolicy":"Always","ports":[{"name":"dns","protocol":"UDP","containerPort":5353}]}
            ]
        }});
        let resolve = |protocol| target_port(&json!({"targetPort":"dns","protocol":protocol}), Some(&pod));
        assert_eq!(resolve("TCP"), Some(8053));
        assert_eq!(resolve("UDP"), Some(5353));
        assert_eq!(resolve("SCTP"), None);
    }

    #[test]
    fn numeric_string_target_ports_are_ports() {
        // Validation rejects such a port now; one stored before still works.
        let api = api();
        web_service(&api, json!(80));
        let mut svc = api.get_object("", "services", "default", "web").unwrap();
        svc["spec"]["ports"][0]["targetPort"] = json!("8443");
        api.store().update(ObjectKey::new("", "services", "default", "web"), svc, None).unwrap();
        web_pod(&api, "a", "10.42.0.1", true);
        reconcile_service(&api, "default", "web").unwrap();
        assert_eq!(endpoints(&api, "web").unwrap()["subsets"][0]["ports"][0]["port"], 8443);
    }

    #[test]
    fn pods_in_the_service_subdomain_get_hostnames() {
        let api = api();
        web_service(&api, json!(80));
        let p = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "web-0", "labels": {"app": "web"}},
            "spec": {"hostname": "web-0", "subdomain": "web", "containers": [{"name": "c", "image": "nginx:1"}]}});
        let created = api.create_object("", "pods", Some("default"), p).unwrap();
        util::write_status(&api, "", "pods", &created, json!({"podIP": "10.42.0.1", "conditions": [{"type": "Ready", "status": "True"}]})).unwrap();
        let p = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "other", "labels": {"app": "web"}},
            "spec": {"hostname": "other", "subdomain": "elsewhere", "containers": [{"name": "c", "image": "nginx:1"}]}});
        let created = api.create_object("", "pods", Some("default"), p).unwrap();
        util::write_status(&api, "", "pods", &created, json!({"podIP": "10.42.0.2", "conditions": [{"type": "Ready", "status": "True"}]})).unwrap();
        reconcile_service(&api, "default", "web").unwrap();

        let ep = endpoints(&api, "web").unwrap();
        let addrs = ep["subsets"][0]["addresses"].as_array().unwrap();
        let hostname = |n: &str| addrs.iter().find(|a| a["targetRef"]["name"] == n).unwrap().get("hostname").cloned();
        assert_eq!(hostname("web-0"), Some(json!("web-0")));
        assert_eq!(hostname("other"), None);
        let sl = &slices(&api, "web")[0];
        let ends = sl["endpoints"].as_array().unwrap();
        assert_eq!(ends.iter().find(|e| e["targetRef"]["name"] == "web-0").unwrap()["hostname"], "web-0");
        assert!(ends.iter().find(|e| e["targetRef"]["name"] == "other").unwrap().get("hostname").is_none());
    }

    #[test]
    fn no_ready_endpoints_leave_one_empty_slice() {
        let api = api();
        web_service(&api, json!(80));
        web_pod(&api, "a", "10.42.0.1", true);
        reconcile_service(&api, "default", "web").unwrap();
        api.delete_named("", "pods", "default", "a").unwrap();
        reconcile_service(&api, "default", "web").unwrap();

        assert_eq!(endpoints(&api, "web").unwrap()["subsets"], json!([]));
        let sl = slices(&api, "web");
        assert_eq!(sl.len(), 1);
        assert_eq!(sl[0]["endpoints"], json!([]));
        assert_eq!(sl[0]["ports"], json!([]));
    }

    #[test]
    fn existing_endpoints_are_updated_and_labeled() {
        let api = api();
        api.create_object("", "endpoints", Some("default"), json!({"apiVersion": "v1", "kind": "Endpoints", "metadata": {"name": "web"}}))
            .unwrap();
        web_service(&api, json!(80));
        web_pod(&api, "a", "10.42.0.1", true);
        reconcile_service(&api, "default", "web").unwrap();

        let ep = endpoints(&api, "web").unwrap();
        assert_eq!(util::labels_of(&ep).get(MANAGED_BY), Some(&json!(ENDPOINTS_MANAGER)));
        assert_eq!(ips(&ep["subsets"][0]["addresses"]), ["10.42.0.1"]);

        web_pod(&api, "b", "10.42.0.2", true);
        reconcile_service(&api, "default", "web").unwrap();
        assert_eq!(ips(&endpoints(&api, "web").unwrap()["subsets"][0]["addresses"]), ["10.42.0.1", "10.42.0.2"]);
    }

    #[test]
    fn service_labels_are_copied_to_new_endpoints() {
        let api = api();
        api.create_object(
            "",
            "services",
            Some("default"),
            json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": "web", "labels": {"team": "a"}},
                "spec": {"selector": {"app": "web"}, "ports": [{"port": 80}]}}),
        )
        .unwrap();
        reconcile_service(&api, "default", "web").unwrap();
        let labels = util::labels_of(&endpoints(&api, "web").unwrap()).clone();
        assert_eq!(labels.get("team"), Some(&json!("a")));
        assert_eq!(labels.get(MANAGED_BY), Some(&json!(ENDPOINTS_MANAGER)));
    }

    #[test]
    fn deleting_a_service_removes_only_managed_endpoints() {
        let api = api();
        web_service(&api, json!(80));
        reconcile_service(&api, "default", "web").unwrap();
        assert!(endpoints(&api, "web").is_some());
        api.delete_named("", "services", "default", "web").unwrap();
        reconcile_service(&api, "default", "web").unwrap();
        assert!(endpoints(&api, "web").is_none());

        // Hand-written Endpoints with no Service stay.
        api.create_object("", "endpoints", Some("default"), json!({"apiVersion": "v1", "kind": "Endpoints", "metadata": {"name": "ext"}}))
            .unwrap();
        reconcile_service(&api, "default", "ext").unwrap();
        assert!(endpoints(&api, "ext").is_some());
    }

    #[test]
    fn a_service_being_deleted_gets_no_endpoints() {
        let api = api();
        api.create_object(
            "",
            "services",
            Some("default"),
            json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": "web", "finalizers": ["example.com/hold"]},
                "spec": {"selector": {"app": "web"}, "ports": [{"port": 80}]}}),
        )
        .unwrap();
        api.delete_named("", "services", "default", "web").unwrap();
        assert!(util::is_deleting(&api.get_object("", "services", "default", "web").unwrap()));
        reconcile_service(&api, "default", "web").unwrap();
        assert!(endpoints(&api, "web").is_none());
        assert!(slices(&api, "web").is_empty());
    }

    #[test]
    fn load_balancers_get_a_ready_node_address() {
        let api = api();
        ready_node(&api, "a", "192.168.1.10", false);
        ready_node(&api, "b", "192.168.1.11", true);
        service(&api, "lb", json!({"type": "LoadBalancer", "selector": {"app": "web"}, "ports": [{"port": 80}]}));
        service(&api, "plain", json!({"selector": {"app": "web"}, "ports": [{"port": 80}]}));
        reconcile_service(&api, "default", "lb").unwrap();
        reconcile_service(&api, "default", "plain").unwrap();

        let lb = api.get_object("", "services", "default", "lb").unwrap();
        assert_eq!(lb.pointer("/status/loadBalancer"), Some(&json!({"ingress": [{"ip": "192.168.1.11", "ipMode": "VIP"}]})));
        let plain = api.get_object("", "services", "default", "plain").unwrap();
        assert!(plain.pointer("/status/loadBalancer/ingress").is_none());

        let rv = s(&lb, "/metadata/resourceVersion").to_string();
        reconcile_service(&api, "default", "lb").unwrap();
        assert_eq!(s(&api.get_object("", "services", "default", "lb").unwrap(), "/metadata/resourceVersion"), rv);
    }

    #[test]
    fn external_service_dataplane_leaves_load_balancer_status_to_its_owner() {
        let mut api = api();
        api.node_integrations.service_dataplane = crate::kube::agent::ServiceDataplane::External;
        ready_node(&api, "a", "192.168.1.10", true);
        service(&api, "lb", json!({"type": "LoadBalancer", "selector": {"app": "web"}, "ports": [{"port": 80}]}));
        reconcile_service(&api, "default", "lb").unwrap();
        let lb = api.get_object("", "services", "default", "lb").unwrap();
        assert!(lb.pointer("/status/loadBalancer/ingress").is_none());
        let status = json!({"loadBalancer": {"ingress": [{"ip": "192.0.2.10"}]}});
        util::write_status(&api, "", "services", &lb, status.clone()).unwrap();
        reconcile_service(&api, "default", "lb").unwrap();
        assert_eq!(api.get_object("", "services", "default", "lb").unwrap()["status"], status);
    }

    #[test]
    fn named_load_balancers_keep_external_status_and_get_endpoints() {
        let api = api();
        ready_node(&api, "node", "192.168.1.10", true);
        web_pod(&api, "web", "10.42.0.1", true);
        let external = service(&api, "external", json!({"type": "LoadBalancer", "loadBalancerClass": "example.net/frontend",
            "selector": {"app": "web"}, "ports": [{"port": 80}]}));
        let bundled = service(&api, "bundled", json!({"type": "LoadBalancer", "ports": [{"port": 81}]}));
        reconcile_service(&api, "default", "external").unwrap();
        reconcile_service(&api, "default", "bundled").unwrap();
        assert!(api.get_object("", "services", "default", "external").unwrap().pointer("/status/loadBalancer/ingress").is_none());
        assert_ne!(api.get_object("", "services", "default", "bundled").unwrap()["status"], bundled["status"]);

        let status = json!({"loadBalancer": {"ingress": [{"hostname": "frontend.example.net"}, {"ip": "192.0.2.42", "ipMode": "Proxy"}]}});
        util::write_status(&api, "", "services", &external, status.clone()).unwrap();
        let current = api.get_object("", "services", "default", "external").unwrap();
        for _ in 0..2 {
            reconcile_service(&api, "default", "external").unwrap();
        }
        assert_eq!(api.get_object("", "services", "default", "external"), Some(current));
        assert_eq!(ips(&endpoints(&api, "external").unwrap()["subsets"][0]["addresses"]), ["10.42.0.1"]);
        assert_eq!(slice_ips(&slices(&api, "external")[0]), ["10.42.0.1"]);
    }

    #[test]
    fn load_balancers_prefer_a_nodes_external_ip() {
        let api = api();
        let created = api.create_object("", "nodes", None, json!({"apiVersion": "v1", "kind": "Node", "metadata": {"name": "cloud"}})).unwrap();
        let status = json!({"addresses": [{"type": "InternalIP", "address": "10.70.1.4"}, {"type": "ExternalIP", "address": "203.0.113.7"}],
            "conditions": [{"type": "Ready", "status": "True"}]});
        util::write_status(&api, "", "nodes", &created, status).unwrap();
        service(&api, "lb", json!({"type": "LoadBalancer", "selector": {"app": "web"}, "ports": [{"port": 80}]}));
        reconcile_service(&api, "default", "lb").unwrap();
        let lb = api.get_object("", "services", "default", "lb").unwrap();
        assert_eq!(lb.pointer("/status/loadBalancer/ingress/0/ip"), Some(&json!("203.0.113.7")));
    }

    #[test]
    fn load_balancers_fall_back_to_any_node_address() {
        let api = api();
        ready_node(&api, "a", "192.168.1.10", false);
        service(&api, "lb", json!({"type": "LoadBalancer", "selector": {"app": "web"}, "ports": [{"port": 80}]}));
        reconcile_service(&api, "default", "lb").unwrap();
        let lb = api.get_object("", "services", "default", "lb").unwrap();
        assert_eq!(lb.pointer("/status/loadBalancer/ingress/0/ip"), Some(&json!("192.168.1.10")));
    }

    #[test]
    fn selectorless_services_mirror_hand_written_endpoints() {
        let api = api();
        service(&api, "ext", json!({"ports": [{"port": 5432}]}));
        let ep = json!({"apiVersion": "v1", "kind": "Endpoints", "metadata": {"name": "ext"}, "subsets": [
            {"addresses": [{"ip": "10.0.0.1", "hostname": "db-0", "nodeName": "n1"}], "notReadyAddresses": [{"ip": "10.0.0.2"}],
             "ports": [{"name": "pg", "port": 5432, "protocol": "TCP"}]},
            {"addresses": [{"ip": "10.0.0.3"}], "ports": [{"name": "pg", "port": 6432, "protocol": "TCP"}]},
        ]});
        api.create_object("", "endpoints", Some("default"), ep).unwrap();
        reconcile_service(&api, "default", "ext").unwrap();

        let svc = api.get_object("", "services", "default", "ext").unwrap();
        let mut sl = slices(&api, "ext");
        assert_eq!(sl.len(), 2);
        sl.sort_by_key(|x| x["ports"][0]["port"].as_i64());
        assert_eq!(
            util::labels_of(&sl[0]).get("endpointslice.kubernetes.io/managed-by"),
            Some(&json!("endpointslicemirroring-controller.k8s.io"))
        );
        assert!(util::controlled_by(&sl[0], &util::uid(&svc)));
        assert_eq!(
            sl[0]["endpoints"],
            json!([
                {"addresses": ["10.0.0.1"], "conditions": {"ready": true}, "hostname": "db-0", "nodeName": "n1"},
                {"addresses": ["10.0.0.2"], "conditions": {"ready": false}},
            ])
        );
        assert_eq!(sl[0]["ports"], json!([{"name": "pg", "port": 5432, "protocol": "TCP"}]));
        assert_eq!(slice_ips(&sl[1]), ["10.0.0.3"]);
        // The Endpoints are the user's: not relabeled or rewritten.
        assert!(util::labels_of(&endpoints(&api, "ext").unwrap()).get(MANAGED_BY).is_none());

        // One subset left: one slice, updated in place.
        let mut ep = endpoints(&api, "ext").unwrap();
        ep["subsets"] = json!([{"addresses": [{"ip": "10.0.0.9"}], "ports": [{"name": "pg", "port": 5432, "protocol": "TCP"}]}]);
        api.update_object("", "endpoints", ep).unwrap();
        reconcile_service(&api, "default", "ext").unwrap();
        let sl = slices(&api, "ext");
        assert_eq!(sl.len(), 1);
        assert_eq!(slice_ips(&sl[0]), ["10.0.0.9"]);

        // skip-mirror: no slices.
        let mut ep = endpoints(&api, "ext").unwrap();
        ep["metadata"]["labels"] = json!({"endpointslice.kubernetes.io/skip-mirror": "true"});
        api.update_object("", "endpoints", ep).unwrap();
        reconcile_service(&api, "default", "ext").unwrap();
        assert!(slices(&api, "ext").is_empty());
    }

    #[test]
    fn selectorless_services_without_endpoints_have_no_slices() {
        let api = api();
        service(&api, "ext", json!({"selector": {}, "ports": [{"port": 5432}]}));
        reconcile_service(&api, "default", "ext").unwrap();
        assert!(slices(&api, "ext").is_empty());
        assert!(endpoints(&api, "ext").is_none());
    }

    #[test]
    fn namespaces_get_the_cluster_ca_bundle() {
        let api = api();
        let ca = api.tls().expect("in-memory TLS").ca_pem().to_string();
        api.create_object("", "namespaces", None, json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": "team"}})).unwrap();
        reconcile_namespace(&api, "team").unwrap();
        let cm = api.get_object("", "configmaps", "team", ROOT_CA_CONFIGMAP).unwrap();
        assert_eq!(cm["data"], json!({"ca.crt": ca}));
        assert!(cm.pointer("/metadata/annotations/kubernetes.io~1description").is_some());
        assert!(api.get_object("", "configmaps", "team", "extension-apiserver-authentication").is_none());

        // Edited by hand: put back.
        let mut edited = cm.clone();
        edited["data"] = json!({"ca.crt": "tampered"});
        api.update_object("", "configmaps", edited).unwrap();
        reconcile_namespace(&api, "team").unwrap();
        assert_eq!(api.get_object("", "configmaps", "team", ROOT_CA_CONFIGMAP).unwrap()["data"], json!({"ca.crt": ca}));

        // Unchanged: no write.
        let rv = s(&api.get_object("", "configmaps", "team", ROOT_CA_CONFIGMAP).unwrap(), "/metadata/resourceVersion").to_string();
        reconcile_namespace(&api, "team").unwrap();
        assert_eq!(s(&api.get_object("", "configmaps", "team", ROOT_CA_CONFIGMAP).unwrap(), "/metadata/resourceVersion"), rv);

        assert_eq!(reconcile_namespace(&api, "missing").unwrap(), None);
        assert!(api.get_object("", "configmaps", "missing", ROOT_CA_CONFIGMAP).is_none());
    }

    #[test]
    fn kube_system_gets_the_extension_apiserver_authentication() {
        let api = api();
        let ca = api.tls().unwrap().ca_pem().to_string();
        let _ = api.delete_named("", "configmaps", "kube-system", "extension-apiserver-authentication");
        reconcile_namespace(&api, "kube-system").unwrap();
        let cm = api.get_object("", "configmaps", "kube-system", "extension-apiserver-authentication").unwrap();
        assert_eq!(cm["data"]["client-ca-file"], json!(ca));
        assert_eq!(cm["data"]["requestheader-client-ca-file"], json!(api.tls().unwrap().metrics_proxy_ca()));
        assert_ne!(cm["data"]["requestheader-client-ca-file"], json!(ca));
        assert_eq!(cm["data"]["requestheader-allowed-names"], "[\"front-proxy-client\"]");
        let mut legacy = cm;
        let legacy_ca = api.tls().unwrap().legacy_proxy_ca();
        assert_ne!(legacy_ca, api.tls().unwrap().metrics_proxy_ca());
        legacy["data"]["requestheader-client-ca-file"] = json!(legacy_ca);
        legacy["data"]["operator-key"] = json!("retained");
        api.update_object("", "configmaps", legacy).unwrap();
        reconcile_namespace(&api, "kube-system").unwrap();
        let cm = api.get_object("", "configmaps", "kube-system", "extension-apiserver-authentication").unwrap();
        assert_eq!(cm["data"]["requestheader-client-ca-file"], api.tls().unwrap().metrics_proxy_ca());
        assert_eq!(cm["data"]["operator-key"], "retained");
        assert!(api.get_object("", "configmaps", "kube-system", ROOT_CA_CONFIGMAP).is_some());
    }

    #[test]
    fn terminating_namespaces_get_nothing() {
        let api = api();
        let mut ns = api.create_object("", "namespaces", None, json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": "gone"}})).unwrap();
        ns["metadata"]["deletionTimestamp"] = json!(util::rfc3339(util::now()));
        api.store().update(ObjectKey::new("", "namespaces", "", "gone"), ns, None).unwrap();
        reconcile_namespace(&api, "gone").unwrap();
        assert!(api.get_object("", "configmaps", "gone", ROOT_CA_CONFIGMAP).is_none());
    }

    #[test]
    fn events_older_than_the_ttl_expire() {
        let api = api();
        let now = util::now();
        let stamp = |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let event = |name: &str, extra: Value| {
            let mut e = json!({"apiVersion": "v1", "kind": "Event", "metadata": {"name": name},
                "involvedObject": {"kind": "Pod", "name": "p"}, "reason": "Started"});
            for (k, v) in extra.as_object().unwrap() {
                e[k] = v.clone();
            }
            api.create_object("", "events", Some("default"), e).unwrap();
            // Recorded long ago: the server stamped creation just now.
            let mut stored = api.get_object("", "events", "default", name).unwrap();
            stored["metadata"]["creationTimestamp"] = json!(stamp(now - chrono::Duration::hours(3)));
            api.store().update(ObjectKey::new("", "events", "default", name), stored, None).unwrap();
        };
        event("old", json!({"lastTimestamp": stamp(now - chrono::Duration::hours(2))}));
        event("recent", json!({"lastTimestamp": stamp(now - chrono::Duration::minutes(10))}));
        // Old last timestamp, but the series was seen just now.
        event("series", json!({"lastTimestamp": stamp(now - chrono::Duration::hours(2)), "series": {"count": 3, "lastObservedTime": stamp(now)}}));

        assert_eq!(api.expire_event("default","old").unwrap(),None);
        let next = api.expire_event("default","recent").unwrap().unwrap();
        assert!((2990..=3000).contains(&next.as_secs()));
        assert!(api.expire_event("default","series").unwrap().unwrap().as_secs() >= 3590);
        assert!(api.get_object("", "events", "default", "old").is_none());
        assert!(api.get_object("", "events", "default", "recent").is_some());
        assert!(api.get_object("", "events", "default", "series").is_some());
    }

    #[test]
    fn quota_status_mirrors_hard_and_counts_usage() {
        let api = api();
        let quota = json!({"apiVersion": "v1", "kind": "ResourceQuota", "metadata": {"name": "q"},
            "spec": {"hard": {"pods": "10", "requests.cpu": "4", "services": "5"}}});
        api.create_object("", "resourcequotas", Some("default"), quota).unwrap();
        for (name, cpu) in [("a", "250m"), ("b", "500m")] {
            let p = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name},
                "spec": {"containers": [{"name": "c", "image": "nginx:1", "resources": {"requests": {"cpu": cpu}}}]}});
            api.create_object("", "pods", Some("default"), p).unwrap();
        }
        reconcile_quota(&api, "default", "q").unwrap();

        let status = api.get_object("", "resourcequotas", "default", "q").unwrap()["status"].clone();
        assert_eq!(status["hard"], json!({"pods": "10", "requests.cpu": "4", "services": "5"}));
        assert_eq!(status["used"]["pods"], "2");
        assert_eq!(status["used"]["requests.cpu"], "750m");
        // The bootstrap `kubernetes` Service is in default.
        assert_eq!(status["used"]["services"], "1");

        assert_eq!(reconcile_quota(&api, "default", "missing").unwrap(), None);
    }

    fn pdb(api: &ApiState, spec: Value) {
        let mut spec = spec;
        spec["selector"] = json!({"matchLabels": {"app": "web"}});
        let pdb = json!({"apiVersion": "policy/v1", "kind": "PodDisruptionBudget", "metadata": {"name": "web"}, "spec": spec});
        match api.get_object("policy", "poddisruptionbudgets", "default", "web") {
            Some(mut existing) => {
                existing["spec"] = pdb["spec"].clone();
                api.update_object("policy", "poddisruptionbudgets", existing).unwrap();
            }
            None => {
                api.create_object("policy", "poddisruptionbudgets", Some("default"), pdb).unwrap();
            }
        }
        reconcile_pdb(api, "default", "web").unwrap();
    }

    fn pdb_status(api: &ApiState) -> Value {
        api.get_object("policy", "poddisruptionbudgets", "default", "web").unwrap()["status"].clone()
    }

    /// Four matching pods, three of them ready, plus pods that do not count.
    fn pdb_pods(api: &ApiState) {
        for (name, ready) in [("a", true), ("b", true), ("c", true), ("d", false)] {
            web_pod(api, name, &format!("10.42.0.{}", name.len()), ready);
        }
        pod(api, "other", json!({"app": "db"}), json!([]), "10.42.1.1", true);
        let done = web_pod(api, "done", "10.42.1.2", true);
        util::write_status(api, "", "pods", &done, json!({"phase": "Failed"})).unwrap();
    }

    #[test]
    fn pdb_uses_controller_scale_when_replicas_are_missing() -> anyhow::Result<()> {
        let api = api();
        let rs = api.create_object("apps", "replicasets", Some("default"), json!({
            "metadata":{"name":"web"},
            "spec":{"replicas":4, "selector":{"matchLabels":{"app":"web"}},
                "template":{"metadata":{"labels":{"app":"web"}},"spec":{"containers":[{"name":"app","image":"nginx"}]}}}
        }))?;
        for name in ["a", "b"] {
            let mut pod = web_pod(&api, name, "", true);
            pod["metadata"]["ownerReferences"] = json!([util::owner_ref(&rs)]);
            api.update_object("", "pods", pod)?;
        }
        let pod = api.get_object("", "pods", "default", "a").unwrap();
        for (spec, desired) in [
            (json!({"minAvailable":"50%"}), 2),
            (json!({"minAvailable":"75%"}), 3),
            (json!({"maxUnavailable":1}), 3),
            (json!({"maxUnavailable":"25%"}), 3),
        ] {
            pdb(&api, spec);
            let denied = api.check_disruption_budgets("default", &pod, true);
            assert_eq!(denied.err().map(|e| e.code.as_u16()), Some(429));
            let st = pdb_status(&api);
            assert_eq!(st["expectedPods"], 4);
            assert_eq!(st["desiredHealthy"], desired);
            assert_eq!(st["currentHealthy"], 2);
        }
        pdb(&api, json!({"minAvailable":1}));
        assert_eq!(pdb_status(&api)["expectedPods"], 2);
        api.check_disruption_budgets("default", &pod, true)?;
        Ok(())
    }

    #[test]
    fn pdb_sums_builtin_targets_and_keeps_the_target_during_deletion() -> anyhow::Result<()> {
        let api = api();
        for (group, resource, version, kind, name, replicas) in [
            ("", "replicationcontrollers", "v1", "ReplicationController", "legacy", 2),
            ("apps", "statefulsets", "apps/v1", "StatefulSet", "db", 3),
        ] {
            let owner = api.store().create(ObjectKey::new(group, resource, "default", name), json!({
                "apiVersion":version,"kind":kind,"metadata":{"name":name,"uid":name},"spec":{"replicas":replicas}
            })).unwrap();
            let mut pod = web_pod(&api, name, "", true);
            pod["metadata"]["ownerReferences"] = json!([util::owner_ref(&owner)]);
            pod["metadata"]["finalizers"] = json!(["example.org/hold"]);
            api.update_object("", "pods", pod)?;
        }
        api.delete_named("", "pods", "default", "db")?;
        pdb(&api, json!({"minAvailable":"50%"}));
        let st = pdb_status(&api);
        assert_eq!(st["expectedPods"], 5);
        assert_eq!(st["desiredHealthy"], 3);
        assert_eq!(st["currentHealthy"], 1);
        assert_eq!(st["disruptionsAllowed"], 0);
        Ok(())
    }

    #[test]
    fn pdb_counts_a_deployment_once_during_a_rollout_and_rejects_stale_owners() {
        let api = api();
        let save = |resource, obj: Value| {
            api.store().create(ObjectKey::new("apps", resource, "default", s(&obj, "/metadata/name")), obj).unwrap()
        };
        let deploy = save("deployments", json!({
            "apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"web","uid":"deploy"},"spec":{"replicas":3}
        }));
        for name in ["old", "new"] {
            let rs = save("replicasets", json!({
                "apiVersion":"apps/v1","kind":"ReplicaSet",
                "metadata":{"name":name,"uid":name,"ownerReferences":[util::owner_ref(&deploy)]},"spec":{"replicas":2}
            }));
            for index in 0..2 {
                let mut pod = web_pod(&api, &format!("{name}-{index}"), "", true);
                pod["metadata"]["ownerReferences"] = json!([util::owner_ref(&rs)]);
                api.update_object("", "pods", pod).unwrap();
            }
        }
        pdb(&api, json!({"minAvailable":"100%"}));
        let st = pdb_status(&api);
        assert_eq!(st["expectedPods"], 3);
        assert_eq!(st["disruptionsAllowed"], 1);
        let mut replica = api.get_object("", "pods", "default", "old-0").unwrap();
        replica["metadata"]["ownerReferences"][0]["uid"] = json!("obsolete");
        api.update_object("", "pods", replica).unwrap();
        reconcile_pdb(&api, "default", "web").unwrap();
        let st = pdb_status(&api);
        assert_eq!(st["disruptionsAllowed"], 0);
        assert_eq!(st["conditions"][0]["reason"], "SyncFailed");
    }

    #[test]
    fn pdb_min_available_allows_the_surplus() {
        let api = api();
        pdb_pods(&api);
        pdb(&api, json!({"minAvailable": 2}));
        let st = pdb_status(&api);
        assert_eq!((st["expectedPods"].as_i64(), st["currentHealthy"].as_i64()), (Some(4), Some(3)));
        assert_eq!(st["desiredHealthy"], 2);
        assert_eq!(st["disruptionsAllowed"], 1);
        let cond = &st["conditions"][0];
        assert_eq!((cond["type"].as_str(), cond["status"].as_str(), cond["reason"].as_str()), (Some("DisruptionAllowed"), Some("True"), Some("SufficientPods")));
        assert_eq!(st["observedGeneration"], 1);

        // 75% of four, rounded up: three, all of the healthy ones.
        pdb(&api, json!({"minAvailable": "75%"}));
        let st = pdb_status(&api);
        assert_eq!(st["desiredHealthy"], 3);
        assert_eq!(st["disruptionsAllowed"], 0);
        assert_eq!(st["conditions"][0]["status"], "False");
        assert_eq!(st["conditions"][0]["reason"], "InsufficientPods");
    }

    #[test]
    fn pdb_max_unavailable_counts_from_the_expected_pods() {
        let api = api();
        pdb_pods(&api);
        pdb(&api, json!({"maxUnavailable": 2}));
        let st = pdb_status(&api);
        assert_eq!(st["desiredHealthy"], 2);
        assert_eq!(st["disruptionsAllowed"], 1);

        // 25% of four is one: three must stay, and one is already down.
        pdb(&api, json!({"maxUnavailable": "25%"}));
        let st = pdb_status(&api);
        assert_eq!(st["desiredHealthy"], 3);
        assert_eq!(st["disruptionsAllowed"], 0);

        // More unavailable than pods: nothing is desired.
        pdb(&api, json!({"maxUnavailable": 10}));
        assert_eq!(pdb_status(&api)["desiredHealthy"], 0);
        assert_eq!(pdb_status(&api)["disruptionsAllowed"], 3);
    }

    #[test]
    fn pdb_without_bounds_wants_every_pod() {
        let api = api();
        pdb_pods(&api);
        pdb(&api, json!({}));
        let st = pdb_status(&api);
        assert_eq!(st["desiredHealthy"], 4);
        assert_eq!(st["disruptionsAllowed"], 0);
    }

    #[test]
    fn pdb_reconcile_cannot_spend_a_pending_eviction_twice() -> anyhow::Result<()> {
        let api = api();
        let first = web_pod(&api, "first", "10.42.0.1", true);
        let second = web_pod(&api, "second", "10.42.0.2", true);
        pdb(&api, json!({"minAvailable":1}));
        // Pause between the eviction handler's budget write and Pod deletion.
        api.check_disruption_budgets("default", &first, false)?;
        assert_eq!(pdb_status(&api)["disruptionsAllowed"], 0);
        let retry = reconcile_pdb(&api, "default", "web")?;
        let refused = api.check_disruption_budgets("default", &second, true);
        assert_eq!(refused.err().map(|e| e.code.as_u16()), Some(429));
        assert_eq!(pdb_status(&api)["currentHealthy"], 1);
        assert!(retry.is_some_and(|delay| !delay.is_zero() && delay.as_secs() <= 120));

        // A failed deletion cannot consume the allowance forever.
        let mut budget = api.get_object("policy", "poddisruptionbudgets", "default", "web").unwrap();
        budget["status"]["disruptedPods"]["first"] = json!(util::rfc3339(util::now() - chrono::Duration::seconds(121)));
        api.update_status("policy", "poddisruptionbudgets", budget)?;
        assert_eq!(reconcile_pdb(&api, "default", "web")?, None);
        assert!(pdb_status(&api)["disruptedPods"]["first"].is_null());
        api.check_disruption_budgets("default", &second, true)?;
        Ok(())
    }

    #[test]
    fn pdb_keeps_disrupted_pods_and_ignores_deleting_ones() {
        let api = api();
        pdb_pods(&api);
        // Held by a finalizer: deleting, so not counted.
        let p = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "leaving", "labels": {"app": "web"}, "finalizers": ["example.com/hold"]},
            "spec": {"nodeName": "n1", "containers": [{"name": "c", "image": "nginx:1"}]}});
        let created = api.create_object("", "pods", Some("default"), p).unwrap();
        util::write_status(&api, "", "pods", &created, json!({"phase": "Running", "conditions": [{"type": "Ready", "status": "True"}]})).unwrap();
        let _ = api.delete_named("", "pods", "default", "leaving");
        assert!(api.get_object("", "pods", "default", "leaving").is_none_or(|p| util::is_deleting(&p)));

        pdb(&api, json!({"minAvailable": 1}));
        let mut obj = api.get_object("policy", "poddisruptionbudgets", "default", "web").unwrap();
        let now = util::rfc3339(util::now());
        obj["status"]["disruptedPods"] = json!({"a": now, "leaving": now, "missing": now, "other": now});
        api.update_status("policy", "poddisruptionbudgets", obj).unwrap();
        reconcile_pdb(&api, "default", "web").unwrap();
        let st = pdb_status(&api);
        assert_eq!(st["expectedPods"], 4);
        assert_eq!(st["disruptedPods"], json!({"a": now}));
        assert_eq!(st["currentHealthy"], 2);
        assert_eq!(st["disruptionsAllowed"], 1);
        assert_eq!(st["conditions"].as_array().unwrap().len(), 1);

        assert_eq!(reconcile_pdb(&api, "default", "missing").unwrap(), None);
    }
}
