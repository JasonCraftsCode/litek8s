//! Per-kind validation and the built-in admission plugins the conformance
//! suite relies on (LimitRanger, RuntimeClass). Errors use the field-path
//! format of the real API server (`spec.x: Invalid value: "y": reason`) so
//! clients matching on the message behave the same.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::cel::lib::{is_dns1035_label, is_dns1123_label, is_dns1123_subdomain, is_label_value, is_qualified_name, mask_trailing_dash};
use super::quantity;
use super::selector::LabelSelector;

/// Field errors for a create (`old` is `None`) or an update of `obj`.
pub fn validate(group: &str, kind: &str, obj: &Value, old: Option<&Value>) -> Vec<String> {
    let mut errs = Vec::new();
    object_meta(group, kind, obj, &mut errs);
    match (group, kind) {
        ("apps", "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet") => workload(kind, obj, &mut errs),
        ("batch", "Job") => {
            let manager = &obj["spec"]["managedBy"];
            job_manager(manager, "spec.managedBy", &mut errs);
            if old.is_some_and(|previous| &previous["spec"]["managedBy"] != manager) {
                errs.push("spec.managedBy: field is immutable".into());
            }
            let template = obj.pointer("/spec/template");
            pod_template(template, "spec.template", &mut errs);
            job_restart_policy(template, "spec.template.spec.restartPolicy", &mut errs);
        }
        ("batch", "CronJob") => {
            let zone = &obj["spec"]["timeZone"];
            if old.is_none_or(|prev| &prev["spec"]["timeZone"] != zone) && cronjob_time_zone(zone).is_none() {
                errs.push("spec.timeZone: Invalid value: expected an explicit IANA time zone".into());
            }
            job_manager(&obj["spec"]["jobTemplate"]["spec"]["managedBy"], "spec.jobTemplate.spec.managedBy", &mut errs);
            let template = obj.pointer("/spec/jobTemplate/spec/template");
            pod_template(template, "spec.jobTemplate.spec.template", &mut errs);
            job_restart_policy(template, "spec.jobTemplate.spec.template.spec.restartPolicy", &mut errs);
        }
        ("", "PodTemplate") => pod_template(obj.get("template"), "template", &mut errs),
        ("", "ReplicationController") => pod_template(obj.pointer("/spec/template"), "spec.template", &mut errs),
        ("", "Pod") => {
            pod_spec(obj.get("spec"), "spec", &mut errs);
            let volumes = obj["spec"]["volumes"].as_array().into_iter().flatten();
            let generated: std::collections::HashSet<_> = volumes.clone()
                .filter_map(|v| super::controllers::ephemeral_volume::name(obj, v)).collect();
            for (i, volume) in volumes.enumerate() {
                if volume["persistentVolumeClaim"]["claimName"].as_str().is_some_and(|n| generated.contains(n)) {
                    errs.push(format!("spec.volumes[{i}].persistentVolumeClaim.claimName: cannot reference a generated ephemeral claim"));
                }
            }
        }
        ("", "Service") => service(obj, old, &mut errs),
        (super::netpol::GROUP, "NetworkPolicy") => network_policy_port_ranges(obj, &mut errs),
        ("", "PersistentVolumeClaim") => pvc_snapshot_source(obj, old, &mut errs),
        ("storage.k8s.io", "CSIDriver") => {
            if let Err(error) = csi_token_requests(&obj["spec"]) {
                errs.push(error);
            }
        }
        ("storage.k8s.io", "VolumeAttributesClass") => volume_attributes_class(obj, old, &mut errs),
        ("node.k8s.io", "RuntimeClass") => runtime_class(obj, old, &mut errs),
        ("storagemigration.k8s.io", "StorageVersionMigration") => storage_version_migration(obj, old, &mut errs),
        ("autoscaling", "HorizontalPodAutoscaler") => errs.extend(super::controllers::hpa::api::validate(obj)),
        (super::apf::GROUP, kind) => errs.extend(super::apf::validate(kind, obj).err()),
        ("", "Endpoints") => endpoints(obj, &mut errs),
        ("discovery.k8s.io", "EndpointSlice") => endpoint_slice(obj, &mut errs),
        _ => {}
    }
    match (group, kind) {
        ("", "ConfigMap" | "Secret") => {
            for field in ["data", "binaryData", "stringData"] {
                for key in obj.get(field).and_then(Value::as_object).into_iter().flatten().map(|(k, _)| k) {
                    let ok = !key.is_empty()
                        && key.len() <= 253
                        && key != "."
                        && key != ".."
                        && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
                    if !ok {
                        errs.push(format!(
                            "{field}[{key}]: Invalid value: \"{key}\": a valid config key must consist of alphanumeric characters, '-', '_' or '.' (e.g. 'key.name',  or 'KEY_NAME',  or 'key-name', regex used for validation is '[-._a-zA-Z0-9]+')"
                        ));
                    }
                }
            }
        
            if let Some(old) = old.filter(|o| o.get("immutable") == Some(&json!(true))) {
                if obj.get("immutable") != Some(&json!(true)) {
                    errs.push("immutable: Forbidden: field is immutable when `immutable` is set".to_string());
                }
                for field in ["data", "binaryData"] {
                    let empty = json!({});
                    let a = old.get(field).filter(|v| !v.is_null()).unwrap_or(&empty);
                    let b = obj.get(field).filter(|v| !v.is_null()).unwrap_or(&empty);
                    if a != b {
                        errs.push(format!("{field}: Forbidden: field is immutable when `immutable` is set"));
                    }
                }
            }
        }
        ("admissionregistration.k8s.io", "MutatingWebhookConfiguration" | "ValidatingWebhookConfiguration") => {
            let stored = webhook_match_expressions(old.unwrap_or(&Value::Null));
            for (i, hook) in obj.get("webhooks").and_then(Value::as_array).into_iter().flatten().enumerate() {
                for (j, cond) in hook.get("matchConditions").and_then(Value::as_array).into_iter().flatten().enumerate() {
                    let expr = cond.get("expression").and_then(Value::as_str).unwrap_or_default();
                    if let Err(e) = admission_expression(expr, stored.contains(&expr), super::cel::AdmissionResult::Bool, false, None) {
                        errs.push(format!("webhooks[{i}].matchConditions[{j}].expression: Invalid value: \"{expr}\": compilation failed: {e}"));
                    }
                }
            }
        }
        ("admissionregistration.k8s.io", "ValidatingAdmissionPolicy") => {
            validate_admission_policy(obj, old, &mut errs);
        }
        (group, kind) if super::admission::mutating::policy_kind(group, kind) => {
            super::admission::mutating::validate(kind, obj, old, &mut errs);
        }
        ("scheduling.k8s.io", "PriorityClass") => {
            if let Some(old) = old {
                if old.get("value") != obj.get("value") {
                    errs.push("value: Forbidden: may not be changed in an update.".to_string());
                }
                if old.get("preemptionPolicy").is_some() && old.get("preemptionPolicy") != obj.get("preemptionPolicy") {
                    errs.push("preemptionPolicy: Invalid value: field is immutable".to_string());
                }
            }
        }
        (super::certificates::GROUP, kind) => errs.extend(super::certificates::validate(kind, obj, old)),
        ("resource.k8s.io", "DeviceClass" | "ResourceClaim" | "ResourceClaimTemplate") => {
            errs.extend(super::controllers::dra::validate_expressions(kind, obj, old));
        }
        ("", "Pod") if old.is_none() => {
            errs.extend(super::certificates::projection_errors(obj));
            for field in ["initContainers", "containers"] {
                for (i, c) in obj.pointer(&format!("/spec/{field}")).and_then(Value::as_array).into_iter().flatten().enumerate() {
                    let privileged = c.pointer("/securityContext/privileged").and_then(Value::as_bool) == Some(true);
                    for (j, m) in c.get("volumeMounts").and_then(Value::as_array).into_iter().flatten().enumerate() {
                        let mode = m.get("mountPropagation").and_then(Value::as_str).unwrap_or_default();
                        let path = format!("spec.{field}[{i}].volumeMounts[{j}].mountPropagation");
                        match mode {
                            "" | "None" | "HostToContainer" => {}
                            "Bidirectional" if privileged => {}
                            "Bidirectional" => errs.push(format!("{path}: Forbidden: Bidirectional mount propagation is available only to privileged containers")),
                            other => errs.push(format!("{path}: Unsupported value: \"{other}\": supported values: \"Bidirectional\", \"HostToContainer\", \"None\"")),
                        }
                    }
                }
            }
            for field in ["initContainers", "containers"] {
                for (i, c) in obj.pointer(&format!("/spec/{field}")).and_then(Value::as_array).into_iter().flatten().enumerate() {
                    for list in ["requests", "limits"] {
                        if let Some(resources) = c.get("resources").and_then(|r| r.get(list)).and_then(Value::as_object) {
                            for name in resources.keys() {
                                let path = format!("spec.{field}[{i}].resources.{list}[{name}]");
                                validate_container_resource_name(name, &path, &mut errs);
                            }
                        }
                    }
                    let limits = c.pointer("/resources/limits").and_then(Value::as_object);
                    for (res, req) in c.pointer("/resources/requests").and_then(Value::as_object).into_iter().flatten() {
                        let limit = limits.and_then(|l| l.get(res));
                        let (Some(r), Some(l)) = (quantity::milli_of(req), limit.and_then(quantity::milli_of)) else { continue };
                        if r > l {
                            errs.push(format!(
                                "spec.{field}[{i}].resources.requests: Invalid value: \"{}\": must be less than or equal to {res} limit of {}",
                                req.as_str().unwrap_or_default(),
                                limit.and_then(Value::as_str).unwrap_or_default()
                            ));
                        }
                    }
                }
            }
            let sysctls = obj.pointer("/spec/securityContext/sysctls").and_then(Value::as_array);
            for (i, s) in sysctls.into_iter().flatten().enumerate() {
                let name = s.get("name").and_then(Value::as_str).unwrap_or_default();
                if !valid_sysctl_name(name) {
                    errs.push(format!(
                        "spec.securityContext.sysctls[{i}].name: Invalid value: \"{name}\": must have at most 253 characters and match regex {SYSCTL_FMT}"
                    ));
                }
            }
        }
        _ => {}
    }
    errs
}

/// Validate a resource key and report whether extended-resource rules apply.
fn validate_container_resource_name(name: &str, path: &str, errs: &mut Vec<String>) -> bool {
    for message in is_qualified_name(name) {
        errs.push(format!("{path}: Invalid value: {}: {message}", quote(name)));
    }
    let extended = name.split_once('/').is_some_and(|(prefix, _)| prefix != "kubernetes.io" && !prefix.ends_with(".kubernetes.io"));
    if !name.contains('/') && !matches!(name, "cpu" | "memory" | "ephemeral-storage") && !name.starts_with("hugepages-") {
        errs.push(format!("{path}: Invalid value: {}: must be a standard resource for containers", quote(name)));
    } else if extended && (name.starts_with("requests.") || !is_qualified_name(&format!("requests.{name}")).is_empty()) {
        errs.push(format!("{path}: Invalid value: {}: does not follow the extended resource name standard", quote(name)));
    }
    extended
}

fn runtime_class_overhead(obj: &Value, errs: &mut Vec<String>) {
    let Some(fixed) = obj.pointer("/overhead/podFixed").filter(|value| !value.is_null()) else { return };
    let Some(resources) = fixed.as_object() else {
        errs.push("overhead.podFixed: Invalid value: must be a resource map".into());
        return;
    };
    let max = Value::from(i64::MAX);
    let zero = Value::from(0);
    for (name, value) in resources {
        let path = format!("overhead.podFixed[{name}]");
        let extended = validate_container_resource_name(name, &path, errs);
        let sign = quantity::cmp_exact(value, &zero);
        if !sign.is_some_and(|order| order.is_ge())
            || !quantity::cmp_exact(value, &max).is_some_and(|order| order.is_le())
        {
            errs.push(format!("{path}: Invalid value: {value}: must be a nonnegative resource quantity within range"));
        } else if extended && sign.is_some_and(|order| order.is_gt())
            && !quantity::positive_units(value).is_some_and(|units| quantity::cmp_exact(value, &Value::from(units)).is_some_and(|order| order.is_eq()))
        {
            errs.push(format!("{path}: Invalid value: {value}: must be an integer"));
        }
        if let Some(size) = name.strip_prefix("hugepages-") {
            let size = Value::String(size.to_owned());
            let bytes = quantity::positive_units(&size).filter(|bytes| quantity::cmp_exact(&size, &Value::from(*bytes)).is_some_and(|order| order.is_eq()));
            if let Some(bytes) = bytes {
                let page_nanos = i128::from(bytes) * 1_000_000_000;
                if quantity::nonnegative_nano_value(value).is_some_and(|nanos| nanos % page_nanos != 0) {
                    errs.push(format!("{path}: Invalid value: {value}: must be a multiple of the huge page size"));
                }
            } else {
                errs.push(format!("{path}: Invalid value: {size}: invalid huge page size"));
            }
        }
    }
}

/// Also check stored drivers before issuance. Older servers could persist
/// malformed requests, including a non-boolean secrets-only setting.
pub(super) fn csi_token_requests(spec: &Value) -> Result<BTreeMap<&str, i64>, String> {
    let mut requests = BTreeMap::new();
    if !spec["tokenRequests"].is_null() {
        let list = spec["tokenRequests"].as_array().ok_or("spec.tokenRequests: expected an array")?;
        for (i, request) in list.iter().enumerate() {
            let path = format!("spec.tokenRequests[{i}]");
            if !request.is_object() {
                return Err(format!("{path}: expected an object"));
            }
            let audience = match request.get("audience") {
                None => "",
                Some(a) => a.as_str().ok_or_else(|| format!("{path}.audience: expected a string"))?,
            };
            let seconds = match &request["expirationSeconds"] {
                Value::Null => 3600,
                n => n.as_i64().filter(|s| (600..=1_i64 << 32).contains(s))
                    .ok_or_else(|| format!("{path}.expirationSeconds: expected 600 to 4294967296 seconds"))?,
            };
            if requests.insert(audience, seconds).is_some() {
                return Err(format!("{path}.audience: Duplicate value: {}", quote(audience)));
            }
        }
    }
    let secrets = &spec["serviceAccountTokenInSecrets"];
    if !secrets.is_null() && (!secrets.is_boolean() || requests.is_empty()) {
        return Err("spec.serviceAccountTokenInSecrets: requires a boolean and non-empty tokenRequests".into());
    }
    Ok(requests)
}

fn volume_attributes_class(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    let driver = obj.get("driverName").and_then(Value::as_str).unwrap_or_default();
    if driver.is_empty() {
        errs.push("driverName: Required value".into());
    } else if !is_qualified_name(&driver.to_lowercase()).is_empty() {
        errs.push(format!("driverName: Invalid value: {}: must be a qualified name", quote(driver)));
    }
    match obj.get("parameters").and_then(Value::as_object) {
        Some(parameters) if parameters.len() > 512 => {
            errs.push("parameters: Too long: must have at most 512 entries".into());
        }
        Some(parameters) if !parameters.is_empty() => {
            let mut size = 0;
            for (key, value) in parameters {
                if key.is_empty() {
                    errs.push("parameters: Invalid value: \"\": field can not be empty".into());
                }
                if let Some(value) = value.as_str() {
                    size += key.len() + value.len();
                } else {
                    errs.push(format!("parameters[{key}]: Invalid value: must be a string"));
                }
            }
            if size > 256 * 1024 {
                errs.push("parameters: Too long: keys and values must total at most 262144 bytes".into());
            }
        }
        _ => errs.push("parameters: Required value: must contain at least one key/value pair".into()),
    }
    if let Some(old) = old {
        for field in ["driverName", "parameters"] {
            if old.get(field) != obj.get(field) {
                errs.push(format!("{field}: Forbidden: updates to {field} are forbidden"));
            }
        }
    }
}

fn storage_version_migration(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    let group = crate::kube::controllers::util::s(obj, "/spec/resource/group");
    let resource = crate::kube::controllers::util::s(obj, "/spec/resource/resource");
    if !group.is_empty() && !is_dns1123_subdomain(group).is_empty() {
        errs.push(format!("spec.resource.group: Invalid value: {}: must be a DNS subdomain", quote(group)));
    }
    if resource.is_empty() {
        errs.push("spec.resource.resource: Required value: resource is required to be set".into());
    } else if !is_dns1035_label(resource).is_empty() {
        errs.push(format!("spec.resource.resource: Invalid value: {}: must be a DNS-1035 label", quote(resource)));
    }
    if let Some(old) = old {
        let old_group = crate::kube::controllers::util::s(old, "/spec/resource/group");
        let old_resource = crate::kube::controllers::util::s(old, "/spec/resource/resource");
        if (group, resource) != (old_group, old_resource) {
            errs.push("spec: Invalid value: field is immutable".into());
        }
    }
}

pub(super) fn storage_version_migration_status(obj: &Value, old: &Value) -> Vec<String> {
    use crate::kube::controllers::util::{condition, s};

    let mut errs = Vec::new();
    let rv = s(obj, "/status/resourceVersion");
    if !rv.is_empty() && (rv.starts_with('0') || !rv.bytes().all(|byte| byte.is_ascii_digit())) {
        errs.push("status.resourceVersion: Invalid value: must be a positive integer without leading zeros".into());
    }
    let previous = s(old, "/status/resourceVersion");
    if !previous.is_empty() && rv != previous {
        errs.push("status.resourceVersion: Invalid value: field is immutable".into());
    }

    let mut types = std::collections::HashSet::new();
    for (index, value) in obj.pointer("/status/conditions").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let path = format!("status.conditions[{index}]");
        let kind = s(value, "/type");
        if !is_qualified_name(kind).is_empty() {
            errs.push(format!("{path}.type: Invalid value: must be a qualified name"));
        } else if !types.insert(kind) {
            errs.push(format!("{path}: Duplicate value: {}", quote(kind)));
        }
        if !matches!(s(value, "/status"), "True" | "False" | "Unknown") {
            errs.push(format!("{path}.status: Invalid value: must be True, False, or Unknown"));
        }
        if value.get("observedGeneration").and_then(Value::as_i64).is_some_and(|generation| generation < 0) {
            errs.push(format!("{path}.observedGeneration: Invalid value: must be nonnegative"));
        }
        // Go's zero time is 0001-01-01T00:00:00Z.
        const ZERO_TIME_SECONDS: i64 = -62_135_596_800;
        if chrono::DateTime::parse_from_rfc3339(s(value, "/lastTransitionTime")).ok()
            .is_none_or(|time| time.timestamp() == ZERO_TIME_SECONDS && time.timestamp_subsec_nanos() == 0)
        {
            errs.push(format!("{path}.lastTransitionTime: Required value: must be a nonzero timestamp"));
        }
        let reason = s(value, "/reason").as_bytes();
        if reason.len() > 1024
            || !reason.first().is_some_and(u8::is_ascii_alphabetic)
            || !reason.last().is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            || !reason.iter().all(|byte| byte.is_ascii_alphanumeric() || b"_,:".contains(byte))
        {
            errs.push(format!("{path}.reason: Invalid value: must be a valid condition reason up to 1024 bytes"));
        }
        if s(value, "/message").len() > 32 * 1024 {
            errs.push(format!("{path}.message: Too long: must have at most 32768 bytes"));
        }
    }

    let has_condition = |object, kind| condition(object, kind).is_some_and(|value| value["status"] == "True");
    if has_condition(obj, "Succeeded") && has_condition(obj, "Failed") {
        errs.push("status.conditions: Invalid value: both success and failed conditions cannot be true".into());
    }
    for kind in ["Succeeded", "Failed"] {
        if has_condition(old, kind) && !has_condition(obj, kind) {
            errs.push(format!("status.conditions: Invalid value: {kind} cannot be set to false once it is true"));
        }
    }
    errs
}

fn pvc_snapshot_source(claim: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    let snapshot = super::defaults::snapshot_source(claim);
    if let Some(snapshot) = snapshot {
        let source = &claim["spec"]["dataSource"];
        let reference = &claim["spec"]["dataSourceRef"];
        if reference.get("namespace").is_some_and(|ns| !ns.is_null() && ns.as_str() != Some("")) {
            errs.push("spec.dataSourceRef.namespace: Forbidden: cross-namespace snapshot restore is unsupported".into());
        } else if ["apiGroup", "kind", "name"].iter().any(|key| source.get(key) != reference.get(key)) {
            errs.push("spec.dataSource: Invalid value: must match dataSourceRef".into());
        }
        if snapshot["name"].as_str().is_none_or(|name| !is_dns1123_subdomain(name).is_empty()) {
            errs.push("spec.dataSource: Invalid value: a VolumeSnapshot name must be a DNS subdomain".into());
        }
    }
    if let Some(old) = old && super::defaults::snapshot_source_identity(old) != super::defaults::snapshot_source_identity(claim) {
        errs.push("spec.dataSource: Forbidden: snapshot source is immutable after creation".into());
    }
}

/// A value as Go's `%q` prints it in a field error.
fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// A `map[string]string` as Go's `%#v` prints it (sorted keys).
fn go_map(map: Option<&Value>) -> String {
    let Some(map) = map.and_then(Value::as_object) else { return "map[string]string(nil)".into() };
    let mut pairs: Vec<(&String, &Value)> = map.iter().collect();
    pairs.sort_by_key(|(k, _)| *k);
    let body: Vec<String> = pairs.iter().map(|(k, v)| format!("{}:{}", quote(k), quote(v.as_str().unwrap_or_default()))).collect();
    format!("map[string]string{{{}}}", body.join(", "))
}

/// The name rule `ValidateObjectMeta` applies per kind. Kinds whose names
/// only have to be path segments (RBAC, HPA) or have a
/// format of their own (CRDs, APIServices, IPAddresses, ...) are left to
/// the path-segment check in `prepare_create`.
fn name_rule(group: &str, kind: &str) -> Option<fn(&str) -> Vec<String>> {
    Some(match (group, kind) {
        // RelaxedServiceNameValidation is GA and always on in Kubernetes 1.37.
        ("", "Namespace" | "Service") => is_dns1123_label,
        ("rbac.authorization.k8s.io" | "apiextensions.k8s.io" | "apiregistration.k8s.io", _)
        | ("certificates.k8s.io" | "authentication.k8s.io" | "authorization.k8s.io", _)
        | ("autoscaling", "HorizontalPodAutoscaler")
        | ("networking.k8s.io", "IPAddress" | "ServiceCIDR") => return None,
        _ => is_dns1123_subdomain,
    })
}

fn webhook_match_expressions(obj: &Value) -> Vec<&str> {
    obj.get("webhooks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|hook| hook.get("matchConditions").and_then(Value::as_array).into_iter().flatten())
        .filter_map(|cond| cond.get("expression").and_then(Value::as_str))
        .collect()
}

fn policy_strings<'a>(obj: &'a Value, pointer: &str, field: &str) -> Vec<&'a str> {
    obj.pointer(pointer)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get(field).and_then(Value::as_str).filter(|text| !text.is_empty()))
        .collect()
}

/// New admission expressions use the 1.32 compatibility environment, which
/// has no SemVer library. An expression whose text is already stored keeps
/// SemVer version 1. Rule text and message text are separate identities.
fn admission_expression(expr: &str, stored: bool, result: super::cel::AdmissionResult, params: bool, variables: Option<&BTreeMap<String, super::cel::check::Ty>>) -> Result<super::cel::check::Ty, String> {
    let semver = if stored { super::cel::check::SemverLib::Normalize } else { super::cel::check::SemverLib::Absent };
    let env = super::cel::AdmissionEnv { params, variables };
    super::cel::compile_admission(expr, semver, result, env).map(|(_, ty)| ty)
}

fn validate_admission_policy(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    use super::cel::AdmissionResult;
    let old = old.unwrap_or(&Value::Null);
    let validations = policy_strings(old, "/spec/validations", "expression");
    let messages = policy_strings(old, "/spec/validations", "messageExpression");
    let conditions = policy_strings(old, "/spec/matchConditions", "expression");
    let variables = policy_strings(old, "/spec/variables", "expression");
    let params = obj.pointer("/spec/paramKind").is_some_and(Value::is_object);
    let mut check = |path: String, expr: &str, stored: bool, result: AdmissionResult, vars: Option<&BTreeMap<String, super::cel::check::Ty>>| {
        match admission_expression(expr, stored, result, params, vars) {
            Ok(ty) => ty,
            Err(e) => {
                errs.push(format!("{path}: Invalid value: \"{expr}\": compilation failed: {e}"));
                super::cel::check::Ty::Dyn
            }
        }
    };
    let mut declared = BTreeMap::new();
    for (i, item) in obj.pointer("/spec/variables").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let expr = item.get("expression").and_then(Value::as_str).unwrap_or_default();
        let ty = check(format!("spec.variables[{i}].expression"), expr, variables.contains(&expr), AdmissionResult::Any, Some(&declared));
        if let Some(name) = item.get("name").and_then(Value::as_str) {
            declared.insert(name.to_string(), ty);
        }
    }
    for (i, item) in obj.pointer("/spec/validations").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let expr = item.get("expression").and_then(Value::as_str).unwrap_or_default();
        check(format!("spec.validations[{i}].expression"), expr, validations.contains(&expr), AdmissionResult::Bool, Some(&declared));
        if let Some(message) = item.get("messageExpression").and_then(Value::as_str).filter(|text| !text.is_empty()) {
            check(format!("spec.validations[{i}].messageExpression"), message, messages.contains(&message), AdmissionResult::String, Some(&declared));
        }
    }
    for (i, item) in obj.pointer("/spec/matchConditions").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let expr = item.get("expression").and_then(Value::as_str).unwrap_or_default();
        check(format!("spec.matchConditions[{i}].expression"), expr, conditions.contains(&expr), AdmissionResult::Bool, None);
    }
}

/// Validate the name and generateName by the kind's rule, plus labels and annotations.
pub(super) fn object_meta(group: &str, kind: &str, obj: &Value, errs: &mut Vec<String>) {
    let meta = obj.get("metadata");
    let field = |f: &str| meta.and_then(|m| m.get(f));
    if let Some(rule) = name_rule(group, kind) {
        if let Some(generate) = field("generateName").and_then(Value::as_str).filter(|g| !g.is_empty()) {
            for msg in rule(&mask_trailing_dash(generate)) {
                errs.push(format!("metadata.generateName: Invalid value: {}: {msg}", quote(generate)));
            }
        }
        if let Some(name) = field("name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
            for msg in rule(name) {
                errs.push(format!("metadata.name: Invalid value: {}: {msg}", quote(name)));
            }
        }
    }
    labels(field("labels"), "metadata.labels", errs);
    annotations(field("annotations"), "metadata.annotations", errs);
}

fn labels(labels: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    for (key, value) in labels.and_then(Value::as_object).into_iter().flatten() {
        for msg in is_qualified_name(key) {
            errs.push(format!("{path}: Invalid value: {}: {msg}", quote(key)));
        }
        let value = value.as_str().unwrap_or_default();
        for msg in is_label_value(value) {
            errs.push(format!("{path}: Invalid value: {}: {msg}", quote(value)));
        }
    }
}

fn runtime_class(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    let handler = obj["handler"].as_str().unwrap_or_default();
    if handler.is_empty() {
        errs.push("handler: Required value".into());
    } else {
        for message in is_dns1123_label(handler) {
            errs.push(format!("handler: Invalid value: {}: {message}", quote(handler)));
        }
    }
    if old.is_some_and(|old| old["handler"] != obj["handler"]) {
        errs.push(format!("handler: Invalid value: {}: field is immutable", quote(handler)));
    }

    labels(obj.pointer("/scheduling/nodeSelector"), "scheduling.nodeSelector", errs);
    runtime_class_tolerations(obj, errs);
    runtime_class_overhead(obj, errs);
    super::microvm_shared::validate_class(obj, old, errs);
}

fn runtime_class_tolerations(obj: &Value, errs: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    for (index, toleration) in obj.pointer("/scheduling/tolerations").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let path = format!("scheduling.tolerations[{index}]");
        let text = |field| toleration[field].as_str().unwrap_or_default();
        let (key, operator, value, effect) = (text("key"), text("operator"), text("value"), text("effect"));
        if !key.is_empty() {
            for message in is_qualified_name(key) {
                errs.push(format!("{path}.key: Invalid value: {}: {message}", quote(key)));
            }
        } else if operator != "Exists" {
            errs.push(format!("{path}.operator: Invalid value: {}: must be Exists when key is empty", quote(operator)));
        }
        match operator {
            "" | "Equal" => {
                for message in is_label_value(value) {
                    errs.push(format!("{path}.value: Invalid value: {}: {message}", quote(value)));
                }
            }
            "Exists" if !value.is_empty() => errs.push(format!("{path}.value: Invalid value: {}: must be empty for Exists", quote(value))),
            "Exists" => {}
            _ => errs.push(format!("{path}.operator: Invalid value: {}: must be Equal or Exists", quote(operator))),
        }
        if !matches!(effect, "" | "NoSchedule" | "PreferNoSchedule" | "NoExecute") {
            errs.push(format!("{path}.effect: Invalid value: {}: unknown taint effect", quote(effect)));
        } else if effect != "NoExecute" && !toleration["tolerationSeconds"].is_null() {
            errs.push(format!("{path}.effect: Invalid value: {}: must be NoExecute when tolerationSeconds is set", quote(effect)));
        }
        let seconds = &toleration["tolerationSeconds"];
        if !seconds.is_null() && seconds.as_i64().is_none() {
            errs.push(format!("{path}.tolerationSeconds: Invalid value: {seconds}: must be a signed integer"));
        }
        let operator = if operator.is_empty() { "Equal" } else { operator };
        if !seen.insert((key, operator, value, effect)) {
            errs.push(format!("{path}: Duplicate value: {toleration}"));
        }
    }
}

const TOTAL_ANNOTATION_SIZE: usize = 256 * 1024;

fn annotations(annotations: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    let mut total = 0;
    for (key, value) in annotations.and_then(Value::as_object).into_iter().flatten() {
        for msg in is_qualified_name(&key.to_lowercase()) {
            errs.push(format!("{path}: Invalid value: {}: {msg}", quote(key)));
        }
        total += key.len() + value.as_str().map_or(0, str::len);
    }
    if total > TOTAL_ANNOTATION_SIZE {
        errs.push(format!("{path}: Too long: may not be more than {TOTAL_ANNOTATION_SIZE} bytes"));
    }
}

/// Deployment, ReplicaSet, StatefulSet and DaemonSet: a selector that is
/// set, not empty and matches the template's labels, then the template,
/// whose pods must restart Always.
fn workload(kind: &str, obj: &Value, errs: &mut Vec<String>) {
    let selector = obj.pointer("/spec/selector").filter(|s| !s.is_null());
    let template = obj.pointer("/spec/template");
    let template_labels = template.and_then(|t| t.pointer("/metadata/labels"));
    let empty = selector.is_some_and(|s| {
        let len = |f: &str| s.get(f).and_then(Value::as_object).map_or(0, |m| m.len())
            + s.get(f).and_then(Value::as_array).map_or(0, Vec::len);
        len("matchLabels") + len("matchExpressions") == 0
    });
    let empty_err = || {
        // ReplicaSet's message names deployments, as upstream's does.
        let owner = if kind == "ReplicaSet" { "deployment".to_string() } else { kind.to_lowercase() };
        format!("spec.selector: Invalid value: {}: empty selector is invalid for {owner}", go_label_selector(selector))
    };
    // A missing selector selects nothing, an empty one everything.
    let mismatch = match selector {
        None => true,
        Some(s) => LabelSelector::from_object(Some(s)).is_some_and(|sel| {
            !sel.is_empty() && !sel.matches(&json!({"metadata": {"labels": template_labels}}))
        }),
    };
    let mismatch_err = || format!("spec.template.metadata.labels: Invalid value: {}: `selector` does not match template `labels`", go_map(template_labels));
    if kind == "DaemonSet" {
        if mismatch {
            errs.push(mismatch_err());
        }
        if empty {
            errs.push(empty_err());
        }
    } else {
        if selector.is_none() {
            errs.push("spec.selector: Required value".to_string());
        } else if empty {
            errs.push(empty_err());
        }
        if mismatch {
            errs.push(mismatch_err());
        }
    }
    pod_template(template, "spec.template", errs);
    let policy = template.and_then(|t| t.pointer("/spec/restartPolicy")).and_then(Value::as_str).unwrap_or_default();
    if policy != "Always" {
        errs.push(format!("spec.template.spec.restartPolicy: Unsupported value: {}: supported values: \"Always\"", quote(policy)));
    }
}

/// A `*metav1.LabelSelector` as Go's `%#v` prints it.
fn go_label_selector(selector: Option<&Value>) -> String {
    let labels = selector.and_then(|s| s.get("matchLabels")).filter(|m| !m.is_null());
    let exprs = match selector.and_then(|s| s.get("matchExpressions")).and_then(Value::as_array) {
        Some(_) => "[]v1.LabelSelectorRequirement{}",
        None => "[]v1.LabelSelectorRequirement(nil)",
    };
    format!("v1.LabelSelector{{MatchLabels:{}, MatchExpressions:{exprs}}}", go_map(labels))
}

pub(crate) fn cronjob_time_zone(zone: &Value) -> Option<chrono_tz::Tz> {
    if zone.is_null() {
        return Some(chrono_tz::UTC);
    }
    // Use the same IANA database on minimal guests without host zoneinfo.
    zone.as_str()?.parse().ok()
}

fn job_manager(value: &Value, field: &str, errs: &mut Vec<String>) {
    if value.is_null() {
        return;
    }
    let name = value.as_str().unwrap_or_default();
    let valid = name.split_once('/').is_some_and(|(domain, path)| {
        is_dns1123_subdomain(domain).is_empty()
            && !path.is_empty()
            && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-._~%!$&'()*+,;=:".contains(&b))
    });
    if !valid || name.len() > 63 {
        errs.push(format!("{field}: expected a domain-prefixed path of at most 63 characters"));
    }
}

fn job_restart_policy(template: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    let policy = template.and_then(|t| t.pointer("/spec/restartPolicy")).and_then(Value::as_str).unwrap_or_default();
    if policy.is_empty() {
        errs.push(format!("{path}: Required value: valid values: \"OnFailure\", \"Never\""));
    } else if policy != "OnFailure" && policy != "Never" {
        errs.push(format!("{path}: Unsupported value: {}: supported values: \"OnFailure\", \"Never\"", quote(policy)));
    }
}

/// `ValidatePodTemplateSpec`: the template's labels and annotations, then
/// its pod spec.
fn pod_template(template: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    let meta = template.and_then(|t| t.get("metadata"));
    labels(meta.and_then(|m| m.get("labels")), &format!("{path}.metadata.labels"), errs);
    annotations(meta.and_then(|m| m.get("annotations")), &format!("{path}.metadata.annotations"), errs);
    pod_spec(template.and_then(|t| t.get("spec")), &format!("{path}.spec"), errs);
    affinity_preference_weights(template.and_then(|t| t.get("spec")), &format!("{path}.spec"), errs);
}

pub(super) fn ephemeral_template(volume: &Value) -> Result<(), &'static str> {
    if !is_dns1123_label(volume["name"].as_str().unwrap_or_default()).is_empty() {
        return Err("invalid volume name");
    }
    if volume.as_object().is_some_and(|v| v.iter().any(|(k, v)| k != "name" && k != "ephemeral" && !v.is_null())) {
        return Err("may not specify more than one volume source");
    }
    let template = &volume["ephemeral"]["volumeClaimTemplate"];
    if !template["spec"].is_object() {
        return Err("volumeClaimTemplate.spec is required");
    }
    if template["metadata"].as_object().is_some_and(|m| m.iter().any(|(k,v)| !matches!(k.as_str(), "labels" | "annotations") && !v.is_null())) {
        return Err("only labels and annotations are allowed in volumeClaimTemplate.metadata");
    }
    let spec = &template["spec"];
    if spec["accessModes"].as_array().is_none_or(Vec::is_empty)
        || quantity::positive_units(&spec["resources"]["requests"]["storage"]).is_none()
    {
        return Err("volumeClaimTemplate requires access modes and a positive storage request");
    }
    Ok(())
}

/// Kubernetes defaults a volume with no source to emptyDir.
pub(super) fn is_empty_dir_volume(volume: &Value) -> bool {
    volume.as_object().is_some_and(|fields| fields.iter().all(|(field, value)| {
        field == "name" || value.is_null() || (field == "emptyDir" && value.is_object())
    }))
}

fn file_key_ref(env: &Value, path: &str, volumes: &BTreeMap<&str, &Value>, errs: &mut Vec<String>) {
    let source = &env["valueFrom"];
    let selector = &source["fileKeyRef"];
    let field = format!("{path}.fileKeyRef");
    let key = selector["key"].as_str().unwrap_or_default();
    let name = selector["volumeName"].as_str().unwrap_or_default();
    let file = selector["path"].as_str().unwrap_or_default();
    if key.is_empty() {
        errs.push(format!("{field}.key: Required value"));
    } else if !key.bytes().all(|b| (b' '..=b'~').contains(&b) && b != b'=') {
        errs.push(format!("{field}.key: Invalid value: {}: a valid environment variable name must consist only of printable ASCII characters other than '='", quote(key)));
    }
    if name.is_empty() {
        errs.push(format!("{field}.volumeName: Required value"));
    } else {
        for msg in is_dns1123_label(name) {
            errs.push(format!("{field}.volumeName: Invalid value: {}: {msg}", quote(name)));
        }
    }
    if file.is_empty() {
        errs.push(format!("{field}.path: Required value"));
    } else if file.split('/').any(|part| part == "..") {
        errs.push(format!("{field}.path: Invalid value: {}: must not contain '..'", quote(file)));
    }
    if env["value"].as_str().is_some_and(|value| !value.is_empty()) {
        errs.push(format!("{path}: Invalid value: \"\": may not be specified when `value` is not empty"));
    } else if ["fieldRef", "resourceFieldRef", "configMapKeyRef", "secretKeyRef"].iter().any(|key| !source[*key].is_null()) {
        errs.push(format!("{path}: Invalid value: \"\": may not have more than one field specified at a time"));
    }
    match volumes.get(name) {
        None => errs.push(format!("{field}.volumeName: Not found: {}", quote(name))),
        Some(volume) if !is_empty_dir_volume(volume) => errs.push(format!(
            "{field}.volumeName: Invalid value: {}: referenced volume must be of type emptyDir", quote(name)
        )),
        _ => {}
    }
}

/// The parts of `ValidatePodSpec` clients run into most: containers (at
/// least one, unique valid names, an image, valid ports) and the restart
/// policy.
fn pod_spec(spec: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    if let Some(spec) = spec
        && let Some(value) = spec.get("hostnameOverride").filter(|v| !v.is_null())
    {
        for field in ["setHostnameAsFQDN", "hostNetwork"] {
            if spec[field] == true {
                errs.push(format!("{path}.hostnameOverride: Forbidden: may not be specified when {field} is true"));
            }
        }
        if let Some(host) = value.as_str() {
            if host.len() > 64 {
                errs.push(format!("{path}.hostnameOverride: Too long: may not be more than 64 bytes"));
            }
            for msg in is_dns1123_subdomain(host) {
                errs.push(format!("{path}.hostnameOverride: Invalid value: {}: {msg}", quote(host)));
            }
        } else {
            errs.push(format!("{path}.hostnameOverride: Invalid value: expected a string"));
        }
    }
    let list = |f: &str| spec.and_then(|s| s.get(f)).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut names = std::collections::HashSet::new();
    let containers = list("containers");
    if containers.is_empty() {
        errs.push(format!("{path}.containers: Required value"));
    }
    for (field, list) in [("containers", containers), ("initContainers", list("initContainers"))] {
        for (i, c) in list.iter().enumerate() {
            let path = format!("{path}.{field}[{i}]");
            let name = c.get("name").and_then(Value::as_str).unwrap_or_default();
            if name.is_empty() {
                errs.push(format!("{path}.name: Required value"));
            } else {
                for msg in is_dns1123_label(name) {
                    errs.push(format!("{path}.name: Invalid value: {}: {msg}", quote(name)));
                }
            }
            if c.get("image").and_then(Value::as_str).unwrap_or_default().is_empty() {
                errs.push(format!("{path}.image: Required value"));
            }
            container_ports(c.get("ports"), &format!("{path}.ports"), errs);
            if !names.insert(name) {
                errs.push(format!("{path}.name: Duplicate value: {}", quote(name)));
            }
        }
    }
    let volumes = std::cell::LazyCell::new(|| list("volumes").iter()
        .filter_map(|v| Some((v["name"].as_str()?, v))).collect::<BTreeMap<_, _>>());
    for field in ["initContainers", "containers", "ephemeralContainers"] {
        for (i, c) in list(field).iter().enumerate() {
            for (j, env) in c["env"].as_array().into_iter().flatten().enumerate() {
                if !env["valueFrom"]["fileKeyRef"].is_null() {
                    file_key_ref(env, &format!("{path}.{field}[{i}].env[{j}].valueFrom"), &volumes, errs);
                }
            }
        }
    }
    for (i, volume) in list("volumes").iter().enumerate() {
        if !volume["ephemeral"].is_null() {
            let field = format!("{path}.volumes[{i}].ephemeral");
            if let Err(message) = ephemeral_template(volume) {
                errs.push(format!("{field}: {message}"));
            }
            let meta = &volume["ephemeral"]["volumeClaimTemplate"]["metadata"];
            labels(meta.get("labels"), &format!("{field}.volumeClaimTemplate.metadata.labels"), errs);
            annotations(meta.get("annotations"), &format!("{field}.volumeClaimTemplate.metadata.annotations"), errs);
        }
        let Some(csi) = volume.get("csi").filter(|source| !source.is_null()) else { continue };
        let field = format!("{path}.volumes[{i}].csi.driver");
        let driver = csi.get("driver").and_then(Value::as_str).unwrap_or_default();
        if driver.is_empty() {
            errs.push(format!("{field}: Required value"));
            continue;
        }
        if driver.len() > 63 {
            errs.push(format!("{field}: Too long: may not be more than 63 bytes"));
        }
        for msg in is_dns1123_subdomain(&kubernetes_driver_lower(driver)) {
            errs.push(format!("{field}: Invalid value: {}: {msg}", quote(driver)));
        }
    }
    match spec.and_then(|s| s.get("restartPolicy")).and_then(Value::as_str) {
        // Unset or empty is defaulted, or left to the Job's own check.
        None | Some("" | "Always" | "OnFailure" | "Never") => {}
        Some(other) => errs.push(format!(
            "{path}.restartPolicy: Unsupported value: {}: supported values: \"Always\", \"OnFailure\", \"Never\"",
            quote(other)
        )),
    }
}

/// `strings.ToLower` for CSI driver names. Rust's `to_lowercase` expands
/// U+0130 (`İ`) into `i` plus a combining dot, so `İ.example` fails the
/// DNS check. Go's simple lowercase of that character is ASCII `i`, which
/// Kubernetes accepts. No other full-case expansion changes whether a
/// name matches DNS1123.
fn kubernetes_driver_lower(driver: &str) -> String {
    let mut lowered = String::with_capacity(driver.len());
    for ch in driver.chars() {
        if ch == '\u{0130}' {
            lowered.push('i');
        } else {
            lowered.extend(ch.to_lowercase());
        }
    }
    lowered
}

fn port_number(port: i64, path: &str, errs: &mut Vec<String>) {
    if !(1..=65535).contains(&port) {
        errs.push(format!("{path}: Invalid value: {port}: must be between 1 and 65535, inclusive"));
    }
}

/// `IsValidPortName`.
fn port_name(name: &str) -> Vec<String> {
    let mut errs = Vec::new();
    if name.len() > 15 {
        errs.push("must be no more than 15 characters".to_string());
    }
    if !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
        errs.push("must contain only alpha-numeric characters (a-z, 0-9), and hyphens (-)".to_string());
    } else if !name.bytes().any(|c| c.is_ascii_lowercase()) {
        errs.push("must contain at least one letter (a-z)".to_string());
    } else if name.contains("--") {
        errs.push("must not contain consecutive hyphens (-)".to_string());
    } else if name.starts_with('-') || name.ends_with('-') {
        errs.push("must not begin or end with a hyphen (-)".to_string());
    }
    errs
}

fn protocol(port: &Value, path: &str, errs: &mut Vec<String>) {
    match port.get("protocol").and_then(Value::as_str).unwrap_or_default() {
        "TCP" | "UDP" | "SCTP" => {}
        "" => errs.push(format!("{path}.protocol: Required value")),
        other => errs.push(format!(
            "{path}.protocol: Unsupported value: {}: supported values: \"SCTP\", \"TCP\", \"UDP\"",
            quote(other)
        )),
    }
}

fn container_ports(ports: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    let mut names = std::collections::HashSet::new();
    for (i, p) in ports.and_then(Value::as_array).into_iter().flatten().enumerate() {
        let path = format!("{path}[{i}]");
        if let Some(name) = p.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
            let msgs = port_name(name);
            if !msgs.is_empty() {
                errs.extend(msgs.iter().map(|msg| format!("{path}.name: Invalid value: {}: {msg}", quote(name))));
            } else if !names.insert(name) {
                errs.push(format!("{path}.name: Duplicate value: {}", quote(name)));
            }
        }
        match p.get("containerPort").and_then(Value::as_i64).unwrap_or(0) {
            0 => errs.push(format!("{path}.containerPort: Required value")),
            port => port_number(port, &format!("{path}.containerPort"), errs),
        }
        if let Some(host) = p.get("hostPort").and_then(Value::as_i64).filter(|&h| h != 0) {
            port_number(host, &format!("{path}.hostPort"), errs);
        }
        protocol(p, &path, errs);
    }
}

const POD_SPEC_IMMUTABLE: &str = "pod updates may not change fields other than \
    `spec.containers[*].image`,`spec.initContainers[*].image`,`spec.activeDeadlineSeconds`,\
    `spec.tolerations` (only additions to existing tolerations),\
    `spec.terminationGracePeriodSeconds` (allow it to be set to 1 if it was previously negative),\
    `spec.schedulingGates` (only deletions of existing scheduling gates),\
    `spec.nodeSelector` (only additions, and only while the pod has scheduling gates),\
    `spec.affinity.nodeAffinity` (only while the pod has scheduling gates)";

/// Preferred inter-pod affinity weights are a JSON integer in `1..=100`,
/// the same int32 the apiserver admits. Floats such as `50.0`, strings,
/// and values outside int32 are malformed even when the magnitude would
/// have fallen in range.
pub(crate) fn preferred_affinity_weight(weight: Option<&Value>) -> Option<i32> {
    let value = i32::try_from(weight?.as_i64()?).ok()?;
    (1..=100).contains(&value).then_some(value)
}

/// Affinity errors for the effective Pod, after mutating
/// admission. `old` is `None` on create.
pub(crate) fn pod_affinity_errors(obj: &Value, old: Option<&Value>) -> Vec<String> {
    let mut errs = Vec::new();
    affinity_preference_weights(obj.get("spec"), "spec", &mut errs);
    if let Some(affinity) = obj.pointer("/spec/affinity").filter(|value| !value.is_null()) {
        if !affinity.is_object() {
            errs.push("spec.affinity: Invalid value: must be an object".into());
        }
        for field in ["podAffinity", "podAntiAffinity"] {
            let Some(rules) = affinity.get(field).filter(|value| !value.is_null()) else { continue };
            let rules_path = format!("spec.affinity.{field}");
            if !rules.is_object() {
                errs.push(format!("{rules_path}: Invalid value: must be an object"));
                continue;
            }
            for (preference, weighted) in [
                ("requiredDuringSchedulingIgnoredDuringExecution", false),
                ("preferredDuringSchedulingIgnoredDuringExecution", true),
            ] {
                for (index, term) in affinity_list(rules, preference, &rules_path, &mut errs).iter().enumerate() {
                    let path = format!("{rules_path}.{preference}[{index}]");
                    if weighted {
                        validate_affinity_term(term.get("podAffinityTerm"), &format!("{path}.podAffinityTerm"), &mut errs);
                    } else {
                        validate_affinity_term(Some(term), &path, &mut errs);
                    }
                }
            }
        }
    }
    if let Some(old) = old && super::defaults::inter_pod_affinity_changed(obj, old) {
        errs.push(format!("spec: Forbidden: {POD_SPEC_IMMUTABLE}"));
    }
    errs
}

fn affinity_list<'a>(parent: &'a Value, field: &str, path: &str, errs: &mut Vec<String>) -> &'a [Value] {
    match parent.get(field) {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(_) => {
            errs.push(format!("{path}.{field}: Invalid value: must be an array"));
            &[]
        }
    }
}

fn validate_affinity_term(term: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    let topology = term.and_then(|term| term.get("topologyKey")).and_then(Value::as_str).unwrap_or_default();
    if topology.is_empty() {
        errs.push(format!("{path}.topologyKey: Required value: can not be empty"));
    }
    for msg in is_qualified_name(topology) {
        errs.push(format!("{path}.topologyKey: Invalid value: {}: {msg}", quote(topology)));
    }
    let Some(term) = term else { return };
    for namespace in affinity_list(term, "namespaces", path, errs) {
        let namespace = namespace.as_str().unwrap_or_default();
        for msg in is_dns1123_label(namespace) {
            errs.push(format!("{path}.namespace: Invalid value: {}: {msg}", quote(namespace)));
        }
    }
    for field in ["labelSelector", "namespaceSelector"] {
        if let Some(selector) = term.get(field).filter(|selector| !selector.is_null()) {
            validate_label_selector(selector, &format!("{path}.{field}"), errs);
        }
    }
    validate_affinity_label_keys(term, path, errs);
}

fn validate_affinity_label_keys(term: &Value, path: &str, errs: &mut Vec<String>) {
    let selector = term.get("labelSelector").filter(|selector| !selector.is_null());
    let matches = affinity_list(term, "matchLabelKeys", path, errs);
    let mismatches = affinity_list(term, "mismatchLabelKeys", path, errs);
    for (field, keys) in [("matchLabelKeys", matches), ("mismatchLabelKeys", mismatches)] {
        if selector.is_none() && !keys.is_empty() {
            errs.push(format!("{path}.{field}: Forbidden: must not be specified when labelSelector is not set"));
            continue;
        }
        for (index, key) in keys.iter().enumerate() {
            let key = key.as_str().unwrap_or_default();
            for msg in is_qualified_name(key) {
                errs.push(format!("{path}.{field}[{index}]: Invalid value: {}: {msg}", quote(key)));
            }
        }
    }
    for (index, key) in matches.iter().enumerate() {
        if mismatches.contains(key) {
            errs.push(format!("{path}.matchLabelKeys[{index}]: Invalid value: {key}: exists in both matchLabelKeys and mismatchLabelKeys"));
        }
    }
    let Some(selector) = selector else { return };
    let mut seen: std::collections::HashSet<&str> = selector.get("matchLabels")
        .and_then(Value::as_object).into_iter().flat_map(|labels| labels.keys().map(String::as_str)).collect();
    for expr in selector.get("matchExpressions").and_then(Value::as_array).into_iter().flatten() {
        let Some(key) = expr.get("key").and_then(Value::as_str) else { continue };
        // The create strategy has already added an expression for a matching
        // Pod label. A second occurrence of that key came from the caller.
        if !seen.insert(key)
            && let Some(index) = matches.iter().position(|value| value.as_str() == Some(key))
        {
            errs.push(format!("{path}[{index}]: Invalid value: {}: exists in both matchLabelKeys and labelSelector", quote(key)));
        }
    }
}

pub(super) fn validate_label_selector(selector: &Value, path: &str, errs: &mut Vec<String>) {
    if !selector.is_object() {
        errs.push(format!("{path}: Invalid value: must be an object"));
        return;
    }
    if let Some(match_labels) = selector.get("matchLabels").filter(|value| !value.is_null()) {
        if !match_labels.as_object().is_some_and(|labels| labels.values().all(|value| value.is_string() || value.is_null())) {
            errs.push(format!("{path}.matchLabels: Invalid value: must be an object with string values"));
        } else {
            labels(Some(match_labels), &format!("{path}.matchLabels"), errs);
        }
    }
    for (index, expr) in affinity_list(selector, "matchExpressions", path, errs).iter().enumerate() {
        let path = format!("{path}.matchExpressions[{index}]");
        let key = expr.get("key").and_then(Value::as_str).unwrap_or_default();
        for msg in is_qualified_name(key) {
            errs.push(format!("{path}.key: Invalid value: {}: {msg}", quote(key)));
        }
        let values = affinity_list(expr, "values", &path, errs);
        let operator = expr.get("operator").and_then(Value::as_str).unwrap_or_default();
        match operator {
            "In" | "NotIn" if values.is_empty() => errs.push(format!("{path}.values: Required value: must be specified when operator is 'In' or 'NotIn'")),
            "Exists" | "DoesNotExist" if !values.is_empty() => errs.push(format!("{path}.values: Forbidden: may not be specified when operator is 'Exists' or 'DoesNotExist'")),
            "In" | "NotIn" | "Exists" | "DoesNotExist" => {}
            _ => errs.push(format!("{path}.operator: Invalid value: {}", quote(operator))),
        }
        for (index, value) in values.iter().enumerate() {
            if !value.is_string() && !value.is_null() {
                errs.push(format!("{path}.values[{index}]: Invalid value: must be a string"));
                continue;
            }
            for msg in is_label_value(value.as_str().unwrap_or_default()) {
                errs.push(format!("{path}.values[{index}]: Invalid value: {value}: {msg}"));
            }
        }
    }
}

/// Preferred inter-pod affinity weights are an int32 in 1..=100. A missing
/// weight decodes as zero, which is the same invalid value.
fn affinity_preference_weights(spec: Option<&Value>, path: &str, errs: &mut Vec<String>) {
    let Some(affinity) = spec.and_then(|s| s.get("affinity")).filter(|affinity| affinity.is_object()) else { return };
    for field in ["podAffinity", "podAntiAffinity"] {
        let terms = affinity.pointer(&format!("/{field}/preferredDuringSchedulingIgnoredDuringExecution"));
        for (index, term) in terms.and_then(Value::as_array).into_iter().flatten().enumerate() {
            if preferred_affinity_weight(term.get("weight")).is_some() {
                continue;
            }
            let shown = match term.get("weight") {
                None | Some(Value::Null) => "0".to_string(),
                Some(Value::Number(number)) => number.as_i64().map(|value| value.to_string()).unwrap_or_else(|| number.to_string()),
                Some(other) => other.to_string(),
            };
            errs.push(format!(
                "{path}.affinity.{field}.preferredDuringSchedulingIgnoredDuringExecution[{index}].weight: Invalid value: {shown}: must be in the range 1-100"
            ));
        }
    }
}

/// A missing port normally matches every port. Never admit that wildcard
/// (or a named port) as the start of a numeric NetworkPolicy range.
fn network_policy_port_ranges(obj: &Value, errs: &mut Vec<String>) {
    for direction in ["ingress", "egress"] {
        for (i, rule) in obj["spec"][direction].as_array().into_iter().flatten().enumerate() {
            for (j, entry) in rule["ports"].as_array().into_iter().flatten().enumerate() {
                let end = &entry["endPort"];
                if end.is_null() {
                    continue;
                }
                let path = format!("spec.{direction}[{i}].ports[{j}]");
                let start = &entry["port"];
                if start.is_null() {
                    errs.push(format!("{path}.endPort: Invalid value: {end}: may not be specified when `port` is not specified"));
                } else if start.is_string() {
                    errs.push(format!("{path}.endPort: Invalid value: {end}: may not be specified when `port` is non-numeric"));
                } else {
                    endpoint_port(&format!("{path}.port"), Some(start), errs);
                    if let (Some(first), Some(last)) = (start.as_i64(), end.as_i64()) && last < first {
                        errs.push(format!("{path}.endPort: Invalid value: {end}: must be greater than or equal to `port`"));
                    }
                    endpoint_port(&format!("{path}.endPort"), Some(end), errs);
                }
            }
        }
    }
}

fn endpoint_port(path: &str, port: Option<&Value>, errs: &mut Vec<String>) {
    match port {
        Some(p) if p.as_u64().is_some_and(|n| (1..=65535).contains(&n)) => {}
        Some(p) => errs.push(format!("{path}: Invalid value: {p}: must be between 1 and 65535, inclusive")),
        None => errs.push(format!("{path}: Required value")),
    }
}

/// Endpoints addresses and ports, as upstream checks them (except the
/// loopback and link-local rules, which local clusters may rely on). Node
/// agents turn them into iptables rules.
fn endpoints(obj: &Value, errs: &mut Vec<String>) {
    for (i, subset) in obj.get("subsets").and_then(Value::as_array).into_iter().flatten().enumerate() {
        for field in ["addresses", "notReadyAddresses"] {
            for (j, a) in subset.get(field).and_then(Value::as_array).into_iter().flatten().enumerate() {
                let ip = a.get("ip").and_then(Value::as_str).unwrap_or_default();
                if ip.parse::<std::net::IpAddr>().is_err() {
                    errs.push(format!("subsets[{i}].{field}[{j}].ip: Invalid value: {}: must be a valid IP address", json!(ip)));
                }
            }
        }
        for (j, p) in subset.get("ports").and_then(Value::as_array).into_iter().flatten().enumerate() {
            endpoint_port(&format!("subsets[{i}].ports[{j}].port"), p.get("port"), errs);
        }
    }
}

fn endpoint_slice(obj: &Value, errs: &mut Vec<String>) {
    let family = obj.get("addressType").and_then(Value::as_str).unwrap_or_default();
    for (i, e) in obj.get("endpoints").and_then(Value::as_array).into_iter().flatten().enumerate() {
        for (j, a) in e.get("addresses").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let addr = a.as_str().unwrap_or_default();
            let ok = match family {
                "IPv4" => addr.parse::<std::net::Ipv4Addr>().is_ok(),
                "IPv6" => addr.parse::<std::net::Ipv6Addr>().is_ok(),
                _ => true,
            };
            if !ok {
                errs.push(format!("endpoints[{i}].addresses[{j}]: Invalid value: {}: must be a valid {family} address", json!(addr)));
            }
        }
    }
    for (j, p) in obj.get("ports").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if let Some(port) = p.get("port").filter(|v| !v.is_null()) {
            endpoint_port(&format!("ports[{j}].port"), Some(port), errs);
        }
    }
}

/// `ValidateService`'s type and ports.
fn service(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    let spec = obj.get("spec");
    let svc_type = spec.and_then(|s| s.get("type")).and_then(Value::as_str).unwrap_or("ClusterIP");
    let ports = spec.and_then(|s| s.get("ports")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let headless = spec.and_then(|s| s.get("clusterIP")).and_then(Value::as_str) == Some("None");
    if ports.is_empty() && !headless && svc_type != "ExternalName" {
        errs.push("spec.ports: Required value".to_string());
    }
    let mut names = std::collections::HashSet::new();
    let mut node_ports = std::collections::HashSet::new();
    for (i, p) in ports.iter().enumerate() {
        let path = format!("spec.ports[{i}]");
        let name = p.get("name").and_then(Value::as_str).unwrap_or_default();
        if ports.len() > 1 && name.is_empty() {
            errs.push(format!("{path}.name: Required value"));
        } else if !name.is_empty() {
            for msg in is_dns1123_label(name) {
                errs.push(format!("{path}.name: Invalid value: {}: {msg}", quote(name)));
            }
            if !names.insert(name) {
                errs.push(format!("{path}.name: Duplicate value: {}", quote(name)));
            }
        }
        port_number(p.get("port").and_then(Value::as_i64).unwrap_or(0), &format!("{path}.port"), errs);
        protocol(p, &path, errs);
        if let Some(node_port) = p.get("nodePort").filter(|v| !v.is_null()) {
            match node_port.as_i64() {
                None => errs.push(format!("{path}.nodePort: Invalid value: must be an integer")),
                Some(port) if port != 0 => {
                    let protocol = p.get("protocol").and_then(Value::as_str).unwrap_or("TCP");
                    if !node_ports.insert((protocol, port)) {
                        errs.push(format!("{path}.nodePort: Duplicate value: {port}"));
                    }
                }
                _ => {}
            }
        }
        match p.get("targetPort") {
            Some(Value::String(t)) => {
                for msg in port_name(t) {
                    errs.push(format!("{path}.targetPort: Invalid value: {}: {msg}", quote(t)));
                }
            }
            Some(t) => {
                if let Some(t) = t.as_i64() {
                    port_number(t, &format!("{path}.targetPort"), errs);
                }
            }
            None => {}
        }
    }
    if !matches!(svc_type, "ClusterIP" | "ExternalName" | "LoadBalancer" | "NodePort") {
        errs.push(format!(
            "spec.type: Unsupported value: {}: supported values: \"ClusterIP\", \"ExternalName\", \"LoadBalancer\", \"NodePort\"",
            quote(svc_type)
        ));
    }
    service_class(obj, old, errs);
    service_source_ranges(obj, old, errs);
    if let Some(allocate) = obj.pointer("/spec/allocateLoadBalancerNodePorts").filter(|v| !v.is_null()) {
        if svc_type != "LoadBalancer" {
            errs.push("spec.allocateLoadBalancerNodePorts: Forbidden: may only be used when `type` is 'LoadBalancer'".into());
        } else if !allocate.is_boolean() {
            errs.push("spec.allocateLoadBalancerNodePorts: Invalid value: must be a boolean".into());
        }
    }
    if let Some(policy) = obj.pointer("/spec/externalTrafficPolicy").filter(|v| !v.is_null() && v.as_str() != Some("")) {
        if !super::service::externally_accessible(obj) {
            errs.push("spec.externalTrafficPolicy: Forbidden: may only be set for externally accessible Services".into());
        } else if !matches!(policy.as_str(), Some("Cluster" | "Local")) {
            errs.push("spec.externalTrafficPolicy: Unsupported value: supported values: \"Cluster\", \"Local\"".into());
        }
    }
    let health = |svc: &Value| svc.pointer("/spec/healthCheckNodePort").and_then(Value::as_i64).unwrap_or_default();
    if obj.pointer("/spec/healthCheckNodePort").is_some_and(|v| !v.is_null() && !v.is_i64()) {
        errs.push("spec.healthCheckNodePort: Invalid value: must be an integer".into());
    } else if super::service::needs_health_check(obj) {
        if old.filter(|o| super::service::needs_health_check(o)).is_some_and(|o| health(o) != 0 && health(o) != health(obj)) {
            errs.push("spec.healthCheckNodePort: Forbidden: field is immutable".into());
        }
        if health(obj) == 0 {
            errs.push("spec.healthCheckNodePort: Required value".into());
        }
    } else if health(obj) != 0 {
        errs.push("spec.healthCheckNodePort: Invalid value: requires type LoadBalancer and externalTrafficPolicy Local".into());
    }
    for (port, index) in super::service::allocated_ports(obj) {
        if !(30000..=32767).contains(&port) {
            errs.push(format!(
                "{}: Invalid value: {port}: provided port is not in the valid range. The range of valid ports is 30000-32767",
                super::server::service_port_field(index)
            ));
        }
    }
    if health(obj) != 0 && ports.iter().any(|p| p.get("nodePort").and_then(Value::as_i64) == Some(health(obj))) {
        errs.push("spec.healthCheckNodePort: Invalid value: already used as a Service NodePort".into());
    }
}

fn service_source_ranges(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    const FIELD: &str = "/spec/loadBalancerSourceRanges";
    let Some(value) = obj.pointer(FIELD).filter(|v| !v.is_null()) else { return };
    let Some(ranges) = value.as_array() else {
        errs.push("spec.loadBalancerSourceRanges: Invalid value: must be a list of CIDRs".into());
        return;
    };
    if !ranges.is_empty() && !super::service::is_load_balancer(obj) {
        errs.push("spec.loadBalancerSourceRanges: Forbidden: may only be used when `type` is 'LoadBalancer'".into());
    }
    // Kubernetes accepts surrounding spaces and lets old entries survive
    // unrelated updates. New entries must have all host bits clear.
    let existing: BTreeSet<_> = old.and_then(|svc| svc.pointer(FIELD)).and_then(Value::as_array)
        .into_iter().flatten().filter_map(Value::as_str).map(str::trim).collect();
    for (i, value) in ranges.iter().enumerate() {
        let valid = value.as_str().map(str::trim).is_some_and(|raw| {
            if existing.contains(raw) {
                return true;
            }
            let Ok(cidr) = raw.parse::<super::ip::Cidr>() else { return false };
            let Some((ip, prefix)) = raw.split_once('/') else { return false };
            prefix == cidr.prefix.to_string() && cidr.at(0).is_some_and(|base|
                base == base.to_canonical() && ip.parse() == Ok(base))
        });
        if !valid {
            errs.push(format!("spec.loadBalancerSourceRanges[{i}]: Invalid value: {value}: must be a valid network CIDR"));
        }
    }
}

fn service_class(obj: &Value, old: Option<&Value>, errs: &mut Vec<String>) {
    use super::service::{is_load_balancer, load_balancer_class};

    let class = load_balancer_class(obj);
    let load_balancer = is_load_balancer(obj);
    if load_balancer && old.filter(|old| is_load_balancer(old)).is_some_and(|old| load_balancer_class(old) != class) {
        errs.push("spec.loadBalancerClass: Invalid value: may not change once set".into());
    }
    match class {
        Some(_) if !load_balancer => errs.push("spec.loadBalancerClass: Forbidden: may only be used when `type` is 'LoadBalancer'".into()),
        Some(Value::String(name)) => {
            for msg in is_qualified_name(name) {
                errs.push(format!("spec.loadBalancerClass: Invalid value: {}: {msg}", quote(name)));
            }
        }
        Some(_) => errs.push("spec.loadBalancerClass: Invalid value: must be a string".into()),
        None => {}
    }
}

/// How the API server joins several field errors into one message.
pub fn join(errs: &[String]) -> String {
    match errs {
        [one] => one.clone(),
        many => format!("[{}]", many.join(", ")),
    }
}

const SYSCTL_FMT: &str = r"^([a-z0-9]([-_a-z0-9]*[a-z0-9])?[\./])*[a-z0-9]([-_a-z0-9]*[a-z0-9])?$";

fn valid_sysctl_name(name: &str) -> bool {
    let segment_ok = |seg: &str| {
        let b = seg.as_bytes();
        let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        !b.is_empty()
            && alnum(b[0])
            && alnum(b[b.len() - 1])
            && b.iter().all(|&c| alnum(c) || c == b'-' || c == b'_')
    };
    name.len() <= 253 && name.split(['.', '/']).all(segment_ok)
}

/// `resources.<kind>.<res>` of a container (not a JSON pointer: extended
/// resource names contain '/').
fn resource<'a>(c: &'a Value, kind: &str, res: &str) -> Option<&'a Value> {
    c.get("resources")?.get(kind)?.get(res)
}

fn container_limits(ranges: &[Value]) -> Vec<&Value> {
    ranges
        .iter()
        .flat_map(|r| r.pointer("/spec/limits").and_then(Value::as_array).into_iter().flatten())
        .filter(|l| l.get("type").and_then(Value::as_str) == Some("Container"))
        .collect()
}

/// Default container resources before mutating admission and for any containers it adds.
pub(super) fn default_limit_range_resources(pod: &mut Value, ranges: &[Value]) {
    let items = container_limits(ranges);
    for field in ["/spec/initContainers", "/spec/containers"] {
        for container in pod.pointer_mut(field).and_then(Value::as_array_mut).into_iter().flatten() {
            let Some(container) = container.as_object_mut() else { continue };
            let resources = container.entry("resources").or_insert_with(|| json!({}));
            if !resources.is_object() {
                *resources = json!({});
            }
            default_requests_to_limits(resources);
            for item in &items {
                for (from, to) in [("default", "limits"), ("defaultRequest", "requests")] {
                    for (res, q) in item.get(from).and_then(Value::as_object).into_iter().flatten() {
                        let target = resources.as_object_mut().unwrap().entry(to).or_insert_with(|| json!({}));
                        if let Some(target) = target.as_object_mut() {
                            target.entry(res).or_insert_with(|| q.clone());
                        }
                    }
                }
            }
            default_requests_to_limits(resources);
        }
    }
}

/// Pod rules apply to the aggregate workload, before overhead and
/// independently of the defaults and constraints on each container.
fn pod_limit_range_errors(pod: &Value, item: &Value, errors: &mut Vec<String>) {
    use super::resources::{budget_limits, container_request_peak, nanos_of};
    let spec = &pod["spec"];
    for name in ["cpu", "memory"] {
        let request = spec["resources"]["requests"].get(name).and_then(nanos_of)
            .or_else(|| spec.as_object().and_then(|fields| container_request_peak(fields, name)));
        let limit = budget_limits(spec, name);
        let show = |amount| super::quota::format_nanos(name, amount);
        if let Some(min) = item["min"].get(name).and_then(nanos_of) {
            if request.is_none_or(|amount| amount < min) {
                errors.push(format!("minimum {name} usage per Pod is {}, but request is {}", show(min), show(request.unwrap_or(0))));
            } else if let Some(amount) = limit.filter(|&amount| amount < min) {
                errors.push(format!("minimum {name} usage per Pod is {}, but limit is {}", show(min), show(amount)));
            }
        }
        if let Some(max) = item["max"].get(name).and_then(nanos_of) {
            match limit {
                None => errors.push(format!("maximum {name} usage per Pod is {}. No limit is specified", show(max))),
                Some(amount) if amount > max => errors.push(format!("maximum {name} usage per Pod is {}, but limit is {}", show(max), show(amount))),
                _ if request.is_some_and(|amount| amount > max) =>
                    errors.push(format!("maximum {name} usage per Pod is {}, but request is {}", show(max), show(request.unwrap()))),
                _ => {}
            }
        }
        if let Some(ratio) = item["maxLimitRequestRatio"].get(name).and_then(nanos_of) {
            let (req, lim) = (request.unwrap_or(0), limit.unwrap_or(0));
            if req == 0 || lim == 0 || lim.saturating_mul(1_000_000_000) > req.saturating_mul(ratio) {
                errors.push(format!("{name} max limit to request ratio per Pod is {}", show(ratio)));
            }
        }
    }
}

/// Check LimitRange bounds on the effective container resources.
pub(super) fn limit_range_errors(pod: &Value, ranges: &[Value]) -> Vec<String> {
    let items = container_limits(ranges);
    let mut errs = Vec::new();
    for item in ranges.iter().flat_map(|r| r["spec"]["limits"].as_array().into_iter().flatten())
        .filter(|item| item["type"] == "Pod")
    {
        pod_limit_range_errors(pod, item, &mut errs);
    }
    if items.is_empty() {
        return errs;
    }
    for field in ["/spec/initContainers", "/spec/containers"] {
        for c in pod.pointer(field).and_then(Value::as_array).into_iter().flatten() {
            for item in &items {
                for (res, min) in item.get("min").and_then(Value::as_object).into_iter().flatten() {
                    let min_v = min.as_str().and_then(quantity::parse_milli);
                    for kind in ["requests", "limits"] {
                        let v = resource(c, kind, res).and_then(Value::as_str).and_then(quantity::parse_milli);
                        if let (Some(v), Some(m)) = (v, min_v) {
                            if v < m {
                                errs.push(format!(
                                    "minimum {res} usage per Container is {}, but {} is {}",
                                    min.as_str().unwrap_or_default(),
                                    if kind == "requests" { "request" } else { "limit" },
                                    resource(c, kind, res).and_then(Value::as_str).unwrap_or_default()
                                ));
                                // LimitRanger reports the request first, even when both are below the minimum.
                                break;
                            }
                        }
                    }
                }
                for (res, max) in item.get("max").and_then(Value::as_object).into_iter().flatten() {
                    let max_v = max.as_str().and_then(quantity::parse_milli);
                    let limit = resource(c, "limits", res).and_then(Value::as_str).and_then(quantity::parse_milli);
                    match (limit, max_v) {
                        (None, Some(_)) => errs.push(format!("maximum {res} usage per Container is {}. No limit is specified", max.as_str().unwrap_or_default())),
                        (Some(l), Some(m)) if l > m => errs.push(format!(
                            "maximum {res} usage per Container is {}, but limit is {}",
                            max.as_str().unwrap_or_default(),
                            resource(c, "limits", res).and_then(Value::as_str).unwrap_or_default()
                        )),
                        _ => {}
                    }
                }
            }
        }
    }
    errs
}

/// Apply LimitRanger defaults and check the candidate.
pub(super) fn apply_limit_ranges(pod: &mut Value, ranges: &[Value]) -> Vec<String> {
    default_limit_range_resources(pod, ranges);
    limit_range_errors(pod, ranges)
}

/// `requests[r]` defaults to `limits[r]` when only the limit is set.
pub fn default_requests_to_limits(resources: &mut Value) {
    let Some(limits) = resources.get("limits").and_then(Value::as_object).cloned() else { return };
    if limits.is_empty() {
        return;
    }
    let requests = resources.as_object_mut().unwrap().entry("requests").or_insert_with(|| json!({}));
    let Some(requests) = requests.as_object_mut() else { return };
    for (res, q) in limits {
        requests.entry(res).or_insert(q);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn endpoint_addresses_and_ports_must_be_valid() {
        let ok = json!({"metadata": {"name": "e"}, "subsets": [{"addresses": [{"ip": "10.42.0.5"}, {"ip": "fd00::5"}], "notReadyAddresses": [{"ip": "10.42.0.6"}], "ports": [{"port": 8080}]}]});
        assert!(validate("", "Endpoints", &ok, None).is_empty());
        let bad = json!({"metadata": {"name": "e"}, "subsets": [{"addresses": [{"ip": "10.42.0.6:1\n-A X -j ACCEPT"}], "notReadyAddresses": [{"ip": "host"}], "ports": [{"port": 0}, {"port": 70000}]}]});
        let errs = validate("", "Endpoints", &bad, None);
        assert_eq!(errs.len(), 4, "{errs:?}");
        assert!(errs[0].starts_with("subsets[0].addresses[0].ip: Invalid value"), "{errs:?}");
        let slice = |family: &str, addr: &str| json!({"metadata": {"name": "s"}, "addressType": family, "endpoints": [{"addresses": [addr]}], "ports": [{"port": 80}, {"port": null}]});
        assert!(validate("discovery.k8s.io", "EndpointSlice", &slice("IPv4", "10.42.0.5"), None).is_empty());
        assert!(validate("discovery.k8s.io", "EndpointSlice", &slice("FQDN", "db.example"), None).is_empty());
        assert_eq!(validate("discovery.k8s.io", "EndpointSlice", &slice("IPv4", "fd00::1"), None).len(), 1);
        assert_eq!(validate("discovery.k8s.io", "EndpointSlice", &slice("IPv6", "10.0.0.1\n"), None).len(), 1);
    }

    use super::*;

    #[test]
    fn csi_token_requests_validate_audiences_lifetimes_and_delivery() {
        let check = |spec| {
            let driver = json!({"metadata":{"name":"disk.example"}, "spec":spec});
            validate("storage.k8s.io", "CSIDriver", &driver, None)
        };
        assert!(check(json!({})).is_empty());
        assert!(check(json!({"tokenRequests":[{}, {"audience":"other","expirationSeconds":600}],
            "serviceAccountTokenInSecrets":true})).is_empty());
        for spec in [
            json!({"tokenRequests":[{},{"audience":""}]}),
            json!({"tokenRequests":[{"audience":"storage"},{"audience":"storage"}]}),
            json!({"tokenRequests":[{"expirationSeconds":599}]}),
            json!({"tokenRequests":[{"expirationSeconds":4294967297_i64}]}),
            json!({"tokenRequests":[{"audience":false}]}),
            json!({"tokenRequests":[null]}),
            json!({"tokenRequests":[{}],"serviceAccountTokenInSecrets":"true"}),
            json!({"tokenRequests":[],"serviceAccountTokenInSecrets":false}),
        ] {
            assert!(!check(spec.clone()).is_empty(), "accepted {spec}");
        }
    }

    #[test]
    fn preferred_affinity_weights_are_between_1_and_100_and_edits_are_immutable() {
        let pod = |weight: Value, anti: Value| {
            json!({"metadata": {"name": "p"}, "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": {
                "podAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{"weight": weight, "podAffinityTerm": {"topologyKey": "zone"}}]},
                "podAntiAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{"weight": anti, "podAffinityTerm": {"topologyKey": "zone"}}]},
            }}})
        };
        let errs = pod_affinity_errors(&pod(json!(0), Value::Null), None);
        assert!(errs.iter().any(|err| err.contains("podAffinity.preferredDuringSchedulingIgnoredDuringExecution[0].weight: Invalid value: 0: must be in the range 1-100")), "{errs:?}");
        assert!(errs.iter().any(|err| err.contains("podAntiAffinity.preferredDuringSchedulingIgnoredDuringExecution[0].weight: Invalid value: 0: must be in the range 1-100")), "{errs:?}");
        assert!(pod_affinity_errors(&pod(json!(101), json!(1)), None)[0].contains("Invalid value: 101: must be in the range 1-100"));
        let fractional = pod_affinity_errors(&pod(json!(50.0), json!(1)), None);
        assert!(fractional.iter().any(|err| err.contains("Invalid value: 50.0: must be in the range 1-100")), "{fractional:?}");
        let text = pod_affinity_errors(&pod(json!("50"), json!(1)), None);
        assert!(text.iter().any(|err| err.contains("must be in the range 1-100")), "{text:?}");
        assert!(pod_affinity_errors(&pod(json!(3_000_000_000u64), json!(1)), None)[0].contains("must be in the range 1-100"));
        assert!(pod_affinity_errors(&pod(json!(1), json!(100)), None).is_empty(), "{:?}", pod_affinity_errors(&pod(json!(1), json!(100)), None));
        let mut legacy = pod(json!(50.0), json!(100));
        legacy["metadata"]["labels"] = json!({"team": "stored"});
        let stored_errs = pod_affinity_errors(&legacy, None);
        assert!(stored_errs.iter().any(|err| err.contains("50.0")), "{stored_errs:?}");
        assert_eq!(pod_affinity_errors(&legacy, Some(&legacy)), stored_errs);
        let stored = pod(json!(1), json!(100));
        let mut edited = stored.clone();
        edited["spec"]["affinity"]["podAffinity"]["preferredDuringSchedulingIgnoredDuringExecution"][0]["weight"] = json!(2);
        let errs = pod_affinity_errors(&edited, Some(&stored));
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].starts_with("spec: Forbidden: pod updates may not change fields other than "), "{errs:?}");
        let mut labeled = stored.clone();
        labeled["metadata"]["labels"] = json!({"team": "a"});
        assert!(pod_affinity_errors(&labeled, Some(&stored)).is_empty());
    }

    #[test]
    fn affinity_rejects_an_effective_selector_with_overlapping_match_keys() {
        let mut pod = json!({
            "metadata": {"labels": {"cohort": "one"}},
            "spec": {"affinity": {"podAffinity": {
                "requiredDuringSchedulingIgnoredDuringExecution": [{
                    "topologyKey": "zone",
                    "labelSelector": {"matchLabels": {"cohort": "two"}},
                    "matchLabelKeys": ["cohort"],
                }],
            }}},
        });
        super::super::defaults::pod_affinity_selectors(&mut pod);
        let errs = pod_affinity_errors(&pod, None);
        assert!(errs.iter().any(|e| e.contains("exists in both matchLabelKeys and labelSelector")), "{errs:?}");
    }

    #[test]
    fn file_key_ref_validates_init_container_selectors_in_templates() {
        let check = |env| validate("", "PodTemplate", &json!({"metadata": {"name": "sample"}, "template": {"spec": {
            "containers": [{"name": "main", "image": "x"}],
            "initContainers": [{"name": "init", "image": "x", "env": [{"name": "A", "value": "one"}, env]}],
            "volumes": [{"name": "config", "emptyDir": {"medium": "Memory"}}, {"name": "host", "hostPath": {"path": "/tmp"}}]
        }}}), None);
        let valid = json!({"name": "B", "valueFrom": {"fileKeyRef": {
            "key": "a key!", "path": "sub/config..env", "volumeName": "config"
        }}});
        assert_eq!(check(valid.clone()), Vec::<String>::new());
        let field = "template.spec.initContainers[0].env[1].valueFrom";
        for (key, value, reason) in [
            ("volumeName", "host", "Invalid value"), ("volumeName", "BAD!", "Invalid value"),
            ("key", "KEY=bad", "Invalid value"), ("key", "bad\nkey", "Invalid value"),
            ("path", "sub/../config", "Invalid value"), ("path", "", "Required value"),
            ("key", "", "Required value"), ("volumeName", "", "Required value")
        ] {
            let mut env = valid.clone();
            env["valueFrom"]["fileKeyRef"][key] = json!(value);
            let errs = check(env);
            assert!(errs[0].starts_with(&format!("{field}.fileKeyRef.{key}: {reason}")), "{errs:?}");
        }
        let mut env = valid.clone();
        env["valueFrom"]["fieldRef"] = json!({"fieldPath": "metadata.name"});
        assert!(check(env)[0].starts_with(&format!("{field}: Invalid value")));
        let mut env = valid;
        env["value"] = json!("literal");
        assert!(check(env)[0].starts_with(&format!("{field}: Invalid value")));
    }

    #[test]
    fn generic_ephemeral_claim_rejects_conflicts_and_invalid_templates() {
        let volume = json!({"name":"data","ephemeral":{"volumeClaimTemplate":{
            "spec":{"accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}}
        }}});
        let check = |volumes| validate("", "Pod", &json!({"metadata":{"name":"job"},
            "spec":{"containers":[{"name":"app","image":"test"}],"volumes":volumes}}), None);
        assert!(check(json!([volume])).is_empty());
        assert!(!check(json!([volume,{"name":"alias","persistentVolumeClaim":{"claimName":"job-data"}}])).is_empty());
        for (path, bad) in [
            ("/ephemeral/volumeClaimTemplate", Value::Null),
            ("/ephemeral/volumeClaimTemplate/spec/resources/requests/storage", json!("0")),
            ("/ephemeral/volumeClaimTemplate/spec/accessModes", json!([])),
        ] {
            let mut invalid = volume.clone();
            *invalid.pointer_mut(path).unwrap() = bad;
            assert!(!check(json!([invalid])).is_empty());
        }
        let mut invalid = volume.clone();
        invalid["emptyDir"] = json!({});
        assert!(!check(json!([invalid])).is_empty());
        let mut invalid = volume;
        invalid["ephemeral"]["volumeClaimTemplate"]["metadata"] = json!({"name":"other"});
        assert!(!check(json!([invalid])).is_empty());
    }

    #[test]
    fn pod_and_template_validate_inline_csi_driver() {
        let spec = |driver: Value| json!({
            "containers": [{"name": "app", "image": "busybox"}],
            "volumes": [{"name": "data", "csi": {"driver": driver}}]
        });
        for driver in [json!(null), json!(""), json!("invalid/driver"), json!("a".repeat(64))] {
            let pod = json!({"metadata": {"name": "sample"}, "spec": spec(driver.clone())});
            assert!(validate("", "Pod", &pod, None).iter().any(|err| err.starts_with("spec.volumes[0].csi.driver:")));
            let template = json!({"metadata": {"name": "sample"}, "template": {"spec": spec(driver)}});
            assert!(validate("", "PodTemplate", &template, None).iter().any(|err| err.starts_with("template.spec.volumes[0].csi.driver:")));
        }
        for driver in ["Inline.Example", "\u{0130}.example", "ex\u{0130}mple.test"] {
            let pod = json!({"metadata": {"name": "sample"}, "spec": spec(json!(driver))});
            assert!(validate("", "Pod", &pod, None).is_empty(), "{driver}: {:?}", validate("", "Pod", &pod, None));
        }
        // The Rust expansion of U+0130 is not itself a driver Go accepts.
        let expanded = json!({"metadata": {"name": "sample"}, "spec": spec(json!("i\u{0307}.example"))});
        assert!(validate("", "Pod", &expanded, None).iter().any(|err| err.starts_with("spec.volumes[0].csi.driver:")));
    }

    #[test]
    fn mount_propagation() {
        let pod = |mode: &str, privileged: bool| json!({"spec": {"containers": [{"name": "c", "image": "x", "securityContext": {"privileged": privileged},
            "volumeMounts": [{"name": "v", "mountPath": "/v", "mountPropagation": mode}]}]}});
        assert!(validate("", "Pod", &pod("HostToContainer", false), None).is_empty());
        assert!(validate("", "Pod", &pod("Bidirectional", true), None).is_empty());
        let errs = validate("", "Pod", &pod("Bidirectional", false), None);
        assert!(errs[0].contains("available only to privileged containers"), "{errs:?}");
        assert!(validate("", "Pod", &pod("Sideways", false), None)[0].contains("Unsupported value"));
    }

    #[test]
    fn sysctl_names() {
        assert!(valid_sysctl_name("kernel.shmmax"));
        assert!(valid_sysctl_name("net/ipv4/ip_forward"));
        assert!(valid_sysctl_name("safe-and-unsafe"));
        assert!(!valid_sysctl_name("foo-"));
        assert!(!valid_sysctl_name("bar.."));
    }

    #[test]
    fn names_by_kind() {
        let cm = json!({"metadata": {"name": "Bad_Name"}});
        assert_eq!(
            validate("", "ConfigMap", &cm, None),
            vec!["metadata.name: Invalid value: \"Bad_Name\": a lowercase RFC 1123 subdomain must consist of lower case alphanumeric characters, '-' or '.', and must start and end with an alphanumeric character (e.g. 'example.com', regex used for validation is '[a-z0-9]([-a-z0-9]*[a-z0-9])?(\\.[a-z0-9]([-a-z0-9]*[a-z0-9])?)*')"]
        );
        assert!(validate("", "ConfigMap", &json!({"metadata": {"name": "a.b-c"}}), None).is_empty());
        let mut svc = json!({"metadata": {"name": "a.b"}, "spec": {"ports": [{"port": 80, "protocol": "TCP"}]}});
        assert!(validate("", "Service", &svc, None)[0].contains("must not contain dots"));
        for name in ["-web", "1web-", "1Foo", "1_bad", &"1".repeat(64)] {
            svc["metadata"]["name"] = json!(name);
            assert!(validate("", "Service", &svc, None)[0].starts_with("metadata.name:"), "{name}");
        }
        svc["metadata"] = json!({"name": "123-abcde", "generateName": "123-"});
        assert!(validate("", "Service", &svc, None).is_empty());
        assert_eq!(validate("", "Namespace", &json!({"metadata": {"name": "a.b"}}), None), vec!["metadata.name: Invalid value: \"a.b\": must not contain dots"]);
        assert!(validate("", "Namespace", &json!({"metadata": {"name": "A"}}), None)[0].contains("RFC 1123 label"));
        // RBAC names are path segments.
        assert!(validate("rbac.authorization.k8s.io", "ClusterRole", &json!({"metadata": {"name": "system:x"}}), None).is_empty());
        // A generateName may end in a dash.
        let generated = json!({"metadata": {"name": "web-x1y2z", "generateName": "web-"}});
        assert!(validate("", "ConfigMap", &generated, None).is_empty());
        let generated = json!({"metadata": {"name": "Web-x1y2z", "generateName": "Web-"}});
        assert_eq!(validate("", "ConfigMap", &generated, None).len(), 2);
    }

    #[test]
    fn labels_and_annotations() {
        let cm = json!({"metadata": {"name": "a", "labels": {"bad key": "ok", "good": "-x", "example.com/ok": ""}, "annotations": {"A_b/c": "x"}}});
        let errs = validate("", "ConfigMap", &cm, None);
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert!(errs[0].starts_with("metadata.labels: Invalid value: \"bad key\": name part must consist"));
        assert!(errs[1].starts_with("metadata.labels: Invalid value: \"-x\": a valid label must be an empty string"));
        assert!(errs[2].starts_with("metadata.annotations: Invalid value: \"A_b/c\": prefix part a lowercase RFC 1123 subdomain"));
        let big = json!({"metadata": {"name": "a", "annotations": {"k": "x".repeat(TOTAL_ANNOTATION_SIZE)}}});
        assert_eq!(validate("", "ConfigMap", &big, None), vec!["metadata.annotations: Too long: may not be more than 262144 bytes"]);
    }

    #[test]
    fn runtime_class_validates_handler_and_fixed_overhead() {
        let valid = json!({"metadata": {"name": "isolated"}, "handler": "custom-isolated",
            "overhead": {"podFixed": {"cpu": "100m", "memory": "32Mi"}}});
        let check = |class: &Value, old| validate("node.k8s.io", "RuntimeClass", class, old);
        assert!(check(&valid, None).is_empty());
        let mut invalid = valid.clone();
        invalid["handler"] = json!("Some.runtime");
        invalid["overhead"]["podFixed"]["cpu"] = json!("-1n");
        invalid["overhead"]["podFixed"]["memory"] = json!("invalid");
        let errors = check(&invalid, None);
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[0].starts_with("handler: Invalid value:"));
        assert!(errors[1].contains("overhead.podFixed[cpu]"));
        assert!(errors[2].contains("overhead.podFixed[memory]"));

        let mut updated = valid.clone();
        updated["handler"] = json!("crun");
        assert_eq!(check(&updated, Some(&valid)), ["handler: Invalid value: \"crun\": field is immutable"]);

        let mut invalid = valid.clone();
        invalid["overhead"]["podFixed"] = json!({"memroy": "1Gi", "example.com/device": "500m"});
        invalid["scheduling"] = json!({"tolerations": [
            {"key": "dedicated", "operator": "Exists", "value": "gpu", "effect": "NoSchedule", "tolerationSeconds": 30},
            {"key": "not-ready", "operator": "Exists", "effect": "NoExecute", "tolerationSeconds": 10},
            {"key": "not-ready", "operator": "Exists", "effect": "NoExecute", "tolerationSeconds": 20}
        ]});
        let errors = check(&invalid, None);
        assert_eq!(errors.len(), 5, "{errors:?}");
        for field in ["tolerations[0].value", "tolerations[0].effect", "tolerations[2]", "podFixed[example.com/device]", "podFixed[memroy]"] {
            assert!(errors.iter().any(|error| error.contains(field)), "{field}: {errors:?}");
        }

        invalid["overhead"]["podFixed"] = json!({"memory": "32Mi", "hugepages-bogus": "1Mi", "hugepages-2Mi": "3Mi"});
        invalid["scheduling"]["tolerations"] = json!([
            {"key": "not-ready", "operator": "Exists", "effect": "NoExecute", "tolerationSeconds": "30"}
        ]);
        let errors = check(&invalid, None);
        assert_eq!(errors.len(), 3, "{errors:?}");
        for field in ["tolerations[0].tolerationSeconds", "podFixed[hugepages-bogus]", "podFixed[hugepages-2Mi]"] {
            assert!(errors.iter().any(|error| error.contains(field)), "{field}: {errors:?}");
        }
    }

    fn deployment(selector: Value) -> Value {
        json!({"metadata": {"name": "web"}, "spec": {"selector": selector, "template": {
            "metadata": {"labels": {"app": "web"}},
            "spec": {"restartPolicy": "Always", "containers": [{"name": "web", "image": "nginx"}]},
        }}})
    }

    #[test]
    fn workload_selectors() {
        assert!(validate("apps", "Deployment", &deployment(json!({"matchLabels": {"app": "web"}})), None).is_empty());
        assert_eq!(
            validate("apps", "Deployment", &deployment(Value::Null), None),
            vec![
                "spec.selector: Required value",
                "spec.template.metadata.labels: Invalid value: map[string]string{\"app\":\"web\"}: `selector` does not match template `labels`",
            ]
        );
        assert_eq!(
            validate("apps", "ReplicaSet", &deployment(json!({"matchLabels": {}})), None),
            vec!["spec.selector: Invalid value: v1.LabelSelector{MatchLabels:map[string]string{}, MatchExpressions:[]v1.LabelSelectorRequirement(nil)}: empty selector is invalid for deployment"]
        );
        let other = deployment(json!({"matchExpressions": [{"key": "app", "operator": "In", "values": ["db"]}]}));
        assert_eq!(validate("apps", "StatefulSet", &other, None).len(), 1);
        let mut never = deployment(json!({"matchLabels": {"app": "web"}}));
        never["spec"]["template"]["spec"]["restartPolicy"] = json!("Never");
        assert_eq!(
            validate("apps", "DaemonSet", &never, None),
            vec!["spec.template.spec.restartPolicy: Unsupported value: \"Never\": supported values: \"Always\""]
        );
    }

    #[test]
    fn hostname_override_validates_dns_length_and_conflicts() {
        let pod = |name: Value| json!({"spec":{"hostnameOverride":name,"containers":[{"name":"app","image":"busybox"}]}});
        for name in [json!("a.b"), json!("a".repeat(64)), Value::Null] {
            assert!(validate("", "Pod", &pod(name), None).is_empty());
        }
        for name in [json!(""), json!("Not-RFC1123"), json!("a..b"), json!("b".repeat(65)), json!(42)] {
            let errs = validate("", "Pod", &pod(name), None);
            assert!(errs.iter().any(|e| e.starts_with("spec.hostnameOverride:")), "{errs:?}");
        }
        for field in ["hostNetwork", "setHostnameAsFQDN"] {
            let mut p = pod(json!("test.example"));
            p["spec"][field] = json!(true);
            let errs = validate("", "Pod", &p, None);
            assert!(errs.iter().any(|e| e.starts_with("spec.hostnameOverride: Forbidden") && e.contains(field)));
            let errs = validate("", "PodTemplate", &json!({"template":p}), None);
            assert!(errs.iter().any(|e| e.starts_with("template.spec.hostnameOverride: Forbidden")));
        }
    }

    #[test]
    fn pod_containers_and_ports() {
        let pod = |containers: Value| json!({"metadata": {"name": "p"}, "spec": {"containers": containers}});
        assert_eq!(validate("", "Pod", &pod(json!([])), None), vec!["spec.containers: Required value"]);
        let errs = validate(
            "",
            "Pod",
            &pod(json!([
                {"name": "a", "image": "nginx", "ports": [{"containerPort": 70000, "protocol": "TCP"}, {"name": "Http", "containerPort": 80, "protocol": "HTTP"}]},
                {"name": "a"},
                {"name": "B_c", "image": "x"},
            ])),
            None,
        );
        assert_eq!(
            errs,
            vec![
                "spec.containers[0].ports[0].containerPort: Invalid value: 70000: must be between 1 and 65535, inclusive",
                "spec.containers[0].ports[1].name: Invalid value: \"Http\": must contain only alpha-numeric characters (a-z, 0-9), and hyphens (-)",
                "spec.containers[0].ports[1].protocol: Unsupported value: \"HTTP\": supported values: \"SCTP\", \"TCP\", \"UDP\"",
                "spec.containers[1].image: Required value",
                "spec.containers[1].name: Duplicate value: \"a\"",
                "spec.containers[2].name: Invalid value: \"B_c\": a lowercase RFC 1123 label must consist of lower case alphanumeric characters or '-', and must start and end with an alphanumeric character (e.g. 'my-name',  or '123-abc', regex used for validation is '[a-z0-9]([-a-z0-9]*[a-z0-9])?')",
            ]
        );
        let mut init = pod(json!([{"name": "a", "image": "x"}]));
        init["spec"]["initContainers"] = json!([{"name": "a", "image": "x"}]);
        assert_eq!(validate("", "Pod", &init, None), vec!["spec.initContainers[0].name: Duplicate value: \"a\""]);
    }

    #[test]
    fn load_balancer_source_ranges_require_unambiguous_networks() {
        let svc = |ranges: Value| json!({"metadata": {"name": "web"}, "spec": {
            "type": "LoadBalancer", "ports": [{"port": 80, "protocol": "TCP"}], "loadBalancerSourceRanges": ranges
        }});
        let valid = svc(json!([" 192.0.2.0/24 ", "2001:DB8::/32", "0.0.0.0/0"]));
        assert!(validate("", "Service", &valid, None).is_empty());
        for range in ["192.0.2.17/0", "10.0.0.0/08", "0.0.0.0/+0", "::ffff:192.0.2.0/120", "bad"] {
            let invalid = svc(json!([range]));
            assert!(!validate("", "Service", &invalid, None).is_empty(), "{range}");
            assert!(!validate("", "Service", &invalid, Some(&valid)).is_empty(), "{range}");
            assert!(validate("", "Service", &invalid, Some(&invalid)).is_empty(), "{range}");
        }
        for ranges in [json!("0.0.0.0/0"), json!([42]), json!([null])] {
            assert!(!validate("", "Service", &svc(ranges), None).is_empty());
        }
        let mut cluster_ip = valid;
        cluster_ip["spec"]["type"] = json!("ClusterIP");
        assert!(!validate("", "Service", &cluster_ip, None).is_empty());
        cluster_ip["spec"]["loadBalancerSourceRanges"] = json!([]);
        assert!(validate("", "Service", &cluster_ip, None).is_empty());
    }

    #[test]
    fn service_ports() {
        let svc = |spec: Value| json!({"metadata": {"name": "web"}, "spec": spec});
        assert!(validate("", "Service", &svc(json!({"ports": [{"port": 80, "targetPort": "http", "protocol": "TCP"}]})), None).is_empty());
        assert_eq!(validate("", "Service", &svc(json!({"type": "ClusterIP"})), None), vec!["spec.ports: Required value"]);
        assert!(validate("", "Service", &svc(json!({"clusterIP": "None"})), None).is_empty());
        assert_eq!(
            validate("", "Service", &svc(json!({"ports": [{"port": 70000, "targetPort": 70000, "protocol": "TCP"}]})), None),
            vec![
                "spec.ports[0].port: Invalid value: 70000: must be between 1 and 65535, inclusive",
                "spec.ports[0].targetPort: Invalid value: 70000: must be between 1 and 65535, inclusive",
            ]
        );
        assert_eq!(
            validate("", "Service", &svc(json!({"type": "Foo", "ports": [{"name": "a", "port": 80, "protocol": "TCP"}, {"port": 81, "protocol": "TCP"}]})), None),
            vec![
                "spec.ports[1].name: Required value",
                "spec.type: Unsupported value: \"Foo\": supported values: \"ClusterIP\", \"ExternalName\", \"LoadBalancer\", \"NodePort\"",
            ]
        );
    }

    #[test]
    fn job_manager_is_a_domain_prefixed_path_and_immutable() {
        let job = |manager: &str| json!({"metadata":{"name":"task"},"spec":{
            "managedBy":manager,"template":{"spec":{"restartPolicy":"Never","containers":[{"name":"a","image":"x"}]}}
        }});
        let old = job("example.org/team/jobs");
        assert!(validate("batch", "Job", &old, Some(&old)).is_empty());
        for bad in ["", "no-domain", "Upper/jobs", "example.org/", "example.org/a?b", &format!("d/{}", "x".repeat(62))] {
            assert!(validate("batch", "Job", &job(bad), None).iter().any(|e| e.starts_with("spec.managedBy:")));
        }
        let mut changed = job("kubernetes.io/job-controller");
        for manager in [json!("kubernetes.io/job-controller"), Value::Null] {
            changed["spec"]["managedBy"] = manager;
            assert_eq!(validate("batch", "Job", &changed, Some(&old)), ["spec.managedBy: field is immutable"]);
        }
    }

    #[test]
    fn job_restart_policies() {
        let job = |policy: &str| json!({"metadata": {"name": "j"}, "spec": {"template": {"spec": {"restartPolicy": policy, "containers": [{"name": "a", "image": "x"}]}}}});
        assert!(validate("batch", "Job", &job("Never"), None).is_empty());
        assert_eq!(
            validate("batch", "Job", &job("Always"), None),
            vec!["spec.template.spec.restartPolicy: Unsupported value: \"Always\": supported values: \"OnFailure\", \"Never\""]
        );
        let mut unset = job("");
        unset["spec"]["template"]["spec"].as_object_mut().unwrap().remove("restartPolicy");
        assert_eq!(
            validate("batch", "Job", &unset, None),
            vec!["spec.template.spec.restartPolicy: Required value: valid values: \"OnFailure\", \"Never\""]
        );
        let cron = json!({"metadata": {"name": "c"}, "spec": {"jobTemplate": job("Always")}});
        assert_eq!(validate("batch", "CronJob", &cron, None).len(), 1);
    }

    #[test]
    fn limit_range_defaults_and_bounds() {
        let lr = json!({"spec": {"limits": [{
            "type": "Container",
            "min": {"cpu": "50m", "memory": "100Mi"},
            "max": {"cpu": "500m", "memory": "500Mi"},
            "default": {"cpu": "500m", "memory": "500Mi"},
            "defaultRequest": {"cpu": "100m", "memory": "200Mi"},
        }]}});
        let mut pod = json!({"spec": {"containers": [{"name": "a", "resources": {"requests": {"memory": "150Mi"}, "limits": {"cpu": "300m"}}}]}});
        assert!(apply_limit_ranges(&mut pod, &[lr.clone()]).is_empty());
        assert_eq!(
            pod["spec"]["containers"][0]["resources"],
            json!({"requests": {"cpu": "300m", "memory": "150Mi"}, "limits": {"cpu": "300m", "memory": "500Mi"}})
        );
        let mut big = json!({"spec": {"containers": [{"name": "a", "resources": {"limits": {"cpu": "600m"}}}]}});
        assert!(!apply_limit_ranges(&mut big, &[lr.clone()]).is_empty());
        // A request above the defaulted limit fails pod validation instead.
        let mut over = json!({"spec": {"containers": [{"name": "a", "resources": {"requests": {"cpu": "600m"}}}]}});
        assert!(apply_limit_ranges(&mut over, &[lr]).is_empty());
        assert!(!validate("", "Pod", &over, None).is_empty());
    }

    #[test]
    fn policy_expressions_use_the_declarations_for_their_site() {
        let policy = json!({
            "metadata": {"name": "p"},
            "spec": {
                "variables": [
                    {"name": "first", "expression": "variables.later"},
                    {"name": "later", "expression": "object.metadata.name"}
                ],
                "matchConditions": [{"name": "condition", "expression": "variables.later == 'fixture'"}],
                "validations": [{"expression": "params != null", "messageExpression": "string(authorizer)"}]
            }
        });
        let errors = validate("admissionregistration.k8s.io", "ValidatingAdmissionPolicy", &policy, None);
        for (path, problem) in [
            ("variables[0].expression", "later"),
            ("matchConditions[0].expression", "variables"),
            ("validations[0].expression", "params"),
            ("validations[0].messageExpression", "authorizer"),
        ] {
            assert!(errors.iter().any(|e| e.contains(path) && e.contains(problem)), "{errors:?}");
        }
    }

    #[test]
    fn admission_rejects_dynamic_results_at_typed_sites() {
        let policy = json!({
            "metadata": {"name": "p"},
            "spec": {
                "matchConditions": [{"name": "condition", "expression": "object.metadata.labels.enabled"}],
                "validations": [{"expression": "object.metadata.labels.valid", "messageExpression": "object.metadata.name"}]
            }
        });
        let errors = validate("admissionregistration.k8s.io", "ValidatingAdmissionPolicy", &policy, None);
        for (path, ty) in [("matchConditions[0].expression", "bool"), ("validations[0].expression", "bool"), ("validations[0].messageExpression", "string")] {
            assert!(errors.iter().any(|e| e.contains(path) && e.contains(&format!("must evaluate to {ty} but got dyn"))), "{errors:?}");
        }
    }

    #[test]
    fn admission_semver_is_absent_until_the_expression_is_stored() {
        let hook = |expr: &str| {
            json!({
                "metadata": {"name": "hook.example.com"},
                "webhooks": [{"name": "hook.example.com", "matchConditions": [{"name": "in", "expression": expr}]}]
            })
        };
        let fresh = validate("admissionregistration.k8s.io", "ValidatingWebhookConfiguration", &hook("isSemver('1.2.3')"), None);
        assert!(fresh.iter().any(|err| err.contains("undeclared reference to 'isSemver'")), "{fresh:?}");
        let normalized = validate("admissionregistration.k8s.io", "ValidatingWebhookConfiguration", &hook("isSemver('v1', true)"), None);
        assert!(normalized.iter().any(|err| err.contains("undeclared reference to 'isSemver'")), "{normalized:?}");
        let stored = hook("isSemver('v1', true)");
        assert!(validate("admissionregistration.k8s.io", "ValidatingWebhookConfiguration", &stored, Some(&stored)).is_empty());
        let bind = validate("admissionregistration.k8s.io", "ValidatingWebhookConfiguration", &hook("cel.bind(x, true, x)"), None);
        assert!(bind.iter().any(|err| err.contains("undeclared reference to 'cel'")), "{bind:?}");

        let policy = json!({
            "metadata": {"name": "p"},
            "spec": {"validations": [{"expression": "isSemver('v1', true)", "messageExpression": "'ok'"}]}
        });
        let created = validate("admissionregistration.k8s.io", "ValidatingAdmissionPolicy", &policy, None);
        assert!(created.iter().any(|err| err.contains("validations[0].expression") && err.contains("undeclared reference to 'isSemver'")), "{created:?}");
        assert!(validate("admissionregistration.k8s.io", "ValidatingAdmissionPolicy", &policy, Some(&policy)).is_empty());
        let moved = json!({
            "metadata": {"name": "p"},
            "spec": {"validations": [{"expression": "true", "messageExpression": "isSemver('v1', true)"}]}
        });
        let errs = validate("admissionregistration.k8s.io", "ValidatingAdmissionPolicy", &moved, Some(&policy));
        assert!(errs.iter().any(|err| err.contains("messageExpression") && err.contains("undeclared reference to 'isSemver'")), "{errs:?}");
    }
}
