//! Defaulting the real API server applies to workload objects, plus the two
//! admission plugins every pod goes through (ServiceAccount token injection
//! and DefaultTolerationSeconds). Controllers and the node agent rely on these
//! fields being present, as their Kubernetes counterparts do.

use serde_json::{Map, Value, json};

use super::resources;

pub const SA_MOUNT_PATH: &str = "/var/run/secrets/kubernetes.io/serviceaccount";
pub const ROOT_CA_CONFIGMAP: &str = "kube-root-ca.crt";
pub const DEFAULT_STORAGE_CLASS: &str = "local-path";
pub(crate) const DEFAULT_SCHEDULER: &str = "default-scheduler";

fn obj_entry<'a>(map: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    if !map.get(key).is_some_and(Value::is_object) {
        map[key] = json!({});
    }
    map[key].as_object_mut().unwrap()
}

fn set_default(map: &mut Map<String, Value>, key: &str, value: Value) {
    if map.get(key).is_none_or(Value::is_null) {
        map.insert(key.into(), value);
    }
}

pub(crate) fn scheduler_name_is_unset(name: Option<&Value>) -> bool {
    name.is_none_or(|name| name.is_null() || name == "")
}

fn default_scheduler(spec: &mut Map<String, Value>) {
    if scheduler_name_is_unset(spec.get("schedulerName")) {
        spec.insert("schedulerName".into(), json!(DEFAULT_SCHEDULER));
    }
}

pub(super) fn negative_grace_period(spec: &Map<String, Value>) -> bool {
    spec.get("terminationGracePeriodSeconds").and_then(Value::as_i64).is_some_and(|n| n < 0)
}

/// Apply on Pod create, update and legacy reads. Kubernetes leaves negative
/// grace periods alone in Pod templates until a controller creates a Pod.
pub(super) fn pod_object_fields(spec: &mut Map<String, Value>) {
    default_scheduler(spec);
    if negative_grace_period(spec) {
        spec.insert("terminationGracePeriodSeconds".into(), json!(1));
    }
}

pub(crate) fn image_volume_pull_policy(reference: &str) -> &'static str {
    match super::agent::crun::image::Reference::parse(reference) {
        Ok(reference) if reference.tag.as_deref() == Some("latest") => "Always",
        _ => "IfNotPresent",
    }
}

fn image_volume_defaults(spec: &mut Map<String, Value>) {
    for volume in spec.get_mut("volumes").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(source) = volume.get_mut("image").and_then(Value::as_object_mut)
            && source.get("pullPolicy").is_none_or(|policy| policy.is_null() || policy == "")
        {
            let reference = source.get("reference").and_then(Value::as_str).unwrap_or_default();
            source.insert("pullPolicy".into(), json!(image_volume_pull_policy(reference)));
        }
    }
}

/// Snapshot the Pod's labels in affinity selectors at creation, as in v1.33.
pub(super) fn pod_affinity_selectors(pod: &mut Value) {
    let Some(labels) = pod.pointer("/metadata/labels").and_then(Value::as_object).cloned() else { return };
    let Some(affinity) = pod.pointer_mut("/spec/affinity") else { return };
    for field in ["podAffinity", "podAntiAffinity"] {
        let Some(rules) = affinity.get_mut(field) else { continue };
        visit_affinity_terms(rules, |term| {
            if !term.get("labelSelector").is_some_and(Value::is_object) { return; }
            let mut expressions = Vec::new();
            for (field, operator) in [("matchLabelKeys", "In"), ("mismatchLabelKeys", "NotIn")] {
                for key in term.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    if let Some(label) = labels.get(key).and_then(Value::as_str) {
                        expressions.push(json!({"key": key, "operator": operator, "values": [label]}));
                    }
                }
            }
            if !expressions.is_empty() {
                let matches = obj_entry(term, "labelSelector").entry("matchExpressions").or_insert_with(|| json!([]));
                if matches.is_null() {
                    *matches = json!([]);
                }
                if let Some(matches) = matches.as_array_mut() {
                    matches.extend(expressions);
                }
            }
        });
    }
}

fn visit_affinity_terms(rules: &mut Value, mut visit: impl FnMut(&mut Value)) {
    for (field, weighted) in [
        ("requiredDuringSchedulingIgnoredDuringExecution", false),
        ("preferredDuringSchedulingIgnoredDuringExecution", true),
    ] {
        for rule in rules.get_mut(field).and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(term) = if weighted { rule.get_mut("podAffinityTerm") } else { Some(rule) } {
                visit(term);
            }
        }
    }
}

fn normalize_affinity_rule_values(rules: &mut Value) {
    visit_affinity_terms(rules, |term| {
        for field in ["labelSelector", "namespaceSelector"] {
            let Some(selector) = term.get_mut(field) else { continue };
            if let Some(labels) = selector.get_mut("matchLabels").and_then(Value::as_object_mut) {
                for label in labels.values_mut().filter(|value| value.is_null()) {
                    *label = json!("");
                }
            }
            for expr in selector.get_mut("matchExpressions").and_then(Value::as_array_mut).into_iter().flatten() {
                if let Some(values) = expr.get_mut("values").and_then(Value::as_array_mut) {
                    for value in values.iter_mut().filter(|value| value.is_null()) {
                        *value = json!("");
                    }
                }
            }
        }
    });
}

pub(super) fn normalize_pod_affinity_values(pod: &mut Value) {
    let Some(affinity) = pod.pointer_mut("/spec/affinity") else { return };
    for field in ["podAffinity", "podAntiAffinity"] {
        if let Some(rules) = affinity.get_mut(field) {
            normalize_affinity_rule_values(rules);
        }
    }
}

/// Keep the create-time selector when an equivalent update drops the
/// expressions merged from matchLabelKeys and mismatchLabelKeys. A real
/// affinity edit is left in place for validation to reject.
pub(super) fn preserve_pod_affinity(pod: &mut Value, old: &Value) {
    let Some(old_affinity) = old
        .pointer("/spec/affinity")
        .filter(|affinity| !affinity.is_null())
    else {
        return;
    };
    if pod.pointer("/spec/affinity").is_none_or(Value::is_null) {
        return;
    }
    for field in ["podAffinity", "podAntiAffinity"] {
        let old_rules = old_affinity.get(field).filter(|rules| !rules.is_null());
        let new_rules = pod
            .pointer(&format!("/spec/affinity/{field}"))
            .filter(|rules| !rules.is_null());
        let (old_stripped, old_suffix) = split_rules(old_rules);
        let (new_stripped, new_suffix) = split_rules(new_rules);
        if canonical_rules(new_stripped.as_ref()) != canonical_rules(old_stripped.as_ref()) {
            continue;
        }
        // A client that rewrites the merged requirements is changing affinity.
        // Omitting them, as server-side apply of the original manifest does, is not.
        if !new_suffix.is_empty()
            && canonical(&Value::Array(new_suffix)) != canonical(&Value::Array(old_suffix))
        {
            continue;
        }
        let Some(old_rules) = old_rules else {
            if let Some(affinity) = pod
                .get_mut("spec")
                .and_then(|spec| spec.get_mut("affinity"))
                .and_then(Value::as_object_mut)
            {
                affinity.remove(field);
            }
            continue;
        };
        pod["spec"]["affinity"][field] = old_rules.clone();
    }
}

/// Pod affinity and anti-affinity, compared with object-key order ignored.
pub(super) fn inter_pod_affinity_changed(pod: &Value, old: &Value) -> bool {
    ["podAffinity", "podAntiAffinity"].into_iter().any(|field| {
        canonical_rules(pod.pointer(&format!("/spec/affinity/{field}")))
            != canonical_rules(old.pointer(&format!("/spec/affinity/{field}")))
    })
}

fn canonical_rules(rules: Option<&Value>) -> Value {
    let mut rules = rules.cloned().unwrap_or(Value::Null);
    normalize_affinity_rule_values(&mut rules);
    canonical(&rules)
}

fn split_rules(rules: Option<&Value>) -> (Option<Value>, Vec<Value>) {
    let Some(rules) = rules else {
        return (None, Vec::new());
    };
    let mut rules = rules.clone();
    let mut suffix = Vec::new();
    visit_affinity_terms(&mut rules, |term| suffix.extend(strip_merged_suffix(term)));
    (Some(rules), suffix)
}

/// The API server appends one requirement per present label, match keys
/// first and mismatch keys second. Drop that suffix, not an earlier copy
/// the user wrote themselves. The popped requirements come back last-first.
fn strip_merged_suffix(term: &mut Value) -> Vec<Value> {
    let match_keys = string_list(term.get("matchLabelKeys"));
    let mismatch_keys = string_list(term.get("mismatchLabelKeys"));
    let Some(expressions) = term
        .pointer_mut("/labelSelector/matchExpressions")
        .and_then(Value::as_array_mut)
    else {
        return Vec::new();
    };
    let mut popped = Vec::new();
    for key in mismatch_keys.iter().rev() {
        if let Some(expression) = pop_generated(expressions, key, "NotIn") {
            popped.push(expression);
        }
    }
    for key in match_keys.iter().rev() {
        if let Some(expression) = pop_generated(expressions, key, "In") {
            popped.push(expression);
        }
    }
    if expressions.is_empty()
        && let Some(selector) = term.get_mut("labelSelector").and_then(Value::as_object_mut)
    {
        selector.remove("matchExpressions");
    }
    popped
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn pop_generated(expressions: &mut Vec<Value>, key: &str, operator: &str) -> Option<Value> {
    let generated = expressions.last().is_some_and(|last| {
        last.get("key").and_then(Value::as_str) == Some(key)
            && last.get("operator").and_then(Value::as_str) == Some(operator)
            && last
                .get("values")
                .and_then(Value::as_array)
                .is_some_and(|values| values.len() == 1 && values[0].is_string())
    });
    generated.then(|| expressions.pop()).flatten()
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().cloned().collect();
            keys.sort();
            let mut out = Map::new();
            for key in keys {
                let Some(child) = map.get(&key).filter(|child| !child.is_null()) else {
                    continue;
                };
                out.insert(key, canonical(child));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Device request defaults apply in either served layout.
pub(super) fn dra_claim_spec(spec: &mut Value, beta: bool) {
    for request in spec.pointer_mut("/devices/requests").and_then(Value::as_array_mut)
        .into_iter().flatten().filter_map(Value::as_object_mut)
    {
        if beta {
            if request.get("deviceClassName").and_then(Value::as_str).is_some_and(|name| !name.is_empty()) {
                dra_request_allocation_defaults(request);
            }
            dra_request_toleration_defaults(request);
        } else if let Some(exact) = request.get_mut("exactly").and_then(Value::as_object_mut) {
            dra_request_allocation_defaults(exact);
            dra_request_toleration_defaults(exact);
        }
        for subrequest in request.get_mut("firstAvailable").and_then(Value::as_array_mut)
            .into_iter().flatten().filter_map(Value::as_object_mut)
        {
            dra_request_allocation_defaults(subrequest);
            dra_request_toleration_defaults(subrequest);
        }
    }
}

fn dra_request_allocation_defaults(request: &mut Map<String, Value>) {
    if request.get("allocationMode").is_none_or(|v| v.is_null() || v.as_str() == Some("")) {
        request.insert("allocationMode".into(), json!("ExactCount"));
    }
    if request.get("allocationMode").and_then(Value::as_str) == Some("ExactCount")
        && request.get("count").is_none_or(|v| v.is_null() || v.as_i64() == Some(0))
    {
        request.insert("count".into(), json!(1));
    }
}

pub(super) fn dra_request_toleration_defaults(request: &mut Map<String, Value>) {
    for toleration in request.get_mut("tolerations").and_then(Value::as_array_mut)
        .into_iter().flatten().filter_map(Value::as_object_mut)
    {
        if toleration.get("operator").is_none_or(|v| v.is_null() || v.as_str() == Some("")) {
            toleration.insert("operator".into(), json!("Equal"));
        }
    }
}

/// `serviceAccount` is the pod's ServiceAccount object, if it exists (for
/// `automountServiceAccountToken: false`). `suffix` names the token volume.
/// `toleration_seconds` are the default not-ready and unreachable
/// tolerations (DefaultTolerationSeconds).
pub fn pod_on_create(pod: &mut Value, service_account: Option<&Value>, suffix: &str, toleration_seconds: (u64, u64)) {
    let spec = obj_entry(pod, "spec");
    set_default(spec, "restartPolicy", json!("Always"));
    set_default(spec, "dnsPolicy", json!("ClusterFirst"));
    pod_object_fields(spec);
    set_default(spec, "terminationGracePeriodSeconds", json!(30));
    set_default(spec, "securityContext", json!({}));
    set_default(spec, "enableServiceLinks", json!(true));
    set_default(spec, "priority", json!(0));
    set_default(spec, "preemptionPolicy", json!("PreemptLowerPriority"));
    let sa = spec
        .get("serviceAccountName")
        .or_else(|| spec.get("serviceAccount"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();
    spec.insert("serviceAccountName".into(), json!(sa));
    spec.insert("serviceAccount".into(), json!(sa));
    // ServiceAccount admission: a pod without pull Secrets gets its
    // ServiceAccount's.
    let has_pull_secrets = spec.get("imagePullSecrets").and_then(Value::as_array).is_some_and(|l| !l.is_empty());
    if let Some(list) = service_account.and_then(|sa| sa.get("imagePullSecrets")).and_then(Value::as_array).filter(|l| !l.is_empty() && !has_pull_secrets) {
        spec.insert("imagePullSecrets".into(), json!(list));
    }

    let tolerations = spec
        .entry("tolerations")
        .or_insert_with(|| json!([]));
    if let Some(list) = tolerations.as_array_mut() {
        let (not_ready, unreachable) = toleration_seconds;
        for (taint, seconds) in [("node.kubernetes.io/not-ready", not_ready), ("node.kubernetes.io/unreachable", unreachable)] {
            let present = list.iter().any(|t| {
                t.get("key").and_then(Value::as_str) == Some(taint)
                    || (t.get("operator").and_then(Value::as_str) == Some("Exists") && t.get("key").is_none())
            });
            if !present {
                list.push(json!({"key": taint, "operator": "Exists", "effect": "NoExecute", "tolerationSeconds": seconds}));
            }
        }
    }

    for field in ["initContainers", "containers", "ephemeralContainers"] {
        if let Some(containers) = spec.get_mut(field).and_then(Value::as_array_mut) {
            for c in containers {
                container(c);
            }
        }
    }

    image_volume_defaults(spec);
    let automount = spec
        .get("automountServiceAccountToken")
        .and_then(Value::as_bool)
        .or_else(|| service_account.and_then(|sa| sa.get("automountServiceAccountToken")).and_then(Value::as_bool))
        .unwrap_or(true);
    if automount {
        inject_service_account_token(spec, suffix);
    }

    let qos = qos_class(spec);
    pod["status"] = json!({"phase": "Pending", "qosClass": qos});
}

fn inject_service_account_token(spec: &mut Map<String, Value>, suffix: &str) {
    let already = ["containers", "initContainers"].iter().any(|field| {
        spec.get(*field).and_then(Value::as_array).is_some_and(|cs| {
            cs.iter().any(|c| {
                c.get("volumeMounts")
                    .and_then(Value::as_array)
                    .is_some_and(|ms| ms.iter().any(|m| m.get("mountPath").and_then(Value::as_str) == Some(SA_MOUNT_PATH)))
            })
        })
    });
    if already {
        return;
    }
    let volume = format!("kube-api-access-{suffix}");
    let volumes = spec.entry("volumes").or_insert_with(|| json!([]));
    if let Some(vs) = volumes.as_array_mut() {
        vs.push(json!({
            "name": volume,
            "projected": {
                "defaultMode": 420,
                "sources": [
                    {"serviceAccountToken": {"expirationSeconds": 3607, "path": "token"}},
                    {"configMap": {"name": ROOT_CA_CONFIGMAP, "items": [{"key": "ca.crt", "path": "ca.crt"}]}},
                    {"downwardAPI": {"items": [{"path": "namespace", "fieldRef": {"apiVersion": "v1", "fieldPath": "metadata.namespace"}}]}},
                ],
            },
        }));
    }
    for field in ["initContainers", "containers"] {
        if let Some(cs) = spec.get_mut(field).and_then(Value::as_array_mut) {
            for c in cs {
                let mounts = c
                    .as_object_mut()
                    .map(|m| m.entry("volumeMounts").or_insert_with(|| json!([])));
                if let Some(Value::Array(ms)) = mounts {
                    ms.push(json!({"name": volume, "mountPath": SA_MOUNT_PATH, "readOnly": true}));
                }
            }
        }
    }
}

/// Container defaults for every element of a container list.
pub fn containers(list: &mut Value) {
    for c in list.as_array_mut().into_iter().flatten() {
        container(c);
    }
}

/// The defaults the API server gives a pod template (Deployment,
/// ReplicaSet, StatefulSet, DaemonSet, Job, CronJob) at `ptr`, as for pods
/// minus what admission adds to pods only (service account, tolerations).
/// Clients rely on them: `kubectl patch` with a JSON patch `replace` of
/// `.../containers/0/imagePullPolicy` needs the field to exist.
pub fn pod_template(obj: &mut Value, ptr: &str) {
    if let Some(spec) = obj.pointer_mut(&format!("{ptr}/spec")).and_then(Value::as_object_mut) {
        set_default(spec, "restartPolicy", json!("Always"));
    }
    job_pod_template(obj, ptr);
}

/// A Job's pod template: as `pod_template`, but without a default restart
/// policy (Jobs must name OnFailure or Never; upstream rejects a missing one).
pub fn job_pod_template(obj: &mut Value, ptr: &str) {
    let Some(spec) = obj.pointer_mut(&format!("{ptr}/spec")).and_then(Value::as_object_mut) else { return };
    set_default(spec, "dnsPolicy", json!("ClusterFirst"));
    default_scheduler(spec);
    set_default(spec, "terminationGracePeriodSeconds", json!(30));
    set_default(spec, "securityContext", json!({}));
    image_volume_defaults(spec);
    for field in ["initContainers", "containers"] {
        if let Some(containers) = spec.get_mut(field).and_then(Value::as_array_mut) {
            for c in containers {
                container(c);
            }
        }
    }
}

fn container(c: &mut Value) {
    let Some(m) = c.as_object_mut() else { return };
    let image = m.get("image").and_then(Value::as_str).unwrap_or_default().to_string();
    let tagged = image
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains(':') || last.contains('@'));
    let latest = !tagged || image.ends_with(":latest");
    set_default(m, "imagePullPolicy", json!(if latest { "Always" } else { "IfNotPresent" }));
    set_default(m, "terminationMessagePath", json!("/dev/termination-log"));
    set_default(m, "terminationMessagePolicy", json!("File"));
    set_default(m, "resources", json!({}));
    if let Some(ports) = m.get_mut("ports").and_then(Value::as_array_mut) {
        for p in ports {
            if let Some(pm) = p.as_object_mut() {
                set_default(pm, "protocol", json!("TCP"));
            }
        }
    }
    for probe in ["readinessProbe", "livenessProbe", "startupProbe"] {
        if let Some(p) = m.get_mut(probe).and_then(Value::as_object_mut) {
            // 0 is "unset" too: protobuf clients send these non-pointer fields.
            for (k, v) in [("timeoutSeconds", 1), ("periodSeconds", 10), ("successThreshold", 1), ("failureThreshold", 3)] {
                if p.get(k).is_none_or(|x| *x == json!(0)) {
                    p.insert(k.into(), json!(v));
                }
            }
            if let Some(h) = p.get_mut("httpGet").and_then(Value::as_object_mut) {
                set_default(h, "scheme", json!("HTTP"));
                set_default(h, "path", json!("/"));
            }
        }
    }
}

/// Only CPU and memory affect QoS. A Pod budget takes precedence over
/// individual containers, even when only one of those resources is set.
pub fn qos_class(spec: &Map<String, Value>) -> &'static str {
    let budget = spec.get("resources").filter(|resources| {
        ["requests", "limits"].iter().any(|field| {
            resources[*field].as_object().is_some_and(|list| {
                list.keys().any(|key| matches!(key.as_str(), "cpu" | "memory") || key.starts_with("hugepages-"))
            })
        })
    });
    let containers = ["initContainers", "containers"].into_iter()
        .filter_map(|field| spec.get(field).and_then(Value::as_array))
        .flatten()
        .map(|c| &c["resources"]);
    let mut any = false;
    let mut guaranteed = true;
    for requirements in budget.into_iter().chain(containers.filter(|_| budget.is_none())) {
        for key in ["cpu", "memory"] {
            let limit = requirements["limits"].get(key).and_then(resources::nanos_of);
            let request = requirements["requests"].get(key).and_then(resources::nanos_of).or_else(|| {
                // A Pod limit defaults its request from the containers first.
                let limit = limit?;
                if budget.is_some() {
                    return resources::container_request_peak(spec, key).or(Some(limit));
                }
                Some(limit)
            });
            any |= limit.unwrap_or(0) > 0 || request.unwrap_or(0) > 0;
            guaranteed &= limit.unwrap_or(0) > 0 && request == limit;
        }
    }
    if !any {
        "BestEffort"
    } else if guaranteed {
        "Guaranteed"
    } else {
        "Burstable"
    }
}

pub fn job(obj: &mut Value, old: Option<&Value>) {
    let uid = obj.pointer("/metadata/uid").and_then(Value::as_str).unwrap_or_default().to_string();
    let name = obj.pointer("/metadata/name").and_then(Value::as_str).unwrap_or_default().to_string();
    let spec = obj_entry(obj, "spec");
    if spec.get("parallelism").is_none() && spec.get("completions").is_none() {
        spec.insert("completions".into(), json!(1));
    }
    set_default(spec, "parallelism", json!(1));
    set_default(spec, "backoffLimit", json!(6));
    set_default(spec, "completionMode", json!("NonIndexed"));
    set_default(spec, "suspend", json!(false));
    let replacement = if spec.get("podFailurePolicy").is_some_and(|p| !p.is_null()) {
        "Failed"
    } else {
        "TerminatingOrFailed"
    };
    set_default(spec, "podReplacementPolicy", json!(replacement));
    let manual = spec.get("manualSelector").and_then(Value::as_bool) == Some(true);
    if manual {
        return;
    }
    // The selector and the template labels are generated once and immutable.
    if let Some(old_selector) = old.and_then(|o| o.pointer("/spec/selector")) {
        spec.insert("selector".into(), old_selector.clone());
    } else {
        spec.insert(
            "selector".into(),
            json!({"matchLabels": {"batch.kubernetes.io/controller-uid": uid}}),
        );
    }
    let uid = spec
        .get("selector")
        .and_then(|s| s.pointer("/matchLabels/batch.kubernetes.io~1controller-uid"))
        .and_then(Value::as_str)
        .unwrap_or(&uid)
        .to_string();
    if !spec.get("template").is_some_and(Value::is_object) {
        spec.insert("template".into(), json!({}));
    }
    let template = &mut spec["template"];
    let labels = obj_entry(obj_entry_value(template, "metadata"), "labels");
    for (k, v) in [
        ("batch.kubernetes.io/controller-uid", &uid),
        ("batch.kubernetes.io/job-name", &name),
        ("controller-uid", &uid),
        ("job-name", &name),
    ] {
        labels.insert(k.into(), json!(v));
    }
}

fn obj_entry_value<'a>(map: &'a mut Value, key: &str) -> &'a mut Value {
    if !map.get(key).is_some_and(Value::is_object) {
        map[key] = json!({});
    }
    &mut map[key]
}

pub fn cronjob(obj: &mut Value) {
    let spec = obj_entry(obj, "spec");
    set_default(spec, "concurrencyPolicy", json!("Allow"));
    set_default(spec, "suspend", json!(false));
    set_default(spec, "successfulJobsHistoryLimit", json!(3));
    set_default(spec, "failedJobsHistoryLimit", json!(1));
}

/// Fill in a RollingUpdate strategy's parameters (`defaults`) when the
/// object names the type, or the whole strategy when it names nothing.
fn rolling_update(spec: &mut Map<String, Value>, field: &str, defaults: Value) {
    let strategy = spec.entry(field).or_insert_with(|| json!({}));
    if !strategy.is_object() {
        *strategy = json!({});
    }
    let s = strategy.as_object_mut().unwrap();
    if s.get("type").and_then(Value::as_str).is_none_or(str::is_empty) {
        s.insert("type".into(), json!("RollingUpdate"));
    }
    if s.get("type").and_then(Value::as_str) != Some("RollingUpdate") {
        return;
    }
    let ru = s.entry("rollingUpdate").or_insert_with(|| json!({}));
    if !ru.is_object() {
        *ru = json!({});
    }
    let ru = ru.as_object_mut().unwrap();
    for (k, v) in defaults.as_object().into_iter().flatten() {
        if ru.get(k).is_none_or(Value::is_null) {
            ru.insert(k.clone(), v.clone());
        }
    }
}

pub fn statefulset(obj: &mut Value) {
    let spec = obj_entry(obj, "spec");
    set_default(spec, "replicas", json!(1));
    set_default(spec, "podManagementPolicy", json!("OrderedReady"));
    rolling_update(spec, "updateStrategy", json!({"partition": 0}));
    set_default(spec, "revisionHistoryLimit", json!(10));
    set_default(
        spec,
        "persistentVolumeClaimRetentionPolicy",
        json!({"whenDeleted": "Retain", "whenScaled": "Retain"}),
    );
}

pub fn daemonset(obj: &mut Value) {
    let spec = obj_entry(obj, "spec");
    rolling_update(spec, "updateStrategy", json!({"maxUnavailable": 1, "maxSurge": 0}));
    set_default(spec, "revisionHistoryLimit", json!(10));
}

pub(crate) fn snapshot_source(claim: &Value) -> Option<&Value> {
    ["/spec/dataSource", "/spec/dataSourceRef"]
        .into_iter()
        .filter_map(|path| claim.pointer(path))
        .find(|source| source["apiGroup"] == "snapshot.storage.k8s.io" && source["kind"] == "VolumeSnapshot")
}

/// Fill a missing same-namespace VolumeSnapshot source.
///
/// Snapshot controller v8.2.0 decides that a restore is in progress by
/// reading `spec.dataSource`. Clients and objects stored before both fields
/// were written can carry only `spec.dataSourceRef`. A `dataSourceRef` with
/// a namespace stays as it is: `dataSource` cannot name another namespace.
pub(crate) fn normalize_snapshot_source(obj: &mut Value) {
    let snapshot = snapshot_source(obj)
        .filter(|source| source["namespace"].is_null() || source["namespace"] == "")
        .filter(|_| obj["spec"]["dataSource"].is_null() || obj["spec"]["dataSourceRef"].is_null())
        .cloned();
    let Some(snapshot) = snapshot else { return };
    let spec = obj_entry(obj, "spec");
    let local = json!({
        "apiGroup": snapshot["apiGroup"],
        "kind": snapshot["kind"],
        "name": snapshot["name"],
    });
    set_default(spec, "dataSource", local.clone());
    set_default(spec, "dataSourceRef", local);
}

fn claim_source_identity(source: &Value) -> Option<Value> {
    if source.is_null() {
        return None;
    }
    let mut identity = serde_json::Map::new();
    for key in ["apiGroup", "kind", "name"] {
        if let Some(value) = source.get(key).filter(|value| !value.is_null()) {
            identity.insert(key.to_string(), value.clone());
        }
    }
    if let Some(namespace) = source
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|namespace| !namespace.is_empty())
    {
        identity.insert("namespace".into(), json!(namespace));
    }
    Some(Value::Object(identity))
}

/// The snapshot source immutability compares. A same-namespace source has no
/// namespace; a legacy cross-namespace `dataSourceRef` keeps its namespace.
/// Name alone is not enough: `other/backup` and a local `backup` are different
/// sources, as are two different namespaces with the same snapshot name.
///
/// A legacy claim can store both fields naming different snapshots. The
/// mismatch error is one string for every pair, so ratcheting that error
/// would let a later update retarget either side. Both identities are part
/// of the comparison. A pair that agrees still compares as one source, which
/// is what a claim stored with only one of the fields becomes after defaulting.
pub(crate) fn snapshot_source_identity(claim: &Value) -> Option<Value> {
    snapshot_source(claim)?;
    let source = claim.pointer("/spec/dataSource").and_then(claim_source_identity);
    let reference = claim.pointer("/spec/dataSourceRef").and_then(claim_source_identity);
    match (source, reference) {
        (Some(source), Some(reference)) if source != reference => {
            Some(json!({"dataSource": source, "dataSourceRef": reference}))
        }
        (Some(source), _) | (_, Some(source)) => Some(source),
        (None, None) => None,
    }
}

/// Put the spec that was stored back. Status admission can see a webhook
/// rewrite it; the status subresource does not persist that rewrite.
pub(crate) fn restore_stored_spec(old: &Value, obj: &mut Value) {
    match old.get("spec") {
        Some(spec) => obj["spec"] = spec.clone(),
        None => {
            if let Some(map) = obj.as_object_mut() {
                map.remove("spec");
            }
        }
    }
}

pub fn pvc(obj: &mut Value, old: Option<&Value>) {
    normalize_snapshot_source(obj);
    let spec = obj_entry(obj, "spec");
    set_default(spec, "volumeMode", json!("Filesystem"));
    if old.is_none() {
        obj["status"] = json!({"phase": "Pending"});
    }
}

/// A core/v1 Event as events.k8s.io/v1.
pub fn event_to_v1(core: &Value) -> Value {
    let mut out = json!({"apiVersion": "events.k8s.io/v1", "kind": "Event", "metadata": core.get("metadata").cloned().unwrap_or_else(|| json!({}))});
    let copy = |out: &mut Value, from: &str, to: &str| {
        if let Some(v) = core.get(from).filter(|v| !v.is_null()) {
            out[to] = v.clone();
        }
    };
    copy(&mut out, "involvedObject", "regarding");
    copy(&mut out, "related", "related");
    copy(&mut out, "message", "note");
    copy(&mut out, "reason", "reason");
    copy(&mut out, "type", "type");
    copy(&mut out, "action", "action");
    copy(&mut out, "eventTime", "eventTime");
    copy(&mut out, "series", "series");
    copy(&mut out, "reportingComponent", "reportingController");
    copy(&mut out, "reportingInstance", "reportingInstance");
    copy(&mut out, "source", "deprecatedSource");
    copy(&mut out, "firstTimestamp", "deprecatedFirstTimestamp");
    copy(&mut out, "lastTimestamp", "deprecatedLastTimestamp");
    copy(&mut out, "count", "deprecatedCount");
    out
}

/// An events.k8s.io/v1 Event as core/v1.
pub fn event_to_core(v1: &Value) -> Value {
    let mut out = json!({"apiVersion": "v1", "kind": "Event", "metadata": v1.get("metadata").cloned().unwrap_or_else(|| json!({}))});
    let copy = |out: &mut Value, from: &str, to: &str| {
        if let Some(v) = v1.get(from).filter(|v| !v.is_null()) {
            out[to] = v.clone();
        }
    };
    copy(&mut out, "regarding", "involvedObject");
    copy(&mut out, "related", "related");
    copy(&mut out, "note", "message");
    copy(&mut out, "reason", "reason");
    copy(&mut out, "type", "type");
    copy(&mut out, "action", "action");
    copy(&mut out, "eventTime", "eventTime");
    copy(&mut out, "series", "series");
    copy(&mut out, "reportingController", "reportingComponent");
    copy(&mut out, "reportingInstance", "reportingInstance");
    copy(&mut out, "deprecatedSource", "source");
    // core/v1 selects events by source component: the reporting controller.
    if out.pointer("/source/component").is_none()
        && let Some(rc) = v1.get("reportingController").filter(|v| !v.is_null())
    {
        if let Some(source) = out.get_mut("source").and_then(Value::as_object_mut) {
            source.insert("component".into(), rc.clone());
        } else {
            out["source"] = json!({"component": rc});
        }
    }
    copy(&mut out, "deprecatedFirstTimestamp", "firstTimestamp");
    copy(&mut out, "deprecatedLastTimestamp", "lastTimestamp");
    copy(&mut out, "deprecatedCount", "count");
    if out.get("involvedObject").is_none() {
        out["involvedObject"] = json!({});
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pod_qos_uses_only_nonzero_compute_resources_at_the_right_scope() {
        let class = |spec: Value| {
            let mut pod = json!({"spec": spec});
            pod_on_create(&mut pod, None, "abcde", (300, 300));
            pod["status"]["qosClass"].clone()
        };
        for requests in [json!({"example.com/device":"1"}), json!({"ephemeral-storage":"4Mi"}), json!({"cpu":"0","memory":"0"})] {
            assert_eq!(class(json!({"containers":[{"resources":{"requests":requests}}]})), "BestEffort");
        }
        let mut spec = json!({"containers":[{"resources":{
            "limits":{"cpu":"1","memory":"512Mi"},"requests":{"cpu":"1000m","memory":"0.5Gi"}
        }}]});
        assert_eq!(class(spec.clone()), "Guaranteed");
        spec["initContainers"] = json!([{}]);
        assert_eq!(class(spec.clone()), "Burstable");
        spec["resources"] = json!({"limits":{"cpu":"1","memory":"512Mi"}});
        assert_eq!(class(spec.clone()), "Guaranteed");
        spec["resources"]["limits"]["memory"] = json!("1Gi");
        assert_eq!(class(spec.clone()), "Burstable");
        spec["resources"]["requests"] = json!({"cpu":"1","memory":"1024Mi"});
        assert_eq!(class(spec), "Guaranteed");
    }

    #[test]
    fn image_volume_defaults_follow_the_reference_without_overriding_policy() {
        let digest = format!("registry.local:5000/repo/image@sha256:{}", "a".repeat(64));
        let spec = json!({"automountServiceAccountToken": false, "volumes": [
            {"name": "implicit", "image": {"reference": "registry.local:5000/repo/image"}},
            {"name": "latest", "image": {"reference": "app:latest", "pullPolicy": ""}},
            {"name": "tagged", "image": {"reference": "app:v1"}},
            {"name": "digest", "image": {"reference": digest}},
            {"name": "explicit", "image": {"reference": "app:latest", "pullPolicy": "Never"}},
            {"name": "scratch", "emptyDir": {}},
        ]});
        let mut pod = json!({"spec": spec.clone()});
        pod_on_create(&mut pod, None, "abcde", (300, 300));
        let mut workload = json!({"spec": {"template": {"spec": spec}}});
        pod_template(&mut workload, "/spec/template");
        let policies = |volumes: &Value| volumes.as_array().unwrap().iter()
            .map(|volume| volume.pointer("/image/pullPolicy").cloned())
            .collect::<Vec<_>>();
        let expected = [Some(json!("Always")), Some(json!("Always")), Some(json!("IfNotPresent")),
            Some(json!("IfNotPresent")), Some(json!("Never")), None];
        for volumes in [&pod["spec"]["volumes"], &workload["spec"]["template"]["spec"]["volumes"]] {
            assert_eq!(policies(volumes), expected);
        }
    }

    #[test]
    fn pods_get_their_service_accounts_pull_secrets_unless_they_have_some() {
        let sa = json!({"metadata": {"name": "builder"}, "imagePullSecrets": [{"name": "ghcr"}]});
        let mut pod = json!({"spec": {"serviceAccountName": "builder", "containers": [{"name": "c", "image": "x"}]}});
        pod_on_create(&mut pod, Some(&sa), "abcde", (300, 300));
        assert_eq!(pod["spec"]["imagePullSecrets"], json!([{"name": "ghcr"}]));
        let mut own = json!({"spec": {"imagePullSecrets": [{"name": "mine"}], "containers": [{"name": "c", "image": "x"}]}});
        pod_on_create(&mut own, Some(&sa), "abcde", (300, 300));
        assert_eq!(own["spec"]["imagePullSecrets"], json!([{"name": "mine"}]));
        let mut none = json!({"spec": {"containers": [{"name": "c", "image": "x"}]}});
        pod_on_create(&mut none, None, "abcde", (300, 300));
        assert!(none["spec"].get("imagePullSecrets").is_none());
    }

    #[test]
    fn equivalent_affinity_keeps_the_merged_selector_and_a_real_edit_does_not() {
        let mut created = json!({"metadata": {"labels": {"cohort": "first", "tenant": "blue"}}, "spec": {"affinity": {"podAffinity": {
            "requiredDuringSchedulingIgnoredDuringExecution": [{
                "topologyKey": "zone",
                "labelSelector": {"matchLabels": {"app": "web"}, "matchExpressions": [
                    {"key": "track", "operator": "In", "values": ["yes"]},
                ]},
                "matchLabelKeys": ["cohort", "missing"],
                "mismatchLabelKeys": ["tenant"],
            }],
        }}}});
        pod_affinity_selectors(&mut created);
        let selector = &created["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
            [0]["labelSelector"]["matchExpressions"];
        assert_eq!(
            selector,
            &json!([
                {"key": "track", "operator": "In", "values": ["yes"]},
                {"key": "cohort", "operator": "In", "values": ["first"]},
                {"key": "tenant", "operator": "NotIn", "values": ["blue"]},
            ])
        );

        let mut again = created.clone();
        again["metadata"]["labels"]["cohort"] = json!("second");
        again["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
            [0]["labelSelector"]["matchExpressions"] = json!([
            {"key": "track", "operator": "In", "values": ["yes"]},
        ]);
        preserve_pod_affinity(&mut again, &created);
        assert_eq!(
            again["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
                [0]["labelSelector"]["matchExpressions"],
            created["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
                [0]["labelSelector"]["matchExpressions"]
        );
        assert!(!inter_pod_affinity_changed(&again, &created));

        let mut rewritten = created.clone();
        rewritten["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
            [0]["labelSelector"]["matchExpressions"][1]["values"] = json!(["second"]);
        preserve_pod_affinity(&mut rewritten, &created);
        assert_eq!(
            rewritten["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
                [0]["labelSelector"]["matchExpressions"][1]["values"],
            json!(["second"])
        );
        assert!(inter_pod_affinity_changed(&rewritten, &created));

        let mut edited = again;
        edited["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
            [0]["topologyKey"] = json!("rack");
        let stored = created.clone();
        preserve_pod_affinity(&mut edited, &stored);
        assert_eq!(
            edited["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
                [0]["topologyKey"],
            "rack"
        );
        assert!(inter_pod_affinity_changed(&edited, &stored));
    }

}
