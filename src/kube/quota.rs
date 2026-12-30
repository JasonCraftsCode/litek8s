//! ResourceQuota: what objects in a namespace use against a quota's `hard`
//! limits. The controller writes it to `status.used`; admission rejects
//! creates and supported resource increases that would exceed it.

use serde_json::{Map, Value, json};

use super::{controllers::dra, quantity, resources};
use super::store::Store;

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

/// The (group, plural) a quota resource name counts, for object counts.
fn counted(resource: &str) -> Option<(String, String)> {
    let plain = |p: &str| Some((String::new(), p.to_string()));
    match resource {
        "pods" | "count/pods" => plain("pods"),
        "services" | "count/services" => plain("services"),
        "configmaps" | "count/configmaps" => plain("configmaps"),
        "secrets" | "count/secrets" => plain("secrets"),
        "replicationcontrollers" | "count/replicationcontrollers" => plain("replicationcontrollers"),
        "resourcequotas" | "count/resourcequotas" => plain("resourcequotas"),
        "persistentvolumeclaims" | "count/persistentvolumeclaims" => plain("persistentvolumeclaims"),
        other => {
            let rest = other.strip_prefix("count/")?;
            match rest.split_once('.') {
                Some((plural, group)) => Some((group.to_string(), plural.to_string())),
                None => plain(rest),
            }
        }
    }
}

/// Whether a pod still uses quota: not finished.
fn pod_counts(pod: &Value) -> bool {
    !matches!(s(pod, "/status/phase"), "Succeeded" | "Failed")
}

fn best_effort(pod: &Value) -> bool {
    let spec = &pod["spec"];
    let has_compute_budget = |resources: &Value| {
        ["requests", "limits"].into_iter().any(|kind| {
            ["cpu", "memory"].into_iter().any(|resource| {
                resources[kind].get(resource).is_some_and(quantity::is_positive_quantity)
            })
        })
    };
    !has_compute_budget(&spec["resources"]) && ["containers", "initContainers"].into_iter()
        .flat_map(|field| spec[field].as_array().into_iter().flatten())
        .all(|c| !has_compute_budget(&c["resources"]))
}

fn uses_cross_namespace_pod_affinity(pod: &Value) -> bool {
    // An empty selector matches every namespace. An empty namespace list alone is local.
    let cross_namespace = |term: &Value| {
        term["namespaces"].as_array().is_some_and(|names| !names.is_empty())
            || term["namespaceSelector"].is_object()
    };
    ["podAffinity", "podAntiAffinity"].into_iter().any(|kind| {
        let affinity = &pod["spec"]["affinity"][kind];
        let required = affinity["requiredDuringSchedulingIgnoredDuringExecution"].as_array();
        let preferred = affinity["preferredDuringSchedulingIgnoredDuringExecution"].as_array();
        required.into_iter().flatten().any(cross_namespace)
            || preferred.into_iter().flatten().any(|weighted| cross_namespace(&weighted["podAffinityTerm"]))
    })
}

/// Whether `pod` falls in the quota's scopes (`spec.scopes`, `scopeSelector`).
fn pod_in_scope(quota: &Value, pod: &Value) -> bool {
    let terminating = pod.pointer("/spec/activeDeadlineSeconds").and_then(Value::as_i64).is_some_and(|d| d >= 0);
    matches_scopes(quota, |scope, op, values| {
        match scope {
            "Terminating" => terminating,
            "NotTerminating" => !terminating,
            "BestEffort" => best_effort(pod),
            "NotBestEffort" => !best_effort(pod),
            "CrossNamespacePodAffinity" => uses_cross_namespace_pod_affinity(pod),
            "VolumeAttributesClass" => false,
            "PriorityClass" => {
                let class = s(pod, "/spec/priorityClassName");
                match op {
                    "In" => values.contains(&class),
                    "NotIn" => !values.contains(&class),
                    "Exists" => !class.is_empty(),
                    "DoesNotExist" => class.is_empty(),
                    _ => false,
                }
            }
            _ => true,
        }
    })
}

fn claim_in_scope(quota: &Value, claim: &Value) -> bool {
    let names = [
        s(claim, "/spec/volumeAttributesClassName"),
        s(claim, "/status/currentVolumeAttributesClassName"),
        s(claim, "/status/modifyVolumeStatus/targetVolumeAttributesClassName"),
    ];
    let classes = names.iter().filter(|name| !name.is_empty());
    let has_class = classes.clone().next().is_some();
    matches_scopes(quota, |scope, op, values| {
        if scope != "VolumeAttributesClass" {
            return false;
        }
        // Kubernetes tests each referenced class separately, including for NotIn.
        // A claim without any references is evaluated as an empty label set.
        match op {
            "Exists" => has_class,
            "DoesNotExist" => !has_class,
            "In" => classes.clone().any(|name| values.contains(name)),
            "NotIn" => !has_class || classes.clone().any(|name| !values.contains(name)),
            _ => false,
        }
    })
}

fn matches_scopes(quota: &Value, scope_ok: impl Fn(&str, &str, &[&str]) -> bool) -> bool {
    for scope in quota.pointer("/spec/scopes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if !scope_ok(scope, "Exists", &[]) {
            return false;
        }
    }
    for expr in quota.pointer("/spec/scopeSelector/matchExpressions").and_then(Value::as_array).into_iter().flatten() {
        let values: Vec<&str> = expr.get("values").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        if !scope_ok(s(expr, "/scopeName"), s(expr, "/operator"), &values) {
            return false;
        }
    }
    true
}

fn scoped(quota: &Value) -> bool {
    quota.pointer("/spec/scopes").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
        || quota.pointer("/spec/scopeSelector/matchExpressions").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

/// A Pod's peak requests or limits, with RuntimeClass overhead, in nano-units.
fn pod_resource_nanos(pod: &Value, kind: &str, res: &str) -> i128 {
    if kind == "requests" {
        resources::resident_nanos(pod, res, true)
    } else {
        resources::limit_nanos(&pod["spec"], res)
    }
}

const DEVICE_CLASS_SUFFIX: &str = ".deviceclass.resource.k8s.io/devices";

fn pod_resource_key(resource: &str) -> Option<(&'static str, &str)> {
    match resource {
        "cpu" | "memory" | "ephemeral-storage" => Some(("requests", resource)),
        "requests.storage" => None,
        name if name.contains(".storageclass.storage.k8s.io/") || name.ends_with(DEVICE_CLASS_SUFFIX) => None,
        name => name.strip_prefix("requests.").map(|name| ("requests", name))
            .or_else(|| name.strip_prefix("limits.").map(|name| ("limits", name))),
    }
}

/// Charge the requested devices even before allocation. For alternatives,
/// each class reserves the largest amount that any one choice could use.
fn claim_devices(claim: &Value, class: &str) -> i128 {
    let count = |choice: &Value| {
        if choice["deviceClassName"] != class {
            return 0;
        }
        match s(choice, "/allocationMode") {
            "All" => dra::MAX_CLAIM_RESULTS as i128,
            "" | "ExactCount" => i128::from(choice["count"].as_i64().unwrap_or(1).max(1)),
            _ => 0,
        }
    };
    claim.pointer("/spec/devices/requests").and_then(Value::as_array).into_iter().flatten().map(|request| {
        // v1 has an exactly wrapper. Beta admission and older WAL entries
        // have the same fields directly on the request.
        request["firstAvailable"].as_array().and_then(|choices| choices.iter().map(count).max())
            .unwrap_or_else(|| count(request.get("exactly").unwrap_or(request)))
    }).sum()
}

/// Use nano-units for Pod resources and milli-units for counts and PVC storage.
fn usage_amount(quota: &Value, group: &str, plural: &str, obj: &Value, resource: &str) -> i128 {
    let is_pod = group.is_empty() && plural == "pods";
    // Terminal Pods release compute quota, but are still stored objects.
    if is_pod && ((!pod_counts(obj) && resource != "count/pods") || !pod_in_scope(quota, obj)) {
        return 0;
    }
    if !is_pod && scoped(quota)
        && !(group.is_empty() && plural == "persistentvolumeclaims" && claim_in_scope(quota, obj))
    {
        return 0;
    }
    if let Some((g, p)) = counted(resource) {
        return if g == group && p == plural { 1000 } else { 0 };
    }
    if is_pod && let Some((kind, name)) = pod_resource_key(resource) {
        return pod_resource_nanos(obj, kind, name);
    }
    match (group, plural, resource) {
        (dra::GROUP, dra::CLAIMS, key) => key.strip_suffix(DEVICE_CLASS_SUFFIX).map_or(0, |class| claim_devices(obj, class) * 1000),
        ("", "services", "services.nodeports") => {
            let ports = obj.pointer("/spec/ports").and_then(Value::as_array).map_or(0, Vec::len);
            let count = match s(obj, "/spec/type") {
                "LoadBalancer" if obj.pointer("/spec/allocateLoadBalancerNodePorts").and_then(Value::as_bool) == Some(false) => {
                    super::service::allocated_ports(obj).filter(|(_, index)| index.is_some()).count()
                }
                "NodePort" | "LoadBalancer" => ports,
                _ => 0,
            };
            count as i128 * 1000
        }
        ("", "services", "services.loadbalancers") => {
            if s(obj, "/spec/type") == "LoadBalancer" { 1000 } else { 0 }
        }
        ("", "persistentvolumeclaims", r) => {
            let class = s(obj, "/spec/storageClassName");
            if r == "requests.storage" || r == format!("{class}.storageclass.storage.k8s.io/requests.storage") {
                // A smaller recovery request cannot release the driver's
                // outstanding reservation until allocatedResources changes.
                let Some(request) = obj.pointer("/spec/resources/requests/storage").and_then(resources::nanos_of) else {
                    return 0;
                };
                let allocated = obj.pointer("/status/allocatedResources/storage").and_then(resources::nanos_of);
                // Charge whole bytes per claim before summing across a namespace.
                resources::units(request.max(allocated.unwrap_or(0))) * 1000
            } else if r == format!("{class}.storageclass.storage.k8s.io/persistentvolumeclaims") {
                1000
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// The (group, plural) pairs a resource name can draw from.
fn sources(resource: &str) -> Vec<(String, String)> {
    if let Some(c) = counted(resource) {
        return vec![c];
    }
    let plain = |p: &str| vec![(String::new(), p.to_string())];
    if resource.ends_with(DEVICE_CLASS_SUFFIX) {
        vec![(dra::GROUP.into(), dra::CLAIMS.into())]
    } else if resource.starts_with("services.") {
        plain("services")
    } else if resource.contains(".storageclass.storage.k8s.io/") || resource == "requests.storage" {
        plain("persistentvolumeclaims")
    } else {
        plain("pods")
    }
}

/// Format milli-units like the API server would for this resource.
pub fn format(resource: &str, milli: i128) -> String {
    if milli % 1000 != 0 {
        return format!("{milli}m");
    }
    let cpu = resource == "cpu" || resource.ends_with(".cpu");
    if cpu {
        (milli / 1000).to_string()
    } else {
        let units = milli / 1000;
        if units != 0 && units % (1024 * 1024 * 1024) == 0 {
            format!("{}Gi", units / (1024 * 1024 * 1024))
        } else if units != 0 && units % (1024 * 1024) == 0 {
            format!("{}Mi", units / (1024 * 1024))
        } else if units != 0 && units % 1024 == 0 {
            format!("{}Ki", units / 1024)
        } else {
            units.to_string()
        }
    }
}

fn format_usage(resource: &str, amount: i128) -> String {
    if pod_resource_key(resource).is_none() {
        return format(resource, amount);
    }
    format_nanos(resource, amount)
}

pub(super) fn format_nanos(resource: &str, amount: i128) -> String {
    if amount % resources::NANOS_PER_MILLI == 0 {
        format(resource, amount / resources::NANOS_PER_MILLI)
    } else if amount % 1000 == 0 {
        format!("{}u", amount / 1000)
    } else {
        format!("{amount}n")
    }
}

/// `status.used` for a quota: the namespace's current usage of every
/// resource in `spec.hard`.
pub fn used(store: &Store, quota: &Value) -> Map<String, Value> {
    let ns = s(quota, "/metadata/namespace");
    let mut out = Map::new();
    for resource in quota.pointer("/spec/hard").and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k) {
        out.insert(resource.clone(), json!(format_usage(resource, namespace_usage(store, quota, ns, resource))));
    }
    out
}

fn namespace_usage(store: &Store, quota: &Value, ns: &str, resource: &str) -> i128 {
    let mut total = 0i128;
    for (group, plural) in sources(resource) {
        let (items, _) = store.list(&group, &plural, Some(ns));
        for item in &items {
            total = total.saturating_add(usage_amount(quota, &group, &plural, item, resource));
        }
    }
    total
}

/// Admission: the message when creating `obj` would exceed a quota.
pub fn exceeded(store: &Store, group: &str, plural: &str, ns: &str, obj: &Value) -> Option<String> {
    exceeded_by(store, group, plural, ns, obj, None)
}

pub(super) fn resize_exceeded(store: &Store, ns: &str, old: &Value, obj: &Value) -> Option<String> {
    exceeded_by(store, "", "pods", ns, obj, Some(old))
}

pub(super) fn pvc_update_exceeded(store: &Store, old: &Value, obj: &Value) -> Option<String> {
    // Binding, finalizer changes and resize progress usually change no
    // quota inputs. Avoid listing all namespace quotas on those writes.
    if [
        "/spec/resources/requests/storage",
        "/spec/storageClassName",
        "/spec/volumeAttributesClassName",
        "/status/allocatedResources/storage",
        "/status/currentVolumeAttributesClassName",
        "/status/modifyVolumeStatus/targetVolumeAttributesClassName",
    ].iter().all(|path| old.pointer(path) == obj.pointer(path)) {
        return None;
    }
    exceeded_by(store, "", "persistentvolumeclaims", s(old, "/metadata/namespace"), obj, Some(old))
}

fn exceeded_by(store: &Store, group: &str, plural: &str, ns: &str, obj: &Value, old: Option<&Value>) -> Option<String> {
    let (quotas, _) = store.list("", "resourcequotas", Some(ns));
    for quota in &quotas {
        let mut requested = Vec::new();
        let mut used_list = Vec::new();
        let mut limited = Vec::new();
        for (resource, hard) in quota.pointer("/spec/hard").and_then(Value::as_object).into_iter().flatten() {
            let previous = old.map_or(0, |old| usage_amount(quota, group, plural, old, resource));
            let delta = usage_amount(quota, group, plural, obj, resource).saturating_sub(previous);
            if delta <= 0 {
                continue;
            }
            let cur = namespace_usage(store, quota, ns, resource);
            let max = if pod_resource_key(resource).is_some() {
                resources::nanos_of(hard)
            } else if resource == "requests.storage" || resource.ends_with(".storageclass.storage.k8s.io/requests.storage") {
                // Do not round a fractional quota limit up to the next byte.
                resources::nanos_of(hard).map(|n| n / resources::NANOS_PER_MILLI)
            } else {
                quantity::milli_of(hard)
            }.unwrap_or(0);
            if cur.saturating_add(delta) > max {
                requested.push(format!("{resource}={}", format_usage(resource, delta)));
                used_list.push(format!("{resource}={}", format_usage(resource, cur)));
                limited.push(format!("{resource}={}", hard.as_str().map(str::to_string).unwrap_or_else(|| hard.to_string())));
            }
        }
        if !requested.is_empty() {
            return Some(format!(
                "exceeded quota: {}, requested: {}, used: {}, limited: {}",
                s(quota, "/metadata/name"),
                requested.join(","),
                used_list.join(","),
                limited.join(",")
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::controllers::dra::{CLAIMS, GROUP};
    use crate::kube::resources::NANOS_PER_MILLI;
    use crate::kube::server::ApiState;
    use crate::kube::store::ObjectKey;

    #[test]
    fn resource_claim_quota_tracks_devices_before_allocation_and_releases_on_delete() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.enable_dra_for_test();
        let quota = api.create_object("", "resourcequotas", Some("default"), json!({
            "metadata": {"name": "devices"},
            "spec": {"hard": {"count/resourceclaims.resource.k8s.io": "2", "gold.deviceclass.resource.k8s.io/devices": "1"}}
        }))?;
        let usage = || json!(used(api.store(), &quota));
        let empty = json!({"count/resourceclaims.resource.k8s.io": "0", "gold.deviceclass.resource.k8s.io/devices": "0"});
        assert_eq!(usage(), empty);
        // The internal API accepts beta requests and stores them as v1.
        let create = |name| api.create_object(GROUP, CLAIMS, Some("default"), json!({
            "metadata": {"name": name},
            "spec": {"devices": {"requests": [{"name": "gpu", "deviceClassName": "gold"}]}}
        }));
        create("first")?;
        assert_eq!(usage(), json!({"count/resourceclaims.resource.k8s.io": "1", "gold.deviceclass.resource.k8s.io/devices": "1"}));
        let err = create("second").expect_err("the device limit is tighter than the claim count");
        assert!(err.is_forbidden() && err.message.contains("gold.deviceclass.resource.k8s.io/devices=1"), "{err}");
        api.delete_named(GROUP, CLAIMS, "default", "first")?;
        assert_eq!(usage(), empty);
        create("second")?;
        Ok(())
    }

    #[test]
    fn resource_claim_quota_charges_worst_case_per_class_and_request() {
        let claim = json!({"spec": {"devices": {"requests": [
            {"name": "main", "exactly": {"deviceClassName": "gold", "count": 2}},
            {"name": "backup", "firstAvailable": [
                {"name": "a", "deviceClassName": "gold", "count": 3},
                {"name": "b", "deviceClassName": "gold", "count": 1},
                {"name": "c", "deviceClassName": "requests.gpu", "allocationMode": "All"}
            ]}
        ]}}});
        let devices = |resource| usage_amount(&Value::Null, GROUP, CLAIMS, &claim, resource);
        assert_eq!(devices("gold.deviceclass.resource.k8s.io/devices"), 5000);
        assert_eq!(devices("requests.gpu.deviceclass.resource.k8s.io/devices"), 32000);
        assert_eq!(devices("silver.deviceclass.resource.k8s.io/devices"), 0);
        assert_eq!(format_usage("requests.gpu.deviceclass.resource.k8s.io/devices", 32000), "32");
    }

    #[test]
    fn runtime_class_overhead_follows_pod_request_and_limit_rules() {
        let pod = json!({"spec": {
            "containers": [{"resources": {"requests": {"cpu": "300m"}, "limits": {"cpu": "400m"}}}],
            "initContainers": [
                {"restartPolicy": "Always", "resources": {"limits": {"cpu": "200m"}}},
                {"resources": {"requests": {"cpu": "400m"}, "limits": {"cpu": "700m"}}}
            ],
            "overhead": {"cpu": "100m", "memory": "16Mi"}
        }});
        let quota = json!({});
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "cpu"), 700 * NANOS_PER_MILLI);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "requests.cpu"), 700 * NANOS_PER_MILLI);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "limits.cpu"), 1000 * NANOS_PER_MILLI);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "requests.memory"), 16 * 1024 * 1024 * 1000 * NANOS_PER_MILLI);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "limits.memory"), 0);
    }

    #[test]
    fn runtime_class_overhead_applies_to_pod_level_requests_and_limits() {
        let pod = json!({"spec": {
            "containers": [
                {"resources": {"requests": {"cpu": "100m"}, "limits": {"cpu": "400m"}}},
                {"resources": {"requests": {"cpu": "200m"}, "limits": {"cpu": "450m"}}}
            ],
            "resources": {"requests": {"cpu": "500m"}, "limits": {"cpu": "600m", "memory": "64Mi"}},
            "overhead": {"cpu": "100u", "memory": "1Mi", "example.com/device": "1"}
        }});
        let quota = json!({});
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "requests.cpu"), 500 * NANOS_PER_MILLI + 100_000);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "limits.cpu"), 600 * NANOS_PER_MILLI + 100_000);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "requests.memory"), 65 * 1024 * 1024 * 1000 * NANOS_PER_MILLI);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "limits.memory"), 65 * 1024 * 1024 * 1000 * NANOS_PER_MILLI);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "requests.example.com/device"), 1000 * NANOS_PER_MILLI);

        let mut budget_only = pod;
        budget_only["spec"]["containers"] = json!([{"name": "app", "image": "x"}]);
        let scoped = json!({"spec": {"scopes": ["NotBestEffort"]}});
        assert_eq!(usage_amount(&scoped, "", "pods", &budget_only, "requests.cpu"), 500 * NANOS_PER_MILLI + 100_000);
    }

    #[test]
    fn runtime_class_overhead_retains_sub_millicore_quota_usage_across_pods() {
        let store = Store::open(None).unwrap();
        let quota = json!({"metadata": {"name": "compute", "namespace": "default"},
            "spec": {"hard": {"requests.cpu": "250u", "pods": "4", "requests.storage": "2Gi"}}});
        store.create(ObjectKey::new("", "resourcequotas", "default", "compute"), quota.clone()).unwrap();
        for name in ["first", "second"] {
            let pod = json!({"metadata": {"name": name}, "spec": {"overhead": {"cpu": "100u"}}});
            assert!(exceeded(&store, "", "pods", "default", &pod).is_none());
            store.create(ObjectKey::new("", "pods", "default", name), pod).unwrap();
        }
        let claim = json!({"metadata": {"name": "data"}, "spec": {"resources": {"requests": {"storage": "1Gi"}}}});
        store.create(ObjectKey::new("", "persistentvolumeclaims", "default", "data"), claim.clone()).unwrap();
        assert!(exceeded(&store, "", "persistentvolumeclaims", "default", &claim).is_none());

        assert_eq!(json!(used(&store, &quota)), json!({"requests.cpu": "200u", "pods": "2", "requests.storage": "1Gi"}));
        let pod = json!({"metadata": {"name": "third"}, "spec": {"overhead": {"cpu": "100u"}}});
        assert_eq!(exceeded(&store, "", "pods", "default", &pod).as_deref(), Some(
            "exceeded quota: compute, requested: requests.cpu=100u, used: requests.cpu=200u, limited: requests.cpu=250u"
        ));
    }

    #[test]
    fn pvc_quota_rounds_each_storage_reservation_up_to_whole_bytes() {
        let mut pvc = json!({"spec": {"storageClassName": "fast",
            "resources": {"requests": {"storage": "1001m"}}}});
        let usage = |claim: &Value, key: &str| usage_amount(&Value::Null, "", "persistentvolumeclaims", claim, key);
        for key in ["requests.storage", "fast.storageclass.storage.k8s.io/requests.storage"] {
            assert_eq!(usage(&pvc, key), 2_000);
        }
        pvc["status"]["allocatedResources"]["storage"] = json!("2.000000001");
        assert_eq!(usage(&pvc, "requests.storage"), 3_000);
        pvc["spec"]["resources"]["requests"]["storage"] = json!("9007199254740993");
        assert_eq!(usage(&pvc, "requests.storage"), 9_007_199_254_740_993_000);
        let store = Store::open(None).unwrap();
        let quota = json!({"metadata": {"name": "exact", "namespace": "default"},
            "spec": {"hard": {"requests.storage": "9007199254740993"}}});
        store.create(ObjectKey::new("", "resourcequotas", "default", "exact"), quota).unwrap();
        assert!(exceeded(&store, "", "persistentvolumeclaims", "default", &pvc).is_none());
        pvc["spec"]["resources"]["requests"]["storage"] = json!("9007199254740993.1");
        assert!(exceeded(&store, "", "persistentvolumeclaims", "default", &pvc).is_some());
    }

    #[test]
    fn pvc_resize_recovery_keeps_quota_until_the_allocation_changes() -> anyhow::Result<()> {
        const CLASS_KEY: &str = "fast.storageclass.storage.k8s.io/requests.storage";
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let quota = api.create_object("", "resourcequotas", Some("default"), json!({
            "metadata": {"name": "capacity"},
            "spec": {"hard": {"requests.storage": "9Gi", (CLASS_KEY): "9Gi"}},
        }))?;
        let claim = |name, size| json!({"metadata": {"name": name}, "spec": {
            "accessModes": ["ReadWriteOnce"], "storageClassName": "fast",
            "resources": {"requests": {"storage": size}}
        }});
        let create = |name, size| api.create_object("", "persistentvolumeclaims", Some("default"), claim(name, size));
        let mut pvc = create("data", "9Gi")?;
        pvc["status"] = json!({
            "phase": "Bound", "capacity": {"storage": "1Gi"},
            "allocatedResources": {"storage": "9Gi"},
            "allocatedResourceStatuses": {"storage": "NodeResizeInfeasible"}
        });
        let mut pvc = api.update_status("", "persistentvolumeclaims", pvc)?;
        pvc["spec"]["resources"]["requests"]["storage"] = json!("5Gi");
        let mut pvc = api.update_object("", "persistentvolumeclaims", pvc)?;
        let usage = || json!(used(api.store(), &quota));
        assert_eq!(usage(), json!({"requests.storage": "9Gi", (CLASS_KEY): "9Gi"}));
        let error = create("other", "4Gi").expect_err("the driver still reserves 9Gi");
        assert!(error.is_forbidden() && error.message.contains(CLASS_KEY), "{error}");

        pvc["status"] = json!({
            "phase": "Bound", "capacity": {"storage": "5Gi"}, "allocatedResources": {"storage": "5Gi"}
        });
        let mut pvc = api.update_status("", "persistentvolumeclaims", pvc)?;
        assert_eq!(usage(), json!({"requests.storage": "5Gi", (CLASS_KEY): "5Gi"}));
        pvc["spec"]["resources"]["requests"]["storage"] = json!("6Gi");
        api.update_object("", "persistentvolumeclaims", pvc)?;
        assert_eq!(usage()["requests.storage"], "6Gi");
        create("other", "3Gi")?;
        assert_eq!(usage()[CLASS_KEY], "9Gi");
        Ok(())
    }

    fn class_quota(class: &str) -> Value {
        json!({"metadata": {"name": class, "namespace": "default"}, "spec": {
            "hard": {"persistentvolumeclaims": "1", "requests.storage": "5Gi"},
            "scopeSelector": {"matchExpressions": [
                {"scopeName": "VolumeAttributesClass", "operator": "In", "values": [class]}
            ]}
        }})
    }

    fn class_claim(name: &str, class: &str) -> Value {
        json!({"metadata": {"name": name}, "spec": {
            "storageClassName": "", "volumeAttributesClassName": class, "accessModes": ["ReadWriteOnce"],
            "resources": {"requests": {"storage": "1Gi"}}
        }})
    }

    #[test]
    fn volume_attributes_class_quota_checks_the_destination_on_update() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object("", "resourcequotas", Some("default"), class_quota("gold"))?;
        api.create_object("", "persistentvolumeclaims", Some("default"), class_claim("first", "gold"))?;
        let mut moving = api.create_object("", "persistentvolumeclaims", Some("default"), class_claim("moving", "silver"))?;
        moving["spec"]["volumeAttributesClassName"] = json!("gold");
        let error = api.update_object("", "persistentvolumeclaims", moving.clone()).unwrap_err();
        assert!(error.is_forbidden() && error.message.contains("persistentvolumeclaims=1"), "{error}");
        api.delete_named("", "persistentvolumeclaims", "default", "first")?;
        api.update_object("", "persistentvolumeclaims", moving)?;
        Ok(())
    }

    #[test]
    fn volume_attributes_class_quota_enforces_and_releases_claims() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let quota = api.create_object("", "resourcequotas", Some("default"), class_quota("gold"))?;
        let usage = || json!(used(api.store(), &quota));
        let empty = json!({"persistentvolumeclaims": "0", "requests.storage": "0"});
        let create = |name, class| api.create_object("", "persistentvolumeclaims", Some("default"), class_claim(name, class));
        assert_eq!(usage(), empty);
        create("first", "gold")?;
        create("other", "silver")?;
        assert_eq!(usage(), json!({"persistentvolumeclaims": "1", "requests.storage": "1Gi"}));
        let err = create("second", "gold").expect_err("only one gold claim is allowed");
        assert!(err.is_forbidden() && err.message.contains("persistentvolumeclaims=1"), "{err}");
        api.delete_named("", "persistentvolumeclaims", "default", "first")?;
        assert_eq!(usage(), empty);
        create("second", "gold")?;
        Ok(())
    }

    #[test]
    fn volume_attributes_class_quota_counts_each_referenced_class_once() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let usage = |class| json!(used(api.store(), &class_quota(class)));
        let full = json!({"persistentvolumeclaims": "1", "requests.storage": "1Gi"});
        let empty = json!({"persistentvolumeclaims": "0", "requests.storage": "0"});
        let mut claim = api.create_object("", "persistentvolumeclaims", Some("default"), class_claim("moving", "gold"))?;
        claim["status"] = json!({"phase": "Bound", "currentVolumeAttributesClassName": "gold"});
        claim = api.update_status("", "persistentvolumeclaims", claim)?;
        assert_eq!(usage("gold"), full);
        assert_eq!(usage("silver"), empty);
        claim["spec"]["volumeAttributesClassName"] = json!("silver");
        claim = api.update_object("", "persistentvolumeclaims", claim)?;
        assert_eq!(usage("gold"), full);
        assert_eq!(usage("silver"), full);
        claim["status"]["currentVolumeAttributesClassName"] = json!("silver");
        api.update_status("", "persistentvolumeclaims", claim)?;
        assert_eq!(usage("gold"), empty);
        assert_eq!(usage("silver"), full);
        Ok(())
    }

    #[test]
    fn volume_attributes_class_quota_matches_each_selector_against_references() {
        let matches = |claim: &Value, op, values: &[&str]| {
            let quota = json!({"spec": {"scopeSelector": {"matchExpressions": [
                {"scopeName": "VolumeAttributesClass", "operator": op, "values": values}
            ]}}});
            usage_amount(&quota, "", "persistentvolumeclaims", claim, "persistentvolumeclaims") == 1000
        };
        let mut claim = class_claim("moving", "");
        assert!(matches(&claim, "DoesNotExist", &[]));
        assert!(matches(&claim, "NotIn", &["gold"]));
        assert!(!matches(&claim, "Exists", &[]));
        claim["status"] = json!({"modifyVolumeStatus": {"targetVolumeAttributesClassName": "gold"}});
        assert!(matches(&claim, "In", &["gold"]));
        assert!(matches(&claim, "Exists", &[]));
        assert!(!matches(&claim, "DoesNotExist", &[]));
        assert!(!matches(&claim, "NotIn", &["gold"]));
        claim["spec"]["volumeAttributesClassName"] = json!("silver");
        assert!(matches(&claim, "NotIn", &["gold"]));
        assert!(matches(&claim, "In", &["gold", "silver"]));
    }

    #[test]
    fn cross_namespace_affinity_quota_tracks_usage_admission_and_release() {
        let store = Store::open(None).unwrap();
        let quota = json!({"metadata": {"name": "affinity", "namespace": "default"},
            "spec": {"hard": {"pods": "2"}, "scopeSelector": {"matchExpressions": [
                {"scopeName": "CrossNamespacePodAffinity", "operator": "Exists"}
            ]}}});
        store.create(ObjectKey::new("", "resourcequotas", "default", "affinity"), quota.clone()).unwrap();
        let key = |name: &str| ObjectKey::new("", "pods", "default", name);
        let pod = |term: Value| json!({"spec": {"affinity": {"podAntiAffinity": {
            "requiredDuringSchedulingIgnoredDuringExecution": [term]
        }}}});
        let local = pod(json!({"topologyKey": "region"}));
        let named = pod(json!({"topologyKey": "region", "namespaces": ["ns1"]}));
        let selected = pod(json!({"topologyKey": "region", "namespaceSelector": {"matchLabels": {"team": "ads"}}}));
        for (name, obj, count) in [("local", &local, "0"), ("named", &named, "1"), ("selected", &selected, "2")] {
            assert!(exceeded(&store, "", "pods", "default", obj).is_none());
            store.create(key(name), obj.clone()).unwrap();
            assert_eq!(used(&store, &quota)["pods"], count);
        }
        assert!(exceeded(&store, "", "pods", "default", &local).is_none());
        assert!(exceeded(&store, "", "pods", "default", &named).is_some());
        for name in ["named", "selected"] {
            store.delete(&key(name), None).unwrap();
        }
        assert_eq!(used(&store, &quota)["pods"], "0");
    }

    #[test]
    fn cross_namespace_affinity_checks_required_and_weighted_terms() {
        let quota = json!({"spec": {"scopes": ["CrossNamespacePodAffinity"]}});
        assert!(!pod_in_scope(&quota, &json!({"spec": {}})));
        for kind in ["podAffinity", "podAntiAffinity"] {
            let mut pod = json!({"spec": {"affinity": {(kind): {
                "requiredDuringSchedulingIgnoredDuringExecution": [{"namespaces": [], "namespaceSelector": null}],
                "preferredDuringSchedulingIgnoredDuringExecution": [{"weight": 1, "podAffinityTerm": {}}]
            }}}});
            assert!(!pod_in_scope(&quota, &pod));
            pod["spec"]["affinity"][kind]["preferredDuringSchedulingIgnoredDuringExecution"][0]["podAffinityTerm"] =
                json!({"namespaceSelector": {}});
            assert!(pod_in_scope(&quota, &pod));
            pod["spec"]["affinity"][kind] = json!({
                "requiredDuringSchedulingIgnoredDuringExecution": [{}, {"namespaces": ["default"]}]
            });
            assert!(pod_in_scope(&quota, &pod));
        }
    }

    #[test]
    fn best_effort_quota_counts_pods_with_storage_only_resources() {
        let store = Store::open(None).unwrap();
        let quota = json!({"metadata": {"name": "best-effort", "namespace": "default"},
            "spec": {"scopes": ["BestEffort"], "hard": {"pods": "1"}}});
        store.create(ObjectKey::new("", "resourcequotas", "default", "best-effort"), quota.clone()).unwrap();
        let pod = json!({"metadata": {"name": "storage-only"}, "spec": {
            "initContainers": [{"resources": {"requests": {"ephemeral-storage": "16Mi"}}}],
            "containers": [{"resources": {"limits": {"ephemeral-storage": "32Mi", "cpu": "0"}}}],
            "overhead": {"cpu": "100u", "memory": "1Mi"}
        }});
        assert!(exceeded(&store, "", "pods", "default", &pod).is_none());
        store.create(ObjectKey::new("", "pods", "default", "storage-only"), pod.clone()).unwrap();
        assert_eq!(json!(used(&store, &quota)), json!({"pods": "1"}));
        let mut next = pod;
        next["metadata"]["name"] = json!("next");
        assert_eq!(exceeded(&store, "", "pods", "default", &next).as_deref(), Some(
            "exceeded quota: best-effort, requested: pods=1, used: pods=1, limited: pods=1"
        ));

        let mut compute_pod = next.clone();
        compute_pod["spec"]["initContainers"][0]["resources"]["requests"]["cpu"] = json!("1u");
        assert!(exceeded(&store, "", "pods", "default", &compute_pod).is_none());
        let mut compute_pod = next;
        compute_pod["spec"]["containers"][0]["resources"]["limits"]["memory"] = json!("1Mi");
        assert!(exceeded(&store, "", "pods", "default", &compute_pod).is_none());
    }

    #[test]
    fn object_quota_survives_completion_and_sidecars_determine_scope() {
        let quota = json!({"spec":{"scopes":["NotBestEffort"]}});
        let mut pod = json!({"spec":{"containers":[{}],"initContainers":[{
            "restartPolicy":"Always", "resources":{"limits":{"cpu":"50m"}}
        }]}});
        let used = |pod: &Value, name: &str| usage_amount(&quota, "", "pods", pod, name);
        assert_eq!(used(&pod, "requests.cpu"), 50 * NANOS_PER_MILLI);
        assert_eq!(used(&pod, "pods"), 1000);
        pod["status"]["phase"] = json!("Failed");
        assert_eq!(used(&pod, "pods"), 0);
        assert_eq!(used(&pod, "requests.cpu"), 0);
        assert_eq!(used(&pod, "count/pods"), 1000);
    }

    #[test]
    fn compute_quota_keeps_held_resize_resources_and_exact_overhead() {
        let mut pod = json!({
            "spec": {"containers": [{"name": "app", "resources": {"requests": {"cpu": "100m"}}}],
                "overhead": {"cpu": "100u"}},
            "status": {"containerStatuses": [{"name": "app", "state": {"running": {}},
                "allocatedResources": {"cpu": "500m"}, "resources": {"requests": {"cpu": "400m"}}}]}
        });
        let used = |pod: &Value| usage_amount(&Value::Null, "", "pods", pod, "requests.cpu");
        assert_eq!(used(&pod), 500 * NANOS_PER_MILLI + 100_000);
        pod["status"]["containerStatuses"][0]["allocatedResources"]["cpu"] = json!("100m");
        assert_eq!(used(&pod), 400 * NANOS_PER_MILLI + 100_000);
        pod["status"]["containerStatuses"][0]["resources"]["requests"]["cpu"] = json!("100m");
        assert_eq!(used(&pod), 100 * NANOS_PER_MILLI + 100_000);
    }

    #[test]
    fn usage_and_formatting() {
        let quota = json!({"spec": {"hard": {"pods": "2", "requests.cpu": "1", "services.nodeports": "1"}}});
        let pod = json!({"spec": {"containers": [{"resources": {"requests": {"cpu": "500m"}}}]}, "status": {"phase": "Running"}});
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "pods"), 1000);
        assert_eq!(usage_amount(&quota, "", "pods", &pod, "requests.cpu"), 500 * NANOS_PER_MILLI);
        let dongle = json!({"spec": {"containers": [{"resources": {"requests": {"example.com/dongle": "2"}}}]}});
        assert_eq!(usage_amount(&quota, "", "pods", &dongle, "requests.example.com/dongle"), 2000 * NANOS_PER_MILLI);
        let done = json!({"spec": {}, "status": {"phase": "Succeeded"}});
        assert_eq!(usage_amount(&quota, "", "pods", &done, "pods"), 0);
        let svc = json!({"spec": {"type": "NodePort", "ports": [{"port": 80}]}});
        assert_eq!(usage_amount(&quota, "", "services", &svc, "services.nodeports"), 1000);
        assert_eq!(format("requests.cpu", 500), "500m");
        assert_eq!(format("requests.memory", 1024 * 1024 * 1000), "1Mi");
        assert_eq!(format("pods", 2000), "2");
        let terminating = json!({"spec": {"scopes": ["Terminating"], "hard": {"pods": "1"}}});
        assert_eq!(usage_amount(&terminating, "", "pods", &pod, "pods"), 0);
        let mut deadline = pod.clone();
        deadline["spec"]["activeDeadlineSeconds"] = json!(3600);
        assert_eq!(usage_amount(&terminating, "", "pods", &deadline, "pods"), 1000);
    }
}
