//! Versioned DRA object views. The driver and allocator still use the v1beta1
//! layout. New writes use the stable layout, and WAL entries are converted as
//! they are read, including old resource versions in watch history.

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

use crate::kube::{cel::lib, defaults, registry::ResourceType};

use super::{GROUP, list, s};

const EXACT_FIELDS: &[&str] = &[
    "deviceClassName",
    "selectors",
    "allocationMode",
    "count",
    "adminAccess",
    "tolerations",
    "capacity",
    "derivedAttributes",
];

const BASIC_FIELDS: &[&str] = &[
    "attributes",
    "capacity",
    "consumesCounters",
    "nodeName",
    "nodeSelector",
    "allNodes",
    "taints",
    "bindsToNode",
    "bindingConditions",
    "bindingFailureConditions",
    "allowMultipleAllocations",
    "nodeAllocatableResources",
];

pub(crate) fn versioned(rt: &ResourceType) -> bool {
    !rt.custom && rt.group == GROUP
}

fn claim_spec_path(kind: &str) -> Option<&'static str> {
    match kind {
        "ResourceClaim" => Some("/spec"),
        "ResourceClaimTemplate" => Some("/spec/spec"),
        _ => None,
    }
}

fn array_mut<'a>(object: &'a mut Value, path: &str) -> impl Iterator<Item = &'a mut Value> {
    object
        .pointer_mut(path)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
}

fn move_fields(source: &mut Map<String, Value>, target: &mut Map<String, Value>, fields: &[&str]) {
    for &field in fields {
        if let Some(value) = source.remove(field).filter(|v| !v.is_null()) {
            target.entry(field).or_insert(value);
        }
    }
}

pub(crate) fn convert(kind: &str, version: &str, mut object: Value) -> Value {
    let beta = version == "v1beta1";
    let was_beta =
        object["apiVersion"].is_null() || object["apiVersion"] == "resource.k8s.io/v1beta1";
    if beta != was_beta {
        if let Some(spec) = claim_spec_path(kind).and_then(|path| object.pointer_mut(path)) {
            for request in array_mut(spec, "/devices/requests").filter_map(Value::as_object_mut) {
                if beta {
                    if let Some(Value::Object(mut exact)) = request.remove("exactly") {
                        move_fields(&mut exact, request, EXACT_FIELDS);
                    }
                } else {
                    let mut exact = Map::new();
                    move_fields(request, &mut exact, EXACT_FIELDS);
                    for (field, zero) in [
                        ("deviceClassName", json!("")),
                        ("allocationMode", json!("")),
                        ("count", json!(0)),
                    ] {
                        if exact.get(field) == Some(&zero) {
                            exact.remove(field);
                        }
                    }
                    if !exact.is_empty() {
                        request.entry("exactly").or_insert(Value::Object(exact));
                    }
                }
            }
        } else if kind == "ResourceSlice" {
            if !beta && let Some(spec) = object.get_mut("spec").and_then(Value::as_object_mut) {
                if spec.get("nodeName").is_some_and(|value| value == "") {
                    spec.remove("nodeName");
                }
                if spec.get("allNodes").is_some_and(|value| value == false) {
                    spec.remove("allNodes");
                }
            }
            for device in array_mut(&mut object, "/spec/devices").filter_map(Value::as_object_mut) {
                if beta {
                    let mut basic = Map::new();
                    move_fields(device, &mut basic, BASIC_FIELDS);
                    device.entry("basic").or_insert(Value::Object(basic));
                } else if let Some(Value::Object(mut basic)) = device.remove("basic") {
                    move_fields(&mut basic, device, BASIC_FIELDS);
                }
            }
        }
    }
    object["apiVersion"] = json!(format!("{GROUP}/{version}"));
    if let Some(spec) = claim_spec_path(kind).and_then(|path| object.pointer_mut(path)) {
        // Old beta WAL entries may predate request defaulting.
        defaults::dra_claim_spec(spec, beta);
    }
    object
}

pub(crate) fn serve_as(rt: &ResourceType, object: Value) -> Value {
    let mut object = convert(&rt.kind, &rt.version, object);
    if rt.version == "v1" && rt.has_status && object["status"].is_null() {
        object["status"] = json!({});
    }
    object
}

pub(crate) fn canonical(rt: &ResourceType, mut object: Value) -> Value {
    object["apiVersion"] = json!(rt.api_version());
    convert(&rt.kind, "v1", object)
}

fn timestamp() -> Value {
    json!(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn default_taint(taint: &mut Value) {
    if let Some(taint) = taint.as_object_mut()
        && taint.get("timeAdded").is_none_or(Value::is_null)
    {
        taint.insert("timeAdded".into(), timestamp());
    }
}

pub(crate) fn defaults(rt: &ResourceType, obj: &mut Value, old: Option<&Value>) {
    let beta = rt.version == "v1beta1";
    if let Some(spec) = claim_spec_path(&rt.kind).and_then(|path| obj.pointer_mut(path)) {
        defaults::dra_claim_spec(spec, beta);
    }
    match rt.kind.as_str() {
        "DeviceTaintRule" => {
            if let Some(taint) = obj.pointer_mut("/spec/taint") {
                default_taint(taint);
                if let Some(old) = old.and_then(|old| old.pointer("/spec/taint"))
                    && taint.get("effect") != old.get("effect")
                    && taint.get("timeAdded") == old.get("timeAdded")
                {
                    taint["timeAdded"] = timestamp();
                }
            }
        }
        "ResourceSlice" => {
            for device in array_mut(obj, "/spec/devices") {
                let path = if beta { "/basic/taints" } else { "/taints" };
                for taint in array_mut(device, path) {
                    default_taint(taint);
                }
            }
        }
        _ => {}
    }
}

/// Applies generation only once against the original spec, after defaulting.
pub(crate) fn set_generation(rt: &ResourceType, obj: &mut Value, old: Option<&Value>) {
    if matches!(
        rt.kind.as_str(),
        "DeviceClass" | "DeviceTaintRule" | "ResourceSlice"
    ) {
        let generation = old.map_or(1, |old| {
            old["metadata"]["generation"].as_i64().unwrap_or(0)
                + i64::from(old.get("spec") != obj.get("spec"))
        });
        obj["metadata"]["generation"] = json!(generation);
    }
}

fn values(obj: &Value, path: &str) -> bool {
    obj.pointer(path).is_some_and(|value| !value.is_null())
}

fn pool_name(value: &str) -> bool {
    value.len() <= 253
        && value
            .split('/')
            .all(|part| lib::is_dns1123_subdomain(part).is_empty())
}

fn driver_name(value: &str) -> bool {
    value.len() <= 63 && lib::is_dns1123_subdomain(&value.to_ascii_lowercase()).is_empty()
}

fn request_name(value: &str) -> bool {
    lib::is_dns1123_label(value).is_empty()
}

fn valid_timestamp(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|value| DateTime::parse_from_rfc3339(value).is_ok())
}

fn validate_taint_rule(obj: &Value, old: Option<&Value>, errors: &mut Vec<String>) {
    let taint = &obj["spec"]["taint"];
    if !lib::is_qualified_name(s(taint, "/key")).is_empty() {
        errors.push("spec.taint.key: must be a valid label name".into());
    }
    if !lib::is_label_value(s(taint, "/value")).is_empty() {
        errors.push("spec.taint.value: must be a valid label value".into());
    }
    if !matches!(s(taint, "/effect"), "None" | "NoSchedule" | "NoExecute")
        && old.is_none_or(|old| taint.get("effect") != old.pointer("/spec/taint/effect"))
    {
        errors.push("spec.taint.effect: must be None, NoSchedule, or NoExecute".into());
    }
    if taint
        .get("timeAdded")
        .is_some_and(|time| !valid_timestamp(time))
    {
        errors.push("spec.taint.timeAdded: must be an RFC 3339 timestamp".into());
    }
    let selector = &obj["spec"]["deviceSelector"];
    for (field, valid) in [
        ("driver", driver_name as fn(&str) -> bool),
        ("pool", pool_name),
        ("device", request_name),
    ] {
        if let Some(value) = selector.get(field).filter(|value| !value.is_null())
            && !value.as_str().is_some_and(valid)
        {
            errors.push(format!("spec.deviceSelector.{field}: invalid name"));
        }
    }
}

pub(crate) fn validate_taint_status(obj: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if let Some(status) = obj.get("status").filter(|status| !status.is_null()) {
        if !status.is_object() {
            errors.push("status: must be an object".into());
        }
        if status
            .get("conditions")
            .is_some_and(|v| !v.is_null() && !v.is_array())
        {
            errors.push("status.conditions: must be an array".into());
        }
    }
    let conditions = list(obj, "/status/conditions");
    if conditions.len() > 8 {
        errors.push("status.conditions: must have at most 8 conditions".into());
    }
    let mut types = BTreeSet::new();
    for (index, condition) in conditions.iter().enumerate() {
        let at = format!("status.conditions[{index}]");
        let ty = s(condition, "/type");
        if !lib::is_qualified_name(ty).is_empty() || !types.insert(ty) {
            errors.push(format!("{at}.type: must be a unique qualified name"));
        }
        if !matches!(s(condition, "/status"), "True" | "False" | "Unknown") {
            errors.push(format!("{at}.status: must be True, False, or Unknown"));
        }
        if condition
            .get("observedGeneration")
            .is_some_and(|v| !v.is_null() && v.as_u64().is_none())
        {
            errors.push(format!(
                "{at}.observedGeneration: must be a nonnegative integer"
            ));
        }
        if !valid_timestamp(&condition["lastTransitionTime"]) {
            errors.push(format!(
                "{at}.lastTransitionTime: must be an RFC 3339 timestamp"
            ));
        }
        let reason = s(condition, "/reason");
        let mut bytes = reason.bytes();
        if reason.len() > 1024
            || !bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
            || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b',' | b':'))
            || !reason.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        {
            errors.push(format!("{at}.reason: must be a valid condition reason"));
        }
        if s(condition, "/message").len() > 32768 {
            errors.push(format!("{at}.message: must have at most 32768 bytes"));
        }
    }
    errors
}

fn validate_slice(obj: &Value, old: Option<&Value>, errors: &mut Vec<String>) {
    let spec = &obj["spec"];
    if spec
        .get("devices")
        .is_some_and(|value| !value.is_null() && !value.is_array())
    {
        errors.push("spec.devices: must be an array".into());
    }
    if !driver_name(s(spec, "/driver")) {
        errors.push("spec.driver: must be a valid driver name".into());
    }
    if !pool_name(s(spec, "/pool/name")) {
        errors.push("spec.pool.name: must be a valid pool name".into());
    }
    if spec
        .pointer("/pool/resourceSliceCount")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        == 0
    {
        errors.push("spec.pool.resourceSliceCount: must be positive".into());
    }
    if let Some(generation) = spec.pointer("/pool/generation")
        && !generation.is_null()
        && generation.as_u64().is_none()
    {
        errors.push("spec.pool.generation: must be a nonnegative integer".into());
    }
    if [
        "/nodeName",
        "/nodeSelector",
        "/allNodes",
        "/perDeviceNodeSelection",
    ]
    .iter()
    .filter(|path| values(spec, path))
    .count()
        != 1
    {
        errors.push("spec: exactly one of nodeName, nodeSelector, allNodes, or perDeviceNodeSelection is required".into());
    }
    if values(spec, "/nodeName") && !lib::is_dns1123_subdomain(s(spec, "/nodeName")).is_empty() {
        errors.push("spec.nodeName: must be a valid node name".into());
    }
    for field in ["allNodes", "perDeviceNodeSelection"] {
        if spec
            .get(field)
            .is_some_and(|value| !value.is_null() && value != true)
        {
            errors.push(format!("spec.{field}: must be unset or true"));
        }
    }
    if let Some(selector) = spec.get("nodeSelector").filter(|v| !v.is_null())
        && list(selector, "/nodeSelectorTerms").len() != 1
    {
        errors.push("spec.nodeSelector.nodeSelectorTerms: must have exactly one term".into());
    }
    for path in ["/driver", "/pool/name", "/nodeName"] {
        if old.is_some_and(|old| old["spec"].pointer(path) != spec.pointer(path)) {
            errors.push(format!(
                "spec{}: field is immutable",
                path.replace('/', ".")
            ));
        }
    }
    if values(spec, "/sharedCounters") && values(spec, "/devices") {
        errors.push("spec: only one of sharedCounters or devices is allowed".into());
    }
    let mut names = BTreeSet::new();
    for (i, device) in list(spec, "/devices").iter().enumerate() {
        let name = s(device, "/name");
        if !request_name(name) || !names.insert(name) {
            errors.push(format!(
                "spec.devices[{i}].name: must be a unique valid device name"
            ));
        }
    }
}

fn validate_request(request: &Value, path: &str, errors: &mut Vec<String>) {
    if !lib::is_dns1123_subdomain(s(request, "/deviceClassName")).is_empty() {
        errors.push(format!(
            "{path}.deviceClassName: must be a valid class name"
        ));
    }
    let count = request.get("count").and_then(Value::as_i64).unwrap_or(0);
    match s(request, "/allocationMode") {
        "ExactCount" if count > 0 => {}
        "All" if count == 0 => {}
        "ExactCount" | "All" => {
            errors.push(format!("{path}.count: invalid count for allocation mode"))
        }
        _ => errors.push(format!("{path}.allocationMode: must be ExactCount or All")),
    }
}

fn validate_claim_spec(spec: &Value, path: &str, errors: &mut Vec<String>) {
    if spec
        .pointer("/devices/requests")
        .is_some_and(|value| !value.is_null() && !value.is_array())
    {
        errors.push(format!("{path}.devices.requests: must be an array"));
    }
    let requests = list(spec, "/devices/requests");
    if requests.len() > 32 {
        errors.push(format!(
            "{path}.devices.requests: must have at most 32 requests"
        ));
    }
    let mut names = BTreeSet::new();
    for (i, request) in requests.iter().enumerate() {
        let at = format!("{path}.devices.requests[{i}]");
        let name = s(request, "/name");
        if !request_name(name) || !names.insert(name) {
            errors.push(format!("{at}.name: must be a unique valid request name"));
        }
        let subs = list(request, "/firstAvailable");
        let exactly = values(request, "/exactly");
        if exactly == !subs.is_empty() {
            errors.push(format!(
                "{at}: exactly one of exactly or firstAvailable is required"
            ));
        }
        if exactly {
            validate_request(&request["exactly"], &format!("{at}.exactly"), errors);
        }
        if subs.len() > 8 {
            errors.push(format!(
                "{at}.firstAvailable: must have at most 8 subrequests"
            ));
        }
        let mut names = BTreeSet::new();
        for (j, sub) in subs.iter().enumerate() {
            let name = s(sub, "/name");
            let at = format!("{at}.firstAvailable[{j}]");
            if !request_name(name) || !names.insert(name) {
                errors.push(format!("{at}.name: must be a unique valid subrequest name"));
            }
            validate_request(sub, &at, errors);
        }
    }
}

pub(crate) fn validate_spec(rt: &ResourceType, obj: &Value, old: Option<&Value>) -> Vec<String> {
    let mut errors = Vec::new();
    // Keep accepting the older driver's input and ratchet previously stored
    // specs. Both API versions always run the existing CEL validation.
    if rt.version != "v1" || old.is_some_and(|old| old.get("spec") == obj.get("spec")) {
        return errors;
    }
    match rt.kind.as_str() {
        "DeviceTaintRule" => validate_taint_rule(obj, old, &mut errors),
        "ResourceSlice" => {
            validate_slice(obj, old, &mut errors);
            if let Some(old) = old {
                let mut previous = Vec::new();
                validate_slice(old, None, &mut previous);
                errors.retain(|error| !previous.contains(error));
            }
        }
        "ResourceClaim" => validate_claim_spec(&obj["spec"], "spec", &mut errors),
        "ResourceClaimTemplate" => {
            validate_claim_spec(&obj["spec"]["spec"], "spec.spec", &mut errors)
        }
        _ => {}
    }
    errors
}

fn device_id(device: &Value) -> (&str, &str, &str, Option<&str>) {
    (
        s(device, "/driver"),
        s(device, "/pool"),
        s(device, "/device"),
        device["shareID"].as_str(),
    )
}

const RESULTS: &str = "/status/allocation/devices/results";
const RESERVED: &str = "/status/reservedFor";

pub(crate) fn prepare_claim_status(obj: &mut Value, old: &Value) {
    if let Some(current) = obj
        .pointer_mut("/status/allocation")
        .filter(|v| v.is_object())
    {
        let default_tolerations = |allocation: &mut Value| {
            for result in array_mut(allocation, "/devices/results").filter_map(Value::as_object_mut)
            {
                defaults::dra_request_toleration_defaults(result);
            }
        };
        if let Some(prior) = old.pointer("/status/allocation").filter(|v| v.is_object()) {
            // Typed clients omit empty config and request lists written by
            // the allocator. Compare those fields semantically, then keep
            // the exact stored allocation for validation and authorization.
            let equivalent = |mut allocation: Value| {
                let omit_empty = |map: &mut Map<String, Value>, key: &str| {
                    if matches!(map.get(key), Some(Value::Array(items)) if items.is_empty()) {
                        map.remove(key);
                    }
                };
                for config in
                    array_mut(&mut allocation, "/devices/config").filter_map(Value::as_object_mut)
                {
                    omit_empty(config, "requests");
                }
                if let Some(devices) = allocation.get_mut("devices").and_then(Value::as_object_mut)
                {
                    omit_empty(devices, "config");
                }
                if allocation
                    .get("devices")
                    .is_none_or(|v| v.is_null() || v.as_object().is_some_and(Map::is_empty))
                {
                    allocation.as_object_mut().unwrap().remove("devices");
                }
                default_tolerations(&mut allocation);
                allocation
            };
            if current != prior && equivalent(current.clone()) == equivalent(prior.clone()) {
                current.clone_from(prior);
            }
        } else {
            default_tolerations(current);
        }
    }
    if !values(obj, "/status/allocation") && values(old, "/status/allocation") {
        let formerly_allocated: BTreeSet<_> = list(old, RESULTS).iter().map(device_id).collect();
        if let Some(devices) = obj
            .pointer_mut("/status/devices")
            .and_then(Value::as_array_mut)
        {
            devices.retain(|device| !formerly_allocated.contains(&device_id(device)));
        }
    }
}

pub(crate) fn validate_claim_status(obj: &Value, old: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if obj.pointer("/status/allocation").is_some_and(|value| {
        !value.is_null() && !value.is_object() && Some(value) != old.pointer("/status/allocation")
    }) {
        errors.push("status.allocation: must be an object".into());
    }
    for (path, field) in [
        (RESERVED, "status.reservedFor"),
        (RESULTS, "status.allocation.devices.results"),
        ("/status/devices", "status.devices"),
    ] {
        if obj.pointer(path).is_some_and(|value| {
            !value.is_null() && !value.is_array() && Some(value) != old.pointer(path)
        }) {
            errors.push(format!("{field}: must be an array"));
        }
    }
    let reservations = list(obj, RESERVED);
    if obj.pointer(RESERVED) != old.pointer(RESERVED) {
        if reservations.len() > 256 {
            errors.push("status.reservedFor: must have at most 256 consumers".into());
        }
        let mut consumers = BTreeSet::new();
        for (i, consumer) in reservations.iter().enumerate() {
            if ["/resource", "/name", "/uid"]
                .iter()
                .any(|field| s(consumer, field).is_empty())
                || !consumers.insert(s(consumer, "/uid"))
            {
                errors.push(format!(
                    "status.reservedFor[{i}]: resource, name and unique uid are required"
                ));
            }
        }
    }
    let results = list(obj, RESULTS);
    if !values(old, "/status/allocation") {
        let requests = list(obj, "/spec/devices/requests");
        let reference_exists = |name: &str| -> bool {
            let (name, sub) = name
                .split_once('/')
                .map_or((name, None), |(r, s)| (r, Some(s)));
            requests.iter().any(|request| {
                s(request, "/name") == name
                    && sub.is_none_or(|sub| {
                        list(request, "/firstAvailable")
                            .iter()
                            .any(|r| s(r, "/name") == sub)
                    })
            })
        };
        for (i, result) in results.iter().enumerate() {
            let at = format!("status.allocation.devices.results[{i}]");
            let (driver, pool, device, _) = device_id(result);
            if !reference_exists(s(result, "/request")) {
                errors.push(format!("{at}.request: must reference a claim request"));
            }
            if !driver_name(driver) || !pool_name(pool) || !request_name(device) {
                errors.push(format!("{at}: must name a valid driver, pool and device"));
            }
        }
        let configs = list(obj, "/status/allocation/devices/config");
        if configs.len() > 64 {
            errors.push("status.allocation.devices.config: must have at most 64 entries".into());
        }
        for (i, config) in configs.iter().enumerate() {
            let at = format!("status.allocation.devices.config[{i}]");
            if !matches!(s(config, "/source"), "FromClass" | "FromClaim") {
                errors.push(format!("{at}.source: must be FromClass or FromClaim"));
            }
            if list(config, "/requests")
                .iter()
                .any(|name| !name.as_str().is_some_and(reference_exists))
            {
                errors.push(format!("{at}.requests: must reference claim requests"));
            }
        }
    }
    if obj.pointer("/status/devices") != old.pointer("/status/devices") {
        let allocated: BTreeSet<_> = results.iter().map(device_id).collect();
        let mut reported = BTreeSet::new();
        for (i, device) in list(obj, "/status/devices").iter().enumerate() {
            let id = device_id(device);
            if !allocated.contains(&id) || !reported.insert(id) {
                errors.push(format!(
                    "status.devices[{i}]: must report an allocated device only once"
                ));
            }
        }
    }
    errors
}

pub(crate) fn changed_status_drivers<'a>(obj: &'a Value, old: &'a Value) -> BTreeSet<&'a str> {
    let old_devices = list(old, "/status/devices");
    let new_devices = list(obj, "/status/devices");
    let mut drivers = BTreeSet::new();
    for (a, b) in [(old_devices, new_devices), (new_devices, old_devices)] {
        for device in a.iter().filter(|device| !b.contains(device)) {
            drivers.insert(s(device, "/driver"));
        }
    }
    drivers
}

pub(crate) fn allocated_node(obj: &Value) -> Option<&str> {
    let [term] = list(obj, "/status/allocation/nodeSelector/nodeSelectorTerms") else {
        return None;
    };
    let [field] = list(term, "/matchFields") else {
        return None;
    };
    let [value] = list(field, "/values") else {
        return None;
    };
    if !list(term, "/matchExpressions").is_empty()
        || s(field, "/key") != "metadata.name"
        || s(field, "/operator") != "In"
    {
        return None;
    }
    value.as_str().filter(|node| !node.is_empty())
}

pub(crate) fn new_admin_field(
    rt: &ResourceType,
    obj: &Value,
    old: Option<&Value>,
    status: bool,
) -> Option<String> {
    let admin_access = |request: &Value| request["adminAccess"] == true;
    if status {
        if old.is_some_and(|old| list(old, RESULTS).iter().any(admin_access)) {
            return None;
        }
        let i = list(obj, RESULTS).iter().position(admin_access)?;
        return Some(format!("status.allocation.devices.results[{i}].adminAccess"));
    }
    if old.is_some() {
        return None;
    }
    let spec = obj.pointer(claim_spec_path(&rt.kind)?)?;
    let i = list(spec, "/devices/requests").iter().position(|request| {
        if rt.version == "v1beta1" {
            admin_access(request)
        } else {
            admin_access(&request["exactly"])
        }
    })?;
    // The upstream field cause is relative to the claim spec, including
    // for templates and versions that nest the option under exactly.
    Some(format!("spec.devices.requests[{i}].adminAccess"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{
        controllers::dra::CLAIMS,
        rbac::{self, Mode, UserInfo},
        server::{ApiState, Req, route},
    };
    use hyper::{Method, StatusCode};
    use std::sync::Arc;

    #[test]
    fn dra_admin_access_denial_identifies_the_request_and_namespace_label() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for (ns, label) in [("ordinary", "false"), ("privileged", "true")] {
            api.create_object("", "namespaces", None, json!({
                "metadata":{"name":ns,"labels":{"resource.kubernetes.io/admin-access":label}}
            }))?;
        }
        let spec = json!({"devices":{"requests":[
            {"name":"ordinary","exactly":{"deviceClassName":"gpu"}},
            {"name":"admin","exactly":{"deviceClassName":"gpu","adminAccess":true}}
        ]}});
        for (resource, body) in [(CLAIMS, spec.clone()), ("resourceclaimtemplates", json!({"spec":spec}))] {
            let object = json!({"metadata":{"name":"devices"},"spec":body});
            let denied = api.create_object(GROUP, resource, Some("ordinary"), object.clone()).unwrap_err();
            assert_eq!(denied.code, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(denied.message.contains(concat!(
                "spec.devices.requests[1].adminAccess: Forbidden: admin access to devices requires ",
                "the `resource.kubernetes.io/admin-access: true` label on the containing namespace"
            )), "{denied}");
            assert!(api.get_object(GROUP, resource, "ordinary", "devices").is_none());
            api.create_object(GROUP, resource, Some("privileged"), object)?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn dra_typed_device_status_preserves_allocation_and_driver_permissions()
    -> anyhow::Result<()> {
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        state.set_authorization_mode(Mode::Rbac);
        let api = Arc::new(state);
        for (account, verb) in [
            ("plugin", "associated-node:update"),
            ("controller", "arbitrary-node:update"),
        ] {
            api.create_object(rbac::GROUP, "roles", Some("default"), json!({
                "metadata":{"name":account},
                "rules":[
                    {"apiGroups":[GROUP],"resources":["resourceclaims/status"],"verbs":["update"]},
                    {"apiGroups":[GROUP],"resources":["resourceclaims/driver"],"verbs":[verb],"resourceNames":["gpu.example.com"]}
                ]
            }))?;
            api.create_object(
                rbac::GROUP,
                "rolebindings",
                Some("default"),
                json!({
                    "metadata":{"name":account},
                    "roleRef":{"apiGroup":rbac::GROUP,"kind":"Role","name":account},
                    "subjects":[{"kind":"ServiceAccount","name":account,"namespace":"default"}]
                }),
            )?;
        }
        let request = |claim: &Value, account: &str, node: Option<&str>| {
            let mut user = UserInfo {
                username: format!("system:serviceaccount:default:{account}"),
                ..Default::default()
            };
            if let Some(node) = node {
                user.extra.insert(
                    "authentication.kubernetes.io/node-name".into(),
                    vec![node.into()],
                );
            }
            let mut req = Req::for_test(
                Method::PUT,
                "",
                "application/json",
                &serde_json::to_vec(claim).unwrap(),
            );
            req.user = Some(user.authenticated());
            req
        };
        for (name, term) in [
            (
                "local",
                json!({"matchFields":[{"key":"metadata.name","operator":"In","values":["worker"]}]}),
            ),
            (
                "network",
                json!({"matchExpressions":[{"key":"kubernetes.io/hostname","operator":"In","values":["worker"]}]}),
            ),
        ] {
            let path = format!("/apis/{GROUP}/v1/namespaces/default/resourceclaims/{name}/status");
            let mut claim = api.create_object(GROUP, CLAIMS, Some("default"), json!({
                "metadata":{"name":name},
                "spec":{"devices":{"requests":[{"name":"req","exactly":{"deviceClassName":"gpu"}}]}}
            }))?;
            let allocation = json!({
                "nodeSelector":{"nodeSelectorTerms":[term]},
                "devices":{
                    "results":[{"request":"req","driver":"gpu.example.com","pool":"pool","device":"gpu"}],
                    "config":[{"source":"FromClaim","requests":[],"opaque":{"driver":"gpu.example.com","parameters":{"requests":[]}}}]
                }
            });
            claim["status"]["allocation"] = allocation.clone();
            claim["status"]["reservedFor"] =
                json!([{"name":"worker-pod","resource":"pods","uid":"uid"}]);
            let old = api.update_status(GROUP, CLAIMS, claim)?;
            let mut update = old.clone();
            // client-go omits the empty request list when writing the typed claim back.
            update["status"]["allocation"]["devices"]["config"][0]
                .as_object_mut()
                .unwrap()
                .remove("requests");
            update["status"]["devices"] =
                json!([{"driver":"gpu.example.com","pool":"pool","device":"gpu","data":{"a":"b"}}]);

            let mut changed = update.clone();
            changed["status"]["allocation"]["devices"]["config"][0]["opaque"]["parameters"] =
                json!({});
            let denied = route(&api, &path, &request(&changed, "controller", None), None)
                .await
                .expect_err("opaque config changed");
            assert!(denied.message.contains("field is immutable"), "{denied}");

            let mut unreserved = update.clone();
            unreserved["status"]["reservedFor"] = json!([]);
            let denied = route(&api, &path, &request(&unreserved, "controller", None), None)
                .await
                .expect_err("binding changed");
            assert!(
                denied.message.contains("resourceclaims/binding"),
                "{denied}"
            );

            let node = if name == "local" { "other" } else { "worker" };
            let denied = route(&api, &path, &request(&update, "plugin", Some(node)), None)
                .await
                .expect_err("unassociated driver");
            assert_eq!(denied.code, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(
                denied.message.contains("cannot arbitrary-node:update"),
                "{denied}"
            );
            assert_eq!(api.get_object(GROUP, CLAIMS, "default", name).unwrap(), old);

            let req = if name == "local" {
                request(&update, "plugin", Some("worker"))
            } else {
                request(&update, "controller", None)
            };
            let response = route(&api, &path, &req, None).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let stored = api.get_object(GROUP, CLAIMS, "default", name).unwrap();
            assert_eq!(stored["status"]["allocation"], allocation);
            assert_eq!(
                stored["status"]["reservedFor"],
                old["status"]["reservedFor"]
            );
            assert_eq!(stored["status"]["devices"], update["status"]["devices"]);
        }
        Ok(())
    }

    #[test]
    fn dra_typed_allocation_omits_empty_config_but_keeps_scoped_requests() {
        let claim = |devices: Value| json!({"status":{"allocation":{"devices":devices}}});
        let old = claim(json!({"config":[]}));
        let mut update = claim(json!({}));
        prepare_claim_status(&mut update, &old);
        assert_eq!(update, old);

        let old = claim(json!({"config":[{"requests":["gpu"]}]}));
        let mut update = claim(json!({"config":[{}]}));
        prepare_claim_status(&mut update, &old);
        assert_ne!(update, old);
    }
}
