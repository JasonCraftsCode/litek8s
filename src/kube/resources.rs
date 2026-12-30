//! Effective Pod resource quantities. Keep nano-units through overlap and
//! overhead accounting, rounding at the scheduling or eviction boundary.

use serde_json::{Map, Value};

use super::{quantity, resize};

const NANOS_PER_UNIT: i128 = 1_000_000_000;
pub(super) const NANOS_PER_MILLI: i128 = 1_000_000;

/// ResourceList quantities are bounded to i64 base units. Handle older
/// stored objects that bypassed validation without overflowing during sums.
pub(super) fn nanos_of(value: &Value) -> Option<i128> {
    quantity::nonnegative_nano_value(value).map(|nanos| nanos.min(i128::from(i64::MAX) * NANOS_PER_UNIT))
}

pub(super) fn milli_units(nanos: i128) -> i128 {
    nanos / NANOS_PER_MILLI + i128::from(nanos % NANOS_PER_MILLI != 0)
}

pub(super) fn units(nanos: i128) -> i128 {
    nanos / NANOS_PER_UNIT + i128::from(nanos % NANOS_PER_UNIT != 0)
}

/// Peak resource use while init containers start and while the app runs.
/// Restartable init containers remain active for every subsequent phase.
fn container_peak(spec: &Map<String, Value>, amount: impl Fn(&str, &Value) -> Option<i128>) -> Option<i128> {
    let mut sidecars = 0i128;
    let mut init_peak = None;
    for container in spec.get("initContainers").and_then(Value::as_array).into_iter().flatten() {
        let Some(requested) = amount("initContainerStatuses", container) else { continue };
        init_peak = init_peak.max(Some(sidecars.saturating_add(requested)));
        if container["restartPolicy"] == "Always" {
            sidecars = sidecars.saturating_add(requested);
        }
    }
    let apps = spec.get("containers").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|container| amount("containerStatuses", container))
        .reduce(i128::saturating_add);
    init_peak.max(apps.map(|apps| apps.saturating_add(sidecars)))
}

/// Honor the limits-to-requests default for older stored Pods too.
fn container_request(container: &Value, resource: &str) -> Option<i128> {
    let resources = &container["resources"];
    resources["requests"].get(resource).or_else(|| resources["limits"].get(resource))
        .and_then(nanos_of)
}

pub(super) fn container_request_peak(spec: &Map<String, Value>, resource: &str) -> Option<i128> {
    container_peak(spec, |_, container| container_request(container, resource))
}

/// Complete an opted-in Pod budget after container defaults and admission.
/// Like Kubernetes' registry strategy, exclude overhead and ephemeral containers.
pub(super) fn default_pod_level_resources(pod: &mut Value) {
    let Some(spec) = pod["spec"].as_object() else { return };
    let Some(budget) = spec.get("resources").filter(|v| v.is_object()) else { return };
    let fields = ["requests", "limits"];
    if fields.iter().any(|field| !budget[*field].is_null() && !budget[*field].is_object())
        || !fields.iter().any(|field| budget[*field].as_object().is_some_and(|list| !list.is_empty()))
    {
        return;
    }

    let containers = || ["containers", "initContainers"].into_iter()
        .flat_map(|key| spec.get(key).and_then(Value::as_array).into_iter().flatten());
    let mut names = std::collections::BTreeSet::from(["cpu", "memory"]);
    for resources in std::iter::once(budget).chain(containers().map(|c| &c["resources"])) {
        for field in fields {
            if let Some(list) = resources[field].as_object() {
                names.extend(list.keys().map(String::as_str).filter(|key| key.starts_with("hugepages-")));
            }
        }
    }

    let mut completed = budget.clone();
    for name in names {
        let huge = name.starts_with("hugepages-");
        let limit = |c: &Value| c["resources"]["limits"].get(name).and_then(nanos_of);
        let peak = || container_peak(spec, |_, c| limit(c));
        let quantity = |amount| Value::String(super::quota::format_nanos(name, amount));
        // Huge pages cannot be overcommitted. Infer their limit first, even
        // if only some containers use this page size.
        if completed["requests"].get(name).is_none() {
            if huge && completed["limits"].get(name).is_none() && let Some(amount) = peak() {
                completed["limits"][name] = quantity(amount);
            }
            if !huge && let Some(amount) = container_request_peak(spec, name) {
                completed["requests"][name] = quantity(amount);
            } else if let Some(value) = completed["limits"].get(name) {
                completed["requests"][name] = value.clone();
            }
        }
        if completed["limits"].get(name).is_none()
            && let Some(request) = completed["requests"].get(name).and_then(nanos_of)
            && containers().all(|c| limit(c).is_some())
            && let Some(amount) = peak()
        {
            completed["limits"][name] = quantity(request.max(amount));
        }
    }
    pod["spec"]["resources"] = completed;
}

fn overhead(spec: &Value, resource: &str) -> i128 {
    spec["overhead"].get(resource).and_then(nanos_of).unwrap_or(0)
}

fn pod_level(spec: &Value, kind: &str, resource: &str) -> Option<i128> {
    if matches!(resource, "cpu" | "memory") || resource.starts_with("hugepages-") {
        spec["resources"][kind].get(resource).and_then(nanos_of)
    } else {
        None
    }
}

fn budget_request(spec: &Value, resource: &str) -> i128 {
    let Some(fields) = spec.as_object() else { return 0 };
    pod_level(spec, "requests", resource).or_else(|| {
        let limit = pod_level(spec, "limits", resource)?;
        if resource.starts_with("hugepages-") {
            return Some(limit);
        }
        // A limit-only Pod defaults its requests from the desired containers
        // when they supply this resource, otherwise from the Pod limit.
        Some(container_request_peak(fields, resource).unwrap_or(limit))
    }).unwrap_or(0)
}

pub(super) fn request_nanos(spec: &Value, resource: &str) -> i128 {
    let containers = spec.as_object().and_then(|s| container_request_peak(s, resource)).unwrap_or(0);
    budget_request(spec, resource).max(containers).saturating_add(overhead(spec, resource))
}

/// PodStatus.AllocatedResources includes the overhead exactly once. Preserve
/// the container peak for resources outside the scope of the Pod budget.
pub(crate) fn allocation(spec: &Value) -> Value {
    let mut names = std::collections::BTreeSet::new();
    for list in [&spec["overhead"], &spec["resources"]["requests"], &spec["resources"]["limits"]] {
        names.extend(list.as_object().into_iter().flat_map(|map| map.keys()));
    }
    for (field, _) in resize::CONTAINERS {
        for c in spec[field].as_array().into_iter().flatten() {
            for key in ["requests", "limits"] {
                names.extend(c["resources"][key].as_object().into_iter().flat_map(|map| map.keys()));
            }
        }
    }
    Value::Object(names.into_iter().map(|name| {
        let amount = request_nanos(spec, name);
        (name.clone(), Value::String(super::quota::format_nanos(name, amount)))
    }).collect())
}

/// LimitRanger checks the spec before adding RuntimeClass overhead.
pub(super) fn budget_limits(spec: &Value, resource: &str) -> Option<i128> {
    pod_level(spec, "limits", resource).or_else(|| {
        container_peak(spec.as_object()?, |_, container| {
            container["resources"]["limits"].get(resource).and_then(nanos_of)
        })
    })
}

pub(super) fn limit_nanos(spec: &Value, resource: &str) -> i128 {
    let limit = budget_limits(spec, resource).unwrap_or(0);
    if limit == 0 { 0 } else { limit.saturating_add(overhead(spec, resource)) }
}

/// Keep desired, granted and running requests reserved during resize. A
/// resize grant compares with held resources only, so two pending increases
/// do not block each other.
pub(super) fn resident_nanos(pod: &Value, resource: &str, include_desired: bool) -> i128 {
    let spec = &pod["spec"];
    if !matches!(resource, "cpu" | "memory") {
        return request_nanos(spec, resource);
    }
    let Some(fields) = spec.as_object() else { return 0 };
    let containers = container_peak(fields, |statuses, container| {
        let desired = container_request(container, resource);
        let Some(status) = resize::status_for(pod, statuses, &container["name"]) else {
            return desired;
        };
        let granted = status.get("allocatedResources").map_or(desired, |requests| {
            requests.get(resource).and_then(nanos_of)
        });
        let running = if status.pointer("/state/running").is_some() {
            status["resources"]["requests"].get(resource).and_then(nanos_of)
        } else {
            None
        };
        let held = granted.max(running);
        if include_desired { held.max(desired) } else { held }
    }).unwrap_or(0);
    // During first admission there may be no grant yet. Once seeded, an
    // empty map is a real zero allocation, even for a newly added budget.
    let granted = pod["status"].get("allocatedResources").filter(|v| v.is_object());
    let desired = if include_desired || granted.is_none() {
        budget_request(spec, resource)
    } else { 0 };
    let running = pod["status"]["resources"]["requests"].get(resource).and_then(nanos_of).unwrap_or(0);
    let allocated = granted.and_then(|r| r.get(resource)).and_then(nanos_of).unwrap_or(0);
    desired.max(running).max(containers).saturating_add(overhead(spec, resource)).max(allocated)
}

pub(super) fn resident(pod: &Value, resource: &str, include_desired: bool) -> i128 {
    milli_units(resident_nanos(pod, resource, include_desired))
}

pub(super) fn memory_request_bytes(resources: &Value) -> i128 {
    units(resources["requests"].get("memory").and_then(nanos_of).unwrap_or(0))
}

/// Kubernetes assigns OOM priority at process start. Use the admitted
/// request and node capacity, before subtracting kube/system reservations.
pub(super) fn oom_score_adj(
    spec: &Value, granted: &Value, sidecar_floor: Option<i128>, capacity: Option<u64>,
) -> Option<i32> {
    let fields = spec.as_object()?;
    let critical = spec["priorityClassName"] == "system-node-critical"
        && spec["priority"].as_i64().is_some_and(|n| n >= 2_000_000_000);
    match super::defaults::qos_class(fields) {
        _ if critical => return Some(-997),
        "Guaranteed" => return Some(-997),
        "BestEffort" => return Some(1000),
        _ => {}
    }
    let capacity = i128::from(capacity.filter(|n| *n > 0)?);
    let mut request = memory_request_bytes(granted).max(sidecar_floor.unwrap_or(0));
    // Split the unused Pod request across all app and init containers.
    // A limit-only Pod defaults to the aggregate request, or to the limit
    // if no container requested memory. RuntimeClass overhead is separate.
    let aggregate = || container_request_peak(fields, "memory");
    let budget = pod_level(spec, "requests", "memory").or_else(|| {
        let limit = pod_level(spec, "limits", "memory")?;
        aggregate().or(Some(limit))
    });
    if let Some(budget) = budget {
        let count: usize = ["containers", "initContainers"].iter()
            .filter_map(|key| spec[*key].as_array()).map(Vec::len).sum();
        let unused = units(budget) - units(aggregate().unwrap_or_default());
        request += unused.max(0) / count.max(1) as i128;
    }
    Some((1000 - 1000 * request / capacity).clamp(3, 999) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pod_level_defaults_require_opt_in_and_complete_limits() {
        let mut pod = json!({"spec": {
            "overhead": {"cpu": "1", "memory": "100Mi"},
            "containers": [
                {"resources": {"limits": {"cpu": "150u", "hugepages-2Mi": "4Mi", "ephemeral-storage": "1Gi"}}},
                {"resources": {"requests": {"cpu": "250u"}}}
            ]
        }});
        default_pod_level_resources(&mut pod);
        assert!(pod["spec"].get("resources").is_none());
        pod["spec"]["resources"] = json!({});
        default_pod_level_resources(&mut pod);
        assert_eq!(pod["spec"]["resources"], json!({}));
        pod["spec"]["resources"] = json!({"limits": {"memory": "1Gi"}});
        default_pod_level_resources(&mut pod);
        assert_eq!(pod["spec"]["resources"], json!({
            "requests": {"cpu": "400u", "memory": "1Gi", "hugepages-2Mi": "4Mi"},
            "limits": {"memory": "1Gi", "hugepages-2Mi": "4Mi"}
        }));
    }

    #[test]
    fn oom_score_respects_qos_capacity_and_the_granted_request() {
        let mut spec = json!({"containers":[{"resources":{"requests":{"ephemeral-storage":"1Mi"}}}]});
        assert_eq!(oom_score_adj(&spec, &Value::Null, None, None), Some(1000));
        spec["containers"][0]["resources"] = json!({"limits":{"memory":"2Gi","cpu":"1"}});
        assert_eq!(oom_score_adj(&spec, &Value::Null, None, None), Some(-997));
        spec["containers"][0]["resources"]["requests"] = json!({"memory":"256Mi"});
        let granted = json!({"requests":{"memory":"64Mi"}});
        let score = |capacity| oom_score_adj(&spec, &granted, None, capacity);
        assert_eq!(score(None), None);
        assert_eq!(score(Some(0)), None);
        assert_eq!(score(Some(512 << 20)), Some(875));
        assert_eq!(score(Some(64 << 20)), Some(3));
        assert_eq!(oom_score_adj(&spec, &Value::Null, None, Some(1024)), Some(999));
        spec["priorityClassName"] = json!("system-node-critical");
        spec["priority"] = json!(2_000_001_000);
        assert_eq!(oom_score_adj(&spec, &granted, None, None), Some(-997));
    }

    #[test]
    fn oom_score_shares_unused_pod_memory_and_protects_sidecars() {
        let spec = json!({
            "containers":[{"resources":{"requests":{"memory":"128Mi"}}}],
            "initContainers":[{"restartPolicy":"Always","resources":{"requests":{"memory":"32Mi"}}}],
            "overhead":{"memory":"16Mi"}, "resources":{"requests":{"memory":"224Mi"}}
        });
        let sidecar = &spec["initContainers"][0]["resources"];
        let capacity = Some(512 << 20);
        assert_eq!(oom_score_adj(&spec, sidecar, None, capacity), Some(875));
        assert_eq!(oom_score_adj(&spec, sidecar, Some(128 << 20), capacity), Some(688));
    }
}
