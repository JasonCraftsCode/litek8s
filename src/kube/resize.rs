//! Pod and container CPU and memory resize, shared by the Pod API, scheduler and node agent.

use std::cmp::Ordering;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    controllers::{scheduler, util},
    quantity, resources,
    server::{ApiError, ApiState},
    store::CommitFence,
    validation,
};

pub(crate) const RESOURCE: &str = "pod-resize-allocation";
pub(crate) const CONTAINERS: [(&str, &str); 2] = [
    ("containers", "containerStatuses"),
    ("initContainers", "initContainerStatuses"),
];
const RESOURCES: [&str; 2] = ["cpu", "memory"];

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn fields(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

pub(crate) fn status_for<'a>(pod: &'a Value, field: &str, name: &Value) -> Option<&'a Value> {
    list(&pod["status"][field])
        .iter()
        .find(|status| status.get("name") == Some(name))
}

fn quantities_equal(left: Option<&Value>, right: Option<&Value>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b || quantity::cmp_exact(a, b) == Some(Ordering::Equal),
        (None, None) => true,
        _ => false,
    }
}

pub(crate) fn lists_equal(left: &Value, right: &Value) -> bool {
    fields(left).all(|(name, value)| quantities_equal(Some(value), right.get(name)))
        && fields(left).count() == fields(right).count()
}

pub(crate) fn resources_equal(left: &Value, right: &Value) -> bool {
    lists_equal(&left["requests"], &right["requests"])
        && lists_equal(&left["limits"], &right["limits"])
        && list(&left["claims"]) == list(&right["claims"])
}

pub(crate) fn requirements(container: &Value) -> Value {
    let mut requirements = container
        .get("resources")
        .filter(|r| r.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if requirements.get("requests").is_none_or(Value::is_object) {
        validation::default_requests_to_limits(&mut requirements);
    }
    requirements
}

pub(crate) fn restart_required(
    container: &Value, actual: &Value, desired: &Value,
    before: super::agent::runtime::ContainerLimits, after: super::agent::runtime::ContainerLimits,
) -> bool {
    list(&container["resizePolicy"]).iter().any(|policy| {
        policy["restartPolicy"] == "RestartContainer" && match policy["resourceName"].as_str() {
            Some("cpu") => before.nano_cpus != after.nano_cpus || cpu_request(actual) != cpu_request(desired),
            Some("memory") => before.memory != after.memory
                || resources::memory_request_bytes(actual) != resources::memory_request_bytes(desired),
            _ => false,
        }
    })
}

fn qos(spec: &Value) -> &'static str {
    spec.as_object().map_or("BestEffort", super::defaults::qos_class)
}

/// The resize strategy retains the stored Pod outside Pod and container resources.
/// Matching by position rejects strategic patches that reorder, add or remove containers.
pub(super) fn prepare(old: &Value, submitted: &Value) -> Result<Value, Vec<String>> {
    if old
        .pointer("/metadata/annotations/kubernetes.io~1config.mirror")
        .is_some()
    {
        return Err(vec!["spec: Forbidden: static pods cannot be resized".into()]);
    }
    if old
        .pointer("/spec/os/name")
        .is_some_and(|name| name == "windows")
    {
        return Err(vec!["spec: Forbidden: windows pods cannot be resized".into()]);
    }
    let submitted_budget = &submitted["spec"]["resources"];
    if !submitted_budget.is_null() && !submitted_budget.is_object() {
        return Err(vec!["spec.resources: Invalid value: expected resource requirements".into()]);
    }
    if list(&old["status"]["containerStatuses"])
        .iter()
        .any(|status| {
            status.pointer("/state/running").is_some() && !status["resources"].is_object()
        })
    {
        return Err(vec!["spec: Forbidden: Pod running on node without support for resize".into()]);
    }

    let mut result = old.clone();
    let mut changed = false;
    for (field, statuses) in CONTAINERS {
        let current = list(&old["spec"][field]);
        if submitted["spec"]
            .get(field)
            .is_some_and(|cs| !cs.is_null() && !cs.is_array())
        {
            return Err(vec![format!(
                "spec.{field}: Invalid value: expected a container list"
            )]);
        }
        let incoming = list(&submitted["spec"][field]);
        if current.len() != incoming.len() {
            return Err(vec![format!(
                "spec.{field}: Forbidden: containers may not be added, removed, reordered, or renamed"
            )]);
        }
        let mut renamed = Vec::new();
        for (i, (a, b)) in current.iter().zip(incoming).enumerate() {
            if a["name"] != b["name"] {
                renamed.push(format!(
                    "spec.{field}[{i}].name: Forbidden: {field} may not be renamed or reordered on resize"
                ));
            }
        }
        if !renamed.is_empty() {
            return Err(renamed);
        }
        for (i, (old_container, new_container)) in current.iter().zip(incoming).enumerate() {
            let path = format!("spec.{field}[{i}]");
            if list(&old_container["resizePolicy"]) != list(&new_container["resizePolicy"]) {
                return Err(vec![format!(
                    "{path}.resizePolicy: Forbidden: resizePolicy is immutable"
                )]);
            }
            if new_container
                .get("resources")
                .is_some_and(|r| !r.is_object() && !r.is_null())
            {
                return Err(vec![format!(
                    "{path}.resources: Invalid value: expected resource requirements"
                )]);
            }
            let actual = requirements(old_container);
            let desired = requirements(new_container);
            validate_resources(&path, &actual, &desired).map_err(|error| vec![error])?;
            if resources_equal(&actual, &desired) {
                continue;
            }
            if list(&old_container["resizePolicy"])
                .iter()
                .any(|p| p["restartPolicy"] == "RestartContainer")
            {
                if field == "initContainers" && old_container["restartPolicy"] != "Always" {
                    return Err(vec![format!(
                        "{path}: Forbidden: non-sidecar init containers with a resize policy of RestartContainer cannot be resized"
                    )]);
                }
                if old["spec"]["restartPolicy"] == "Never" {
                    return Err(vec![format!(
                        "{path}.resizePolicy: Invalid value: must be 'NotRequired' when pod restartPolicy is 'Never'"
                    )]);
                }
            }

            changed = true;
            result["spec"][field][i]["resources"] = desired;
            if !util::s(old, "/spec/nodeName").is_empty() && !util::is_terminal(old) {
                seed_allocation(&mut result, statuses, old_container, &actual);
            }
        }
    }
    // A client predating Pod-level resources can omit the entire field.
    // Default after merging all container changes so the peak is computed
    // from the new app and init requirements, without RuntimeClass overhead.
    let prior = &old["spec"]["resources"];
    if submitted_budget.is_object() {
        result["spec"]["resources"] = submitted_budget.clone();
    }
    resources::default_pod_level_resources(&mut result);
    let budget = &result["spec"]["resources"];
    validate_resources("spec", prior, budget).map_err(|error| vec![error])?;
    if budget.is_object() {
        validate_budget(&result["spec"]).map_err(|error| vec![error])?;
    }
    if !resources_equal(prior, budget) {
        changed = true;
        if !util::s(old, "/spec/nodeName").is_empty() && !util::is_terminal(old) {
            // An empty applied budget distinguishes a first addition from
            // an initial start with an already admitted Pod-level budget.
            if old["status"].get("resources").is_none() {
                result["status"]["resources"] = prior.as_object().cloned().unwrap_or_default().into();
            }
            if old["status"].get("allocatedResources").is_none() {
                result["status"]["allocatedResources"] = resources::allocation(&old["spec"]);
            }
        }
    } else if prior.is_object() {
        result["spec"]["resources"] = prior.clone();
    } else if let Some(spec) = result["spec"].as_object_mut() {
        spec.remove("resources");
    }
    if qos(&old["spec"]) != qos(&result["spec"]) {
        return Err(vec![
            "spec: Invalid value: Pod QOS Class may not change as a result of resizing".into(),
        ]);
    }
    if changed {
        let generation = old
            .pointer("/metadata/generation")
            .and_then(Value::as_i64)
            .unwrap_or(1);
        result["metadata"]["generation"] = json!(generation + 1);
    }
    Ok(result)
}

fn validate_budget(spec: &Value) -> Result<(), String> {
    let budget = &spec["resources"];
    if budget.get("claims").is_some_and(|claims| !claims.is_array() || !list(claims).is_empty()) {
        return Err("spec.resources.claims: Forbidden: resource claims are not supported at Pod level".into());
    }
    for name in RESOURCES {
        if let Some(request) = budget["requests"].get(name).and_then(resources::nanos_of)
            && let Some(peak) = spec.as_object().and_then(|fields| resources::container_request_peak(fields, name))
            && request < peak
        {
            return Err(format!("spec.resources.requests.{name}: Invalid value: must cover aggregate container requests"));
        }
        if let Some(limit) = budget["limits"].get(name) {
            for (index, container) in list(&spec["containers"]).iter().enumerate() {
                if quantity::cmp_exact(&container["resources"]["limits"][name], limit) == Some(Ordering::Greater) {
                    return Err(format!("spec.containers[{index}].resources.limits.{name}: Invalid value: must be less than or equal to Pod limit"));
                }
            }
        }
    }
    Ok(())
}

/// Admission compares the whole Pod with the Node's capacity. Competition
/// with other Pods only defers the allocation and is handled by the agent.
pub(super) fn validate_node(api: &ApiState, old: &Value, pod: &Value) -> Result<(), ApiError> {
    let node_name = util::s(pod, "/spec/nodeName");
    if node_name.is_empty() || old["metadata"]["generation"] == pod["metadata"]["generation"] {
        return Ok(());
    }
    let name = util::name(pod);
    let forbidden = |message: String| {
        ApiError::new(
            hyper::StatusCode::FORBIDDEN,
            "Forbidden",
            format!(r#"pods "{name}" is forbidden: {message}"#),
        )
    };
    let node = api
        .get_object("", "nodes", "", node_name)
        .ok_or_else(|| forbidden(format!("node {node_name:?} not found")))?;
    let denied = |reason: &str, message: String| {
        forbidden(message).with_details(json!({
            "name": name, "kind": "pods", "causes": [{"reason": reason}]
        }))
    };
    if let Some(os) = node["metadata"]["labels"]["kubernetes.io/os"].as_str()
        && os != "linux"
    {
        return Err(denied(
            "UnsupportedPlatform",
            format!("pod resize is only supported on linux nodes, node {node_name:?} is {os:?}"),
        ));
    }

    if pod["spec"]["resources"].is_object()
        && let Some(runtime) = node["status"]["nodeInfo"]["containerRuntimeVersion"].as_str()
        && !runtime.starts_with("crun://")
    {
        return Err(denied("UnsupportedPlatform", format!("Pod-level resize is unsupported by runtime {runtime:?}")));
    }

    let (cpu, memory) = scheduler::pod_requests(&pod["spec"]);
    let mut excess = Vec::new();
    for (resource, requested, scale) in [("cpu", cpu, 1), ("memory", memory, 1000)] {
        let available = quantity::milli_of(&node["status"]["allocatable"][resource]).unwrap_or(0);
        let allocatable = available / scale;
        if requested > allocatable {
            excess.push(format!("{resource}, requested: {requested}, allocatable: {allocatable}"));
        }
    }
    if !excess.is_empty() {
        return Err(denied(
            "NodeCapacity",
            format!("node didn't have enough allocatable resources: {}", excess.join("; ")),
        ));
    }
    Ok(())
}

/// A bound Pod may already be starting when its first resize is submitted.
/// Keep the admission baseline even if it has not reported its first attempt.
fn seed_allocation(pod: &mut Value, field: &str, container: &Value, actual: &Value) {
    if pod["status"].is_null() {
        pod["status"] = json!({});
    }
    let Some(status) = pod["status"].as_object_mut() else {
        return;
    };
    let Some(entries) = status
        .entry(field)
        .or_insert_with(|| json!([]))
        .as_array_mut()
    else {
        return;
    };
    let index = entries
        .iter()
        .position(|s| s["name"] == container["name"])
        .unwrap_or_else(|| {
            entries.push(json!({
            "name": container["name"], "image": container["image"], "imageID": "", "ready": false,
            "restartCount": 0, "state": {"waiting": {"reason": "ContainerCreating"}},
        }));
            entries.len() - 1
        });
    let status = &mut entries[index];
    if status.get("allocatedResources").is_none() {
        status["allocatedResources"] = request_map(actual);
    }
    let id = util::s(status, "/containerID");
    if status.get("resources").is_none() && (id.is_empty() || id.starts_with("crun://")) {
        // Keep the previous limits for a first start or an older crun attempt.
        status["resources"] = actual.clone();
    }
}

fn validate_resources(path: &str, actual: &Value, desired: &Value) -> Result<(), String> {
    for field in ["requests", "limits"] {
        let old = &actual[field];
        let new = &desired[field];
        if !new.is_null() && !new.is_object() {
            return Err(format!(
                "{path}.resources.{field}: Invalid value: expected a resource list"
            ));
        }
        if fields(old).any(|(name, _)| new.get(name).is_none()) {
            return Err(format!(
                "{path}.resources.{field}: Forbidden: resource {field} cannot be removed"
            ));
        }
        for (name, value) in fields(new) {
            if !RESOURCES.contains(&name.as_str()) {
                if !quantities_equal(old.get(name), Some(value)) {
                    return Err(format!(
                        "{path}.resources.{field}.{name}: Forbidden: only cpu and memory resources are mutable"
                    ));
                }
                continue;
            }
            let valid = if name == "cpu" {
                // The runtime stores quota in nanocpus.
                quantity::nonnegative_milli_value(value).is_some_and(|q| q <= i64::MAX / 1_000_000)
            } else {
                quantity::positive_units(value).is_some()
                    || quantity::cmp_exact(value, &json!(0)) == Some(Ordering::Equal)
            };
            if !valid {
                return Err(format!(
                    "{path}.resources.{field}.{name}: Invalid value: expected a non-negative resource quantity"
                ));
            }
        }
    }
    if list(&actual["claims"]) != list(&desired["claims"]) {
        return Err(format!(
            "{path}.resources.claims: Forbidden: resource claims are immutable"
        ));
    }
    for name in RESOURCES {
        if let (Some(request), Some(limit)) =
            (desired["requests"].get(name), desired["limits"].get(name))
            && quantity::cmp_exact(request, limit) == Some(Ordering::Greater)
        {
            return Err(format!(
                "{path}.resources.requests.{name}: Invalid value: must be less than or equal to {name} limit"
            ));
        }
    }
    Ok(())
}

pub(super) fn apply_config(config: &Value) -> Value {
    let mut result = config.clone();
    if let Some(object) = result.as_object_mut() {
        object.retain(|field, _| matches!(field.as_str(), "apiVersion" | "kind" | "spec"));
    }
    if let Some(spec) = result.get_mut("spec").and_then(Value::as_object_mut) {
        spec.retain(|field, _| field == "resources" || CONTAINERS.iter().any(|(containers, _)| containers == field));
        for (field, _) in CONTAINERS {
            for item in spec
                .get_mut(field)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(container) = item.as_object_mut() {
                    container.retain(|field, _| {
                        matches!(field.as_str(), "name" | "resources" | "resizePolicy")
                    });
                }
            }
        }
    }
    result
}

/// Resource or policy changes that require node admission on a bound Pod.
pub(super) fn resources_changed(old: &Value, new: &Value) -> bool {
    CONTAINERS.iter().any(|(field, _)| {
        let prior = list(&old["spec"][*field]);
        let next = list(&new["spec"][*field]);
        // Membership and init ordering determine peak resource usage, even
        // when each surviving container keeps the same requirements.
        prior.len() != next.len() || prior.iter().zip(next).any(|(before, after)| {
            before["name"] != after["name"]
                || (*field == "initContainers" && before["restartPolicy"] != after["restartPolicy"])
                || !resources_equal(&requirements(before), &requirements(after))
                || list(&before["resizePolicy"]) != list(&after["resizePolicy"])
        })
    })
}

pub(crate) fn request_map(resources: &Value) -> Value {
    resources
        .get("requests")
        .cloned()
        .unwrap_or_else(|| json!({}))
}

pub(crate) fn requests_fit(resources: &Value, allocated: &Value) -> bool {
    fields(&resources["requests"]).all(|(name, requested)| {
        allocated.get(name).and_then(|granted| quantity::cmp_exact(requested, granted))
            .map_or_else(|| !quantity::is_positive_quantity(requested), |order| !order.is_gt())
    })
}

/// Kubernetes allocates minimum CPU shares when no request is specified.
pub(crate) fn cpu_request(resources: &Value) -> i64 {
    resources
        .pointer("/requests/cpu")
        .and_then(quantity::nonnegative_milli_value)
        .unwrap_or_default()
}

pub(crate) fn cpu_limit(resources: &Value) -> Option<i64> {
    resources
        .pointer("/limits/cpu")
        .and_then(quantity::nonnegative_milli_value)?
        .checked_mul(1_000_000)
}

pub(crate) fn memory_limit(resources: &Value) -> Option<i64> {
    resources
        .pointer("/limits/memory")
        .and_then(quantity::positive_units)
}

/// Return an intermediate target that releases memory without increasing either
/// the request or the cgroup limit. A missing or zero limit is unlimited.
pub(crate) fn memory_release(actual: &Value, desired: &Value) -> Option<Value> {
    let request = |resources: &Value| {
        resources.pointer("/requests/memory").and_then(quantity::milli_of).unwrap_or_default()
    };
    let requests = request(desired).cmp(&request(actual));
    let limit = |resources| memory_limit(resources).map(i128::from).unwrap_or(i128::MAX);
    let limits = limit(desired).cmp(&limit(actual));
    if !requests.is_lt() && !limits.is_lt() {
        return None;
    }
    let mut target = desired.clone();
    if requests.is_gt() {
        target["requests"]["memory"] = actual["requests"].get("memory").cloned().unwrap_or(json!(0));
    }
    if limits.is_gt() {
        target["limits"]["memory"] = actual["limits"]["memory"].clone();
    }
    Some(target)
}

pub(crate) fn revision(pod: &Value) -> String {
    let resources: Vec<_> = CONTAINERS
        .iter()
        .flat_map(|(field, _)| {
            list(&pod["spec"][*field])
                .iter()
                .map(|c| (&c["name"], &c["resources"]))
        })
        .collect();
    hex::encode(Sha256::digest(
        serde_json::to_vec(&(&pod["spec"]["resources"], resources)).expect("Pod resource list serializes"),
    ))
}

/// Keep a grant when a worker's earlier status report races with allocation.
/// Also retain the seeded baseline until the first attempt reports its settings.
pub(crate) fn preserve_allocations(pod: &Value, status: &mut Value) {
    if let Some(granted) = pod["status"].get("allocatedResources") {
        status["allocatedResources"] = granted.clone();
    }
    if status.get("resources").is_none() && let Some(prior) = pod["status"].get("resources") {
        status["resources"] = prior.clone();
    }
    for (_, field) in CONTAINERS {
        for entry in status
            .get_mut(field)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let id = util::s(entry, "/containerID");
            let pending_start = id.is_empty();
            if (pending_start || id.starts_with("crun://"))
                && let Some(old) = status_for(pod, field, &entry["name"])
            {
                if let Some(allocated) = old.get("allocatedResources") {
                    entry["allocatedResources"] = allocated.clone();
                }
                if pending_start && util::s(old, "/containerID").is_empty()
                    && entry.get("resources").is_none() && let Some(resources) = old.get("resources")
                {
                    entry["resources"] = resources.clone();
                }
            }
        }
    }
}

fn deferred(pod: &Value) -> Option<&Value> {
    let c = util::condition(pod, "PodResizePending")?;
    (c["status"] == "True" && c["reason"] == "Deferred"
        && c.get("observedGeneration").is_none_or(|g| *g == pod["metadata"]["generation"]))
        .then_some(c)
}

fn retry_order(pod: &Value) -> impl Ord + '_ {
    let priority = util::i(pod, "/spec/priority").unwrap_or_default();
    let qos = pod["status"]["qosClass"]
        .as_str()
        .or_else(|| pod["spec"].as_object().map(super::defaults::qos_class));
    let since = deferred(pod).and_then(|c| util::parse_time(util::s(c, "/lastTransitionTime")));
    (
        std::cmp::Reverse(priority),
        qos != Some("Guaranteed"),
        since.is_none(),
        since,
        util::s(pod, "/metadata/uid"),
    )
}

/// Reserve a resize for the bound Pod before the worker touches its cgroups.
/// The status write is fenced by resourceVersion and replicated with the Pod.
pub(crate) fn allocate(
    api: &ApiState,
    node: &str,
    namespace: &str,
    encoded: &str,
    fence: &CommitFence,
) -> Option<Value> {
    // A previously infeasible request may fit after a capacity change.
    // Serialize its new grant with bindings and competing worker sessions.
    let _grant = api.try_lock_pod_placement()?;
    let request: Value = serde_json::from_str(encoded).ok()?;
    let name = request.get("name")?.as_str()?;
    for _ in 0..8 {
        let pod = api.get_object("", "pods", namespace, name)?;
        if util::s(&pod, "/spec/nodeName") != node
            || pod["metadata"]["uid"] != request["uid"]
            || revision(&pod) != request["revision"].as_str()?
            || !util::is_active(&pod)
        {
            return None;
        }

        let mut status = pod["status"].clone();
        let (cpu, mem) = scheduler::pod_requests(&pod["spec"]);
        let (held_cpu, held_mem) = scheduler::allocated_pod_requests(&pod);
        let growing = cpu > held_cpu || mem > held_mem;
        let allocation = resources::allocation(&pod["spec"]);
        if !lists_equal(&allocation, &status["allocatedResources"]) {
            status["allocatedResources"] = allocation;
        }
        for (field, statuses) in CONTAINERS {
            for entry in status
                .get_mut(statuses)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(container) = list(&pod["spec"][field])
                    .iter()
                    .find(|c| c["name"] == entry["name"])
                {
                    let requests = request_map(&requirements(container));
                    if !lists_equal(&requests, &entry["allocatedResources"]) {
                        entry["allocatedResources"] = requests;
                    }
                }
            }
        }
        // Changes that release capacity or only alter limits can proceed
        // even if node capacity was reduced after the Pod was admitted.
        if growing {
            let node_obj = api.get_object("", "nodes", "", node)?;
            if let Some(reason) = scheduler::pressure(&node_obj) {
                return Some(json!({"reason": "Deferred", "message": format!("node has {reason}")}));
            }
            let alloc = &node_obj["status"]["allocatable"];
            let cpu_limit = alloc.get("cpu").and_then(quantity::milli_of);
            let mem_limit = alloc.get("memory").and_then(quantity::milli_of);
            let exceeds = |cpu: i128, mem: i128| {
                cpu > cpu_limit.unwrap_or(0) || mem.saturating_mul(1000) > mem_limit.unwrap_or(0)
            };
            if exceeds(cpu, mem) {
                return Some(
                    json!({"reason": "Infeasible", "message": "Pod resize exceeds the node's allocatable CPU or memory"}),
                );
            }
            let (pods, _) = api.store().list("", "pods", None);
            let peers = pods.iter().filter(|p| {
                p["metadata"]["uid"] != pod["metadata"]["uid"]
                    && util::s(p, "/spec/nodeName") == node
                    && !util::is_terminal(p)
            });
            let (mut used_cpu, mut used_mem) = match scheduler::allocated_host_requests(&node_obj, peers.clone()) {
                Ok(used) => used,
                Err(message) => return Some(json!({"reason": "Deferred", "message": message})),
            };
            if exceeds(cpu.saturating_add(used_cpu), mem.saturating_add(used_mem)) {
                return Some(
                    json!({"reason": "Deferred", "message": "Insufficient CPU or memory available on the node for Pod resize"}),
                );
            }
            // Workers retry independently. Leave room for earlier feasible
            // resizes, without promising capacity before a fenced grant.
            // Count only growth over held resources, since an earlier grant
            // may already be visible while its condition is still pending.
            let order = retry_order(&pod);
            let mut earlier: Vec<_> = peers
                .filter(|p| util::is_active(p) && deferred(p).is_some() && retry_order(p) < order)
                .collect();
            earlier.sort_unstable_by_key(|p| retry_order(p));
            for peer in earlier {
                let (want_cpu, want_mem) = scheduler::pod_requests(&peer["spec"]);
                let (have_cpu, have_mem) = scheduler::allocated_pod_requests(peer);
                let next_cpu = used_cpu.saturating_add((want_cpu - have_cpu).max(0));
                let next_mem = used_mem.saturating_add((want_mem - have_mem).max(0));
                if exceeds(next_cpu.saturating_add(held_cpu), next_mem.saturating_add(held_mem)) {
                    continue;
                }
                used_cpu = next_cpu;
                used_mem = next_mem;
                if exceeds(cpu.saturating_add(used_cpu), mem.saturating_add(used_mem)) {
                    return Some(json!({"reason": "Deferred", "message": "Waiting for an earlier pending Pod resize"}));
                }
            }
        }
        if status == pod["status"] {
            return Some(json!({}));
        }
        let mut updated = pod;
        updated["status"] = status;
        match api.update_status_guarded("", "pods", updated, fence.clone()) {
            Ok(_) => return Some(json!({})),
            Err(e) if e.is_conflict() => continue,
            Err(_) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::server::ApiState;

    #[test]
    fn pod_resize_budget_holds_grants_across_reversal_and_stale_reports() -> anyhow::Result<()> {
        use crate::kube::store::ObjectKey;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"allocatable":{"cpu":"1","memory":"1Gi"}}))?;
        let create = |name: &str, desired: &str, granted: &str, actual: &str| {
            api.store().create(ObjectKey::new("", "pods", "default", name), json!({
                "apiVersion":"v1","kind":"Pod",
                "metadata":{"name":name,"namespace":"default","uid":name,"generation":2},
                "spec":{"nodeName":"worker","overhead":{"cpu":"10m"},"resources":{"requests":{"cpu":desired}},
                    "containers":[{"name":"app","image":"nginx"}]},
                "status":{"phase":"Running","resources":{"requests":{"cpu":actual}},"allocatedResources":{"cpu":granted}}
            })).unwrap()
        };
        let first = create("first", "600m", "110m", "100m");
        let second = create("second", "600m", "110m", "100m");
        let grant = |pod: &Value| allocate(&api, "worker", "default", &json!({
            "name":pod["metadata"]["name"], "uid":pod["metadata"]["uid"], "revision":revision(pod)
        }).to_string(), &CommitFence::default());
        assert_eq!(scheduler::allocated_pod_requests(&first), (110, 0));
        assert_eq!(grant(&first), Some(json!({})));
        assert_eq!(grant(&second).unwrap()["reason"], "Deferred");
        let granted = api.get_object("", "pods", "default", "first").unwrap();
        let mut stale = first["status"].clone();
        preserve_allocations(&granted, &mut stale);
        assert_eq!(stale["allocatedResources"]["cpu"], "610m");
        let mut reversed = granted.clone();
        reversed["spec"]["resources"]["requests"]["cpu"] = json!("100m");
        reversed["status"]["resources"]["requests"]["cpu"] = json!("600m");
        reversed["status"]["allocatedResources"]["cpu"] = json!("110m");
        assert_ne!(revision(&granted), revision(&reversed));
        assert_eq!(scheduler::allocated_pod_requests(&reversed), (610, 0));
        let held = super::super::resources::resident(&reversed, "cpu", true);
        assert_eq!(held, 610);
        Ok(())
    }

    #[test]
    fn pod_resize_keeps_the_previous_limit_before_the_first_attempt() -> anyhow::Result<()> {
        let old = json!({
            "metadata": {"generation": 1},
            "spec": {"nodeName": "worker", "containers": [{
                "name": "app", "image": "nginx", "resources": {
                    "requests": {"memory": "8Mi"}, "limits": {"memory": "16Mi"}
                }
            }]}
        });
        let mut requested = old.clone();
        requested["spec"]["containers"][0]["resources"]["limits"]["memory"] = json!("32Mi");
        let pending = prepare(&old, &requested).map_err(|errors| anyhow::anyhow!(validation::join(&errors)))?;
        let mut stale = json!({"containerStatuses": [{"name": "app", "state": {"waiting": {}}}]});
        preserve_allocations(&pending, &mut stale);
        let baseline = &stale["containerStatuses"][0];
        assert_eq!(baseline["allocatedResources"]["memory"], "8Mi");
        assert_eq!(baseline["resources"]["limits"]["memory"], "16Mi");
        Ok(())
    }

    #[test]
    fn pod_resize_stages_mixed_memory_changes_at_the_lower_values() {
        let before = json!({"requests": {"memory": "8Mi"}, "limits": {"memory": "32Mi"}});
        let after = json!({"requests": {"memory": "16Mi"}, "limits": {"memory": "16Mi"}});
        let intermediate = json!({"requests": {"memory": "8Mi"}, "limits": {"memory": "16Mi"}});
        assert_eq!(memory_release(&before, &after), Some(intermediate.clone()));
        assert_eq!(memory_release(&after, &before), Some(intermediate));
        assert_eq!(memory_release(&before, &before), None);
    }

    #[test]
    fn pod_resize_retry_ignores_superseded_and_infeasible_conditions() {
        let mut pod = json!({
            "metadata":{"generation":3},
            "status":{"conditions":[{
                "type":"PodResizePending","status":"True","reason":"Deferred","observedGeneration":2
            }]}
        });
        assert!(deferred(&pod).is_none());
        pod["metadata"]["generation"] = json!(2);
        assert!(deferred(&pod).is_some());
        pod["status"]["conditions"][0]["reason"] = json!("Infeasible");
        assert!(deferred(&pod).is_none());
    }

    #[test]
    fn pod_resize_retry_respects_priority_qos_and_deferred_age() -> anyhow::Result<()> {
        use crate::kube::store::ObjectKey;

        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"allocatable":{"cpu":"1","memory":"1Gi"}}))?;
        let key = |name: &str| ObjectKey::new("", "pods", "default", name);
        let pending = |name: &str, priority: i32, qos: &str, time: &str, cpu: &str| {
            let p = api.store().create(key(name), json!({
                "apiVersion":"v1","kind":"Pod",
                "metadata":{"name":name,"namespace":"default","uid":name,"generation":2},
                "spec":{"nodeName":"worker","priority":priority,"containers":[{
                    "name":"app","image":"busybox","resources":{"requests":{"cpu":cpu}}
                }]},
                "status":{"phase":"Running","qosClass":qos,"conditions":[{
                    "type":"PodResizePending","status":"True","reason":"Deferred",
                    "observedGeneration":2,"lastTransitionTime":time
                }],"containerStatuses":[{
                    "name":"app","containerID":"crun://app","allocatedResources":{"cpu":"62m"},
                    "resources":{"requests":{"cpu":"62m"}},"state":{"running":{}}
                }]}
            })).unwrap();
            json!({"name":name,"uid":name,"revision":revision(&p)}).to_string()
        };
        let early = "2026-01-01T00:00:01Z";
        let late = "2026-01-01T00:00:03Z";
        let fourth = pending("four", 0, "Burstable", early, "666m");
        let third = pending("three", 0, "Guaranteed", early, "666m");
        let second = pending("two", 1000, "Burstable", late, "666m");
        let fifth = pending("five", 0, "Burstable", late, "666m");
        let grant = |request: &str| allocate(&api, "worker", "default", request, &CommitFence::default()).unwrap();
        for (winner, request, loser) in [
            ("two", &second, &fourth), ("three", &third, &fourth), ("four", &fourth, &fifth),
        ] {
            assert_eq!(grant(loser)["reason"], "Deferred", "{winner} should be next");
            assert_eq!(grant(request), json!({}));
            assert_eq!(grant(loser)["reason"], "Deferred");
            api.store().delete(&key(winner), None).unwrap();
        }
        // A higher priority request cannot fit with the current reservations.
        // It must not prevent a smaller request from using spare capacity.
        let large = pending("large", 2000, "Burstable", early, "950m");
        assert_eq!(grant(&large)["reason"], "Deferred");
        assert_eq!(grant(&fifth), json!({}));
        Ok(())
    }

    #[test]
    fn pod_resize_grants_distinguish_allocated_and_actuated_resources() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}}))?;
        util::write_status(
            &api,
            "",
            "nodes",
            &node,
            json!({"allocatable": {"cpu": "1", "memory": "1Gi"}}),
        )?;
        let pod = |name, requested, allocated, actual| -> anyhow::Result<Value> {
            let pod = api.create_object("", "pods", Some("default"), json!({
                "metadata":{"name":name},
                "spec":{"nodeName":"worker","containers":[{"name":"app","image":"nginx","resources":{"requests":{"cpu":requested}}}]}
            }))?;
            util::write_status(
                &api,
                "",
                "pods",
                &pod,
                json!({"phase":"Running","containerStatuses":[{
                    "name":"app", "image":"nginx", "containerID":"crun://app",
                    "allocatedResources":{"cpu":allocated}, "resources":{"requests":{"cpu":actual}},
                    "state":{"running":{}}
                }]}),
            )?;
            Ok(api.get_object("", "pods", "default", name).unwrap())
        };
        let resizing = pod("resizing", "800m", "100m", "100m")?;
        let releasing = pod("releasing", "100m", "100m", "400m")?;
        let request = |pod: &Value| {
            json!({
            "name":pod["metadata"]["name"], "uid":pod["metadata"]["uid"], "revision":revision(pod),
        }).to_string()
        };
        assert_eq!(scheduler::allocated_pod_requests(&releasing), (400, 0));
        let quota = json!({"metadata":{"namespace":"default"},"spec":{"hard":{"requests.cpu":"2"}}});
        let used = || crate::kube::quota::used(api.store(), &quota)["requests.cpu"].clone();
        assert_eq!(used(), "1200m");
        let key = request(&resizing);
        let fence = CommitFence::default();
        assert!(allocate(&api, "other-node", "default", &key, &fence).is_none());
        assert_eq!(
            allocate(&api, "worker", "default", &key, &fence).unwrap()["reason"],
            "Deferred"
        );

        let mut status = releasing["status"].clone();
        status["containerStatuses"][0]["resources"]["requests"]["cpu"] = json!("100m");
        util::write_status(&api, "", "pods", &releasing, status)?;
        assert_eq!(used(), "900m");
        assert_eq!(allocate(&api, "worker", "default", &key, &fence), Some(json!({})));
        let granted = api.get_object("", "pods", "default", "resizing").unwrap();
        let entry = &granted["status"]["containerStatuses"][0];
        assert_eq!(entry["allocatedResources"]["cpu"], "800m");
        assert_eq!(entry["resources"]["requests"]["cpu"], "100m");
        let mut stale_worker_status = resizing["status"].clone();
        preserve_allocations(&granted, &mut stale_worker_status);
        assert_eq!(stale_worker_status["containerStatuses"][0], *entry);

        // Admit at the last free 100m, then request a resize that cannot
        // fit even on an empty node. A 2-core direct binding is forbidden.
        let small = pod("oversized", "100m", "100m", "100m")?;
        let mut desired = small.clone();
        desired["spec"]["containers"][0]["resources"]["requests"]["cpu"] = json!("2");
        let resized = prepare(&small, &desired).map_err(|errors| anyhow::anyhow!(validation::join(&errors)))?;
        let oversized = api.store().update(
            crate::kube::store::ObjectKey::new("", "pods", "default", "oversized"),
            resized,
            crate::kube::store::resource_version(&small),
        ).unwrap();
        assert_eq!(
            allocate(&api, "worker", "default", &request(&oversized), &fence).unwrap()["reason"],
            "Infeasible"
        );
        Ok(())
    }
}
