//! Scheduling and lifetime of DRA device allocations.

pub(crate) mod api;

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::util::{self, s};
use crate::kube::cel::{self, Val};
use crate::kube::server::{ApiError, ApiState};
use crate::kube::store::{ObjectKey, Store};

pub(crate) const GROUP: &str = "resource.k8s.io";
pub(crate) const NODE_ENABLED: &str = "resource.litek8s.dev/dra-node";
pub(crate) const CLAIMS: &str = "resourceclaims";
pub(crate) const POD_PROTECTION: &str = "resource.litek8s.dev/dra-pod-cleanup";
pub(crate) const NAMESPACE_PROTECTION: &str = "resource.litek8s.dev/dra-namespace-cleanup";
const CLAIM_PROTECTION: &str = "resource.kubernetes.io/delete-protection";
pub(crate) const MAX_CLAIM_RESULTS: usize = 32;
const MAX_SEARCH_STEPS: usize = 10_000;

fn list<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    v.pointer(path)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn has_claims(pod: &Value) -> bool {
    !list(pod, "/spec/resourceClaims").is_empty()
}

/// A template may explicitly produce no claim. Missing or ambiguous status
/// still requires resolution, and a direct reference always takes precedence.
fn skipped_template_status<'a>(pod: &'a Value, entry: &Value) -> Option<&'a Value> {
    if s(entry, "/resourceClaimTemplateName").is_empty() || !entry["resourceClaimName"].is_null() {
        return None;
    }
    let mut matching = list(pod, "/status/resourceClaimStatuses")
        .iter()
        .filter(|status| status["name"] == entry["name"]);
    let status = matching.next()?;
    (status["resourceClaimName"].is_null() && matching.next().is_none()).then_some(status)
}

fn required_claims(pod: &Value) -> impl Iterator<Item = &Value> {
    list(pod, "/spec/resourceClaims")
        .iter()
        .filter(|entry| skipped_template_status(pod, entry).is_none())
}

pub(crate) fn needs_allocation(pod: &Value) -> bool {
    required_claims(pod).next().is_some()
}

/// A change to status after assignment cannot bypass preparation of an
/// existing allocation. The node still needs its verified claim contexts.
pub(crate) fn needs_preparation(pod: &Value) -> bool {
    has_claims(pod) && (pod_protected(pod) || needs_allocation(pod))
}

fn claim_name<'a>(pod: &'a Value, entry: &'a Value) -> Option<&'a str> {
    if let Some(name) = entry.get("resourceClaimName").and_then(Value::as_str) {
        return Some(name);
    }
    list(pod, "/status/resourceClaimStatuses")
        .iter()
        .find(|status| status["name"] == entry["name"])
        .and_then(|status| status.get("resourceClaimName").and_then(Value::as_str))
}

pub(crate) fn claim_names(pod: &Value) -> impl Iterator<Item = &str> {
    list(pod, "/spec/resourceClaims")
        .iter()
        .filter_map(|entry| claim_name(pod, entry))
}

pub(crate) fn validate_external_binding(pod: &Value) -> Result<(), String> {
    if has_claims(pod) {
        return Err("a Pod with ResourceClaims must be bound by the DRA scheduler".into());
    }
    Ok(())
}

pub(crate) fn validate_pod(pod: &Value, old: Option<&Value>, enabled: bool) -> Result<(), String> {
    let path = "/spec/resourceClaims";
    if !has_claims(pod) && old.is_none_or(|old| !has_claims(old)) {
        return Ok(());
    }
    if !enabled {
        return Err("Dynamic Resource Allocation is disabled".into());
    }
    let entries = list(pod, path);
    if old.is_some_and(|old| list(old, path) != entries) {
        return Err("spec.resourceClaims is immutable".into());
    }
    if !s(pod, "/spec/nodeName").is_empty()
        && !pod_protected(pod)
        && match old {
            // Direct claims always require node preparation. A preassigned
            // Pod stays Pending without a verified allocation. Templates
            // require the scheduler to resolve the claim or its nil status.
            None => entries.iter().any(|entry| s(entry, "/resourceClaimName").is_empty()),
            Some(old) => s(old, "/spec/nodeName") != s(pod, "/spec/nodeName") && needs_allocation(old),
        }
    {
        validate_external_binding(pod)?;
    }
    let mut aliases = BTreeSet::new();
    if entries.len() > 32 {
        return Err("spec.resourceClaims has more than 32 entries".into());
    }
    for entry in entries {
        let alias = s(entry, "/name");
        let dns_label = |name: &str| {
            !name.is_empty()
                && name.len() <= 63
                && name.as_bytes()[0].is_ascii_alphanumeric()
                && name.as_bytes()[name.len() - 1].is_ascii_alphanumeric()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        };
        if !dns_label(alias) || !aliases.insert(alias) {
            return Err("spec.resourceClaims requires unique DNS label names".into());
        }
        if s(entry, "/resourceClaimName").is_empty()
            == s(entry, "/resourceClaimTemplateName").is_empty()
        {
            return Err(
                "spec.resourceClaims requires exactly one claim or template reference".into(),
            );
        }
    }
    for containers in ["/spec/containers", "/spec/initContainers"] {
        for container in list(pod, containers) {
            for claim in list(container, "/resources/claims") {
                if !aliases.contains(s(claim, "/name")) {
                    return Err(
                        "container resources.claims references an undefined Pod ResourceClaim"
                            .into(),
                    );
                }
            }
        }
    }
    Ok(())
}

fn has_finalizer(obj: &Value, finalizer: &str) -> bool {
    list(obj, "/metadata/finalizers")
        .iter()
        .any(|entry| entry == finalizer)
}

fn add_finalizer(obj: &mut Value, finalizer: &str) {
    if !has_finalizer(obj, finalizer) {
        let mut entries = list(obj, "/metadata/finalizers").to_vec();
        entries.push(json!(finalizer));
        obj["metadata"]["finalizers"] = json!(entries);
    }
}

pub(crate) fn pod_protected(pod: &Value) -> bool {
    has_finalizer(pod, POD_PROTECTION)
}

pub(crate) fn protect_pod(pod: &mut Value) {
    add_finalizer(pod, POD_PROTECTION);
}

pub(crate) fn claim_protected(claim: &Value) -> bool {
    has_finalizer(claim, CLAIM_PROTECTION)
}

pub(crate) fn protected_child(key: &ObjectKey, object: &Value) -> bool {
    match (key.group.as_str(), key.resource.as_str()) {
        ("", "pods") => pod_protected(object),
        (GROUP, CLAIMS) => claim_protected(object) || has_reservations(object),
        _ => false,
    }
}

pub(crate) fn verify_disabled(store: &Store) -> anyhow::Result<()> {
    // The stable API can persist allocator status while the local scheduler
    // is disabled. The built-in allocator adds cleanup protection before it
    // reserves a claim, and the agent protects a Pod before preparing devices.
    let protected_claim = store.keys_of_resource(GROUP, CLAIMS).iter().any(|key| {
        store.get(key).as_ref().is_some_and(claim_protected)
    });
    let protected_pod = store.keys_of_resource("", "pods").iter().any(|key| {
        store.get(key).as_ref().is_some_and(pod_protected)
    });
    anyhow::ensure!(
        !protected_claim && !protected_pod,
        "the cluster still has active DRA allocations or cleanup finalizers; finish DRA cleanup before disabling scheduling"
    );
    Ok(())
}

pub(crate) fn has_reservations(claim: &Value) -> bool {
    !list(claim, "/status/reservedFor").is_empty()
}

/// Retain older claims whose consumers can still have prepared devices.
pub(crate) fn protect_reserved_claim(claim: &mut Value) {
    if has_reservations(claim) {
        add_finalizer(claim, CLAIM_PROTECTION);
    }
}

fn owned_by_pod(claim: &Value, pod: &Value) -> bool {
    list(claim, "/metadata/ownerReferences")
        .iter()
        .any(|owner| {
            owner["apiVersion"] == "v1"
                && owner["kind"] == "Pod"
                && owner["name"] == pod["metadata"]["name"]
                && owner["uid"] == pod["metadata"]["uid"]
                && owner["controller"] == true
        })
}

pub(super) enum TemplateError {
    Missing(String),
    WrongOwner(String),
}

/// Materialize a template once per Pod UID. The UID in the generated name
/// lets the scheduler recover a create even if the status write was interrupted.
pub(super) fn resolve_templates(
    api: &ApiState,
    pod: &Value,
) -> Result<Result<Value, TemplateError>, ApiError> {
    let (ns, _) = util::ns_name(pod);
    let mut statuses = Vec::new();
    for entry in list(pod, "/spec/resourceClaims") {
        let template = s(entry, "/resourceClaimTemplateName");
        if template.is_empty() {
            continue;
        }
        if let Some(status) = skipped_template_status(pod, entry) {
            statuses.push(status.clone());
            continue;
        }
        let alias = s(entry, "/name");
        let name = format!("dra-{}-{alias}", util::uid(pod));
        let claim = match api.get_object(GROUP, CLAIMS, &ns, &name) {
            Some(claim) => claim,
            None => {
                let Some(template) = api.get_object(GROUP, "resourceclaimtemplates", &ns, template)
                else {
                    return Ok(Err(TemplateError::Missing(format!("ResourceClaimTemplate {template:?} not found"))));
                };
                // DRA drivers use the Pod-local name to locate inline claim metadata.
                let mut annotations = template
                    .pointer("/spec/metadata/annotations")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                annotations.insert("resource.kubernetes.io/pod-claim-name".into(), json!(alias));
                api.create_object(GROUP, CLAIMS, Some(&ns), json!({
                    "metadata": {
                        "name": name,
                        "labels": template.pointer("/spec/metadata/labels").cloned().unwrap_or(json!({})),
                        "annotations": annotations,
                        "ownerReferences": [{
                            "apiVersion": "v1", "kind": "Pod", "name": util::name(pod),
                            "uid": util::uid(pod), "controller": true, "blockOwnerDeletion": true,
                        }],
                    },
                    "spec": template.pointer("/spec/spec"),
                }))?
            }
        };
        if !owned_by_pod(&claim, pod) {
            return Ok(Err(TemplateError::WrongOwner(format!("ResourceClaim {name:?} has a different owner"))));
        }
        statuses.push(json!({"name": alias, "resourceClaimName": name}));
    }
    if statuses.is_empty() || list(pod, "/status/resourceClaimStatuses") == statuses {
        return Ok(Ok(pod.clone()));
    }
    let mut pod = pod.clone();
    pod["status"]["resourceClaimStatuses"] = json!(statuses);
    Ok(Ok(api.update_status("", "pods", pod)?))
}

fn reserved_for(claim: &Value, uid: &Value) -> bool {
    list(claim, "/status/reservedFor").iter().any(|entry| {
        s(entry, "/apiGroup").is_empty() && entry["resource"] == "pods" && &entry["uid"] == uid
    })
}

fn allocation(claim: &Value) -> Option<&Value> {
    claim
        .pointer("/status/allocation")
        .filter(|value| !value.is_null())
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct DeviceId<'a> {
    driver: &'a str,
    pool: &'a str,
    device: &'a str,
}

impl<'a> DeviceId<'a> {
    fn allocated(value: &'a Value) -> Self {
        Self {
            driver: s(value, "/driver"),
            pool: s(value, "/pool"),
            device: s(value, "/device"),
        }
    }
}

#[derive(Clone, Copy)]
struct Device<'a> {
    id: DeviceId<'a>,
    spec: &'a Value,
    // None means this device must be pinned to the chosen node.
    node_term: Option<&'a Value>,
}

fn slice_matches_node(slice: &Value, node: &Value) -> bool {
    let name = s(slice, "/spec/nodeName");
    let Some(selector) = slice.pointer("/spec/nodeSelector").filter(|v| !v.is_null()) else {
        return !name.is_empty() && name == s(node, "/metadata/name");
    };
    let [term] = list(selector, "/nodeSelectorTerms") else { return false };
    // Stored slices may predate validation. Never let malformed requirements
    // turn a negative selector such as NotIn into an unrestricted match.
    if !name.is_empty() || ["matchFields", "matchExpressions"].iter().any(|&key| {
        !term[key].is_null() && !term[key].is_array()
    }) {
        return false;
    }
    for field in list(term, "/matchFields") {
        let [value] = list(field, "/values") else { return false };
        if field["key"] != "metadata.name"
            || !matches!(s(field, "/operator"), "In" | "NotIn")
            || value.as_str().is_none_or(|v| !cel::lib::is_dns1123_subdomain(v).is_empty())
        {
            return false;
        }
    }
    for expr in list(term, "/matchExpressions") {
        let values = list(expr, "/values");
        let valid_count = match s(expr, "/operator") {
            "In" | "NotIn" => !values.is_empty(),
            "Exists" | "DoesNotExist" => values.is_empty() && (expr["values"].is_null() || expr["values"].is_array()),
            "Gt" | "Lt" => values.len() == 1,
            _ => false,
        };
        if !valid_count || !cel::lib::is_qualified_name(s(expr, "/key")).is_empty()
            || !values.iter().all(|v| v.as_str().is_some_and(|s| cel::lib::is_label_value(s).is_empty()))
        {
            return false;
        }
    }
    super::scheduler::node_selector_matches(selector, node)
}

fn eligible_devices<'a>(slices: &'a [Value], node: &Value) -> Vec<Device<'a>> {
    let mut by_pool: BTreeMap<_, (i64, Vec<&Value>)> = BTreeMap::new();
    for slice in slices {
        let pool = (s(slice, "/spec/driver"), s(slice, "/spec/pool/name"));
        let generation = slice
            .pointer("/spec/pool/generation")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        let entry = by_pool
            .entry(pool)
            .or_insert_with(|| (generation, Vec::new()));
        if entry.0 < generation {
            *entry = (generation, Vec::new());
        }
        if entry.0 == generation {
            entry.1.push(slice);
        }
    }

    let mut devices = Vec::new();
    for ((driver, pool), (generation, slices)) in by_pool {
        let complete = generation >= 0
            && !driver.is_empty()
            && !pool.is_empty()
            && slices.iter().all(|slice| {
                slice
                    .pointer("/spec/pool/resourceSliceCount")
                    .and_then(Value::as_u64)
                    == Some(slices.len() as u64)
                    && slice_matches_node(slice, node)
                    && slice
                        .pointer("/spec/perDeviceNodeSelection")
                        .and_then(Value::as_bool)
                        != Some(true)
                    && list(slice, "/spec/sharedCounters").is_empty()
                    && list(slice, "/spec/skipNodeOperations").is_empty()
            });
        if !complete {
            continue;
        }
        let pool_devices: Vec<_> = slices
            .iter()
            .flat_map(|slice| {
                let term = slice.pointer("/spec/nodeSelector/nodeSelectorTerms/0");
                list(slice, "/spec/devices").iter().map(move |device| (device, term))
            })
            .collect();
        let distinct: BTreeSet<_> = pool_devices.iter().map(|(entry, _)| s(entry, "/name")).collect();
        if distinct.len() != pool_devices.len() || distinct.contains("") {
            continue;
        }
        for (device, term) in pool_devices {
            let Some(basic) = device.get("basic").and_then(Value::as_object) else {
                continue;
            };
            if basic.get("taints").is_some_and(|taints| !taints.is_array()) {
                continue;
            }
            if [
                "consumesCounters",
                "nodeName",
                "nodeSelector",
                "allNodes",
                "bindingConditions",
                "bindingFailureConditions",
                "allowMultipleAllocations",
                "nodeAllocatableResources",
            ]
            .iter()
            .any(|field| basic.contains_key(*field))
            {
                continue;
            }
            devices.push(Device {
                id: DeviceId {
                    driver,
                    pool,
                    device: s(device, "/name"),
                },
                spec: device,
                node_term: if basic.get("bindsToNode") == Some(&Value::Bool(true)) { None } else { term },
            });
        }
    }
    devices
}

/// Slice selectors have one term each. Intersect only the selected devices'
/// requirements. Replacing a network selector with the chosen node's name
/// would incorrectly authorize that node's driver to set device status.
fn allocation_selector(terms: &[Option<&Value>], node: &Value) -> Value {
    if terms.iter().any(Option::is_none) {
        return json!({"nodeSelectorTerms": [{"matchFields": [{
            "key": "metadata.name", "operator": "In", "values": [util::name(node)],
        }]}]});
    }
    let mut combined = json!({});
    for key in ["matchFields", "matchExpressions"] {
        let mut seen = std::collections::HashSet::new();
        let mut requirements = Vec::new();
        for term in terms.iter().flatten() {
            for requirement in term[key].as_array().into_iter().flatten() {
                if seen.insert(requirement) {
                    requirements.push(requirement.clone());
                }
            }
        }
        if !requirements.is_empty() {
            combined[key] = Value::Array(requirements);
        }
    }
    json!({"nodeSelectorTerms": [combined]})
}

struct Selector {
    source: String,
    program: OnceCell<Result<cel::Program, String>>,
}

impl Selector {
    fn from_list(selectors: &[Value]) -> impl Iterator<Item = Self> {
        selectors.iter().map(|selector| Self {
            source: s(selector, "/cel/expression").to_string(),
            program: OnceCell::new(),
        })
    }

    fn program(&self) -> Result<&cel::Program, AllocationError> {
        self.program.get_or_init(|| compile_selector(&self.source, true, false))
            .as_ref()
            .map_err(|error| AllocationError::Failed(error.clone()))
    }
}

fn qualified(
    value: Option<&Value>,
    driver: &str,
    mut convert: impl FnMut(&str, &Value) -> Result<Option<Val>, String>,
) -> Result<Val, String> {
    let mut domains: BTreeMap<String, BTreeMap<String, Val>> = BTreeMap::new();
    for (key, value) in value.and_then(Value::as_object).into_iter().flatten() {
        let (domain, name) = key.split_once('/').unwrap_or((driver, key));
        if let Some(value) = convert(key, value)? {
            domains
                .entry(domain.into())
                .or_default()
                .insert(name.into(), value);
        }
    }
    Ok(Val::DefaultMap(
        domains
            .into_iter()
            .map(|(domain, values)| (domain, Val::Map(values)))
            .collect(),
        Box::new(Val::Map(BTreeMap::new())),
    ))
}

fn attribute_value(key: &str, value: &Value) -> Result<Option<Val>, String> {
    if let Some(v) = value.get("bool").and_then(Value::as_bool) {
        return Ok(Some(Val::Bool(v)));
    }
    if let Some(v) = value.get("int").and_then(Value::as_i64) {
        return Ok(Some(Val::Int(v)));
    }
    if let Some(v) = value.get("string").and_then(Value::as_str) {
        return Ok(Some(Val::Str(v.into())));
    }
    if value.get("version").is_some() {
        let raw = value.get("version").and_then(Value::as_str).unwrap_or("");
        return cel::lib::Semver::parse(raw)
            .map(|parsed| Some(Val::Semver(parsed)))
            .map_err(|err| format!("attribute {key}: parse semantic version: {err}"));
    }
    Ok(None)
}

fn device_env(id: DeviceId<'_>, device: &Value) -> Result<cel::Env<'static>, String> {
    let attributes = qualified(device.pointer("/basic/attributes"), id.driver, attribute_value)?;
    let capacity = qualified(device.pointer("/basic/capacity"), id.driver, |_key, value| {
        Ok(value
            .get("value")
            .and_then(Value::as_str)
            .and_then(cel::lib::Quantity::parse)
            .map(Val::Quantity))
    })?;
    Ok(cel::Env {
        vars: BTreeMap::from([(
            "device".into(),
            Val::Map(BTreeMap::from([
                ("driver".into(), Val::Str(id.driver.into())),
                ("attributes".into(), attributes),
                ("capacity".into(), capacity),
            ])),
        )]),
        cost_limit: SELECTOR_COST_LIMIT,
        ..Default::default()
    })
}

const SELECTOR_MAX_LENGTH: usize = 10 * 1024;
/// `resource.k8s.io/v1beta1.CELSelectorExpressionMaxCost`. One expression, not
/// one device. The scheduler also applies it at runtime.
const SELECTOR_COST_LIMIT: u64 = 1_000_000;
const DEVICE_MAP_MAX: u64 = 32;
const ATTRIBUTE_VALUE_MAX: u64 = 64;

fn device_vars() -> BTreeMap<String, cel::check::Var> {
    use std::rc::Rc;

    use cel::check::{Decl, DeclKind, Ty, Var};
    fn scalar(ty: Ty, max_elements: u64) -> Rc<Decl> {
        Rc::new(Decl { name: ty.name(), kind: DeclKind::Scalar(ty), max_elements, min_size: 0 })
    }
    fn map_type(key: Rc<Decl>, value: Rc<Decl>) -> Rc<Decl> {
        let name = format!("map({}, {})", key.name, value.name);
        Rc::new(Decl { name, kind: DeclKind::Map(key, value), max_elements: DEVICE_MAP_MAX, min_size: 0 })
    }
    // Sizes match v1beta1 DeviceMaxDomainLength, DeviceMaxIDLength,
    // DeviceAttributeMaxValueLength, DriverNameMaxLength, and
    // ResourceSliceMaxAttributesAndCapacitiesPerDevice.
    let domain = scalar(Ty::Str, 63);
    let id = scalar(Ty::Str, 32);
    let attributes = map_type(domain.clone(), map_type(id.clone(), scalar(Ty::Dyn, ATTRIBUTE_VALUE_MAX)));
    let capacity = map_type(domain, map_type(id, scalar(Ty::Quantity, 0)));
    let device = Rc::new(Decl {
        name: "kubernetes.DRADevice".into(),
        kind: DeclKind::Object(BTreeMap::from([
            ("driver".into(), scalar(Ty::Str, 63)),
            ("attributes".into(), attributes),
            ("capacity".into(), capacity),
        ])),
        max_elements: 0,
        min_size: 0,
    });
    BTreeMap::from([(
        "device".into(),
        Var { ty: device.ty(), decl: Some(device) },
    )])
}

fn compile_selector(expression: &str, stored: bool, estimate: bool) -> Result<cel::Program, String> {
    if expression.len() > SELECTOR_MAX_LENGTH {
        return Err(format!("Too long: may not be more than {SELECTOR_MAX_LENGTH} bytes"));
    }
    // DRA enables cel.bind in both the fresh and stored selector environments.
    let program = cel::parse::parse_bindings(expression, true).map_err(|err| format!("compilation failed: {}", err.render(expression)))?;
    let semver = if stored { cel::check::SemverLib::Normalize } else { cel::check::SemverLib::Strict };
    let checked = cel::check::check_with(&program, &device_vars(), semver).map_err(|err| format!("compilation failed: {err}"))?;
    if !matches!(checked.result, cel::check::Ty::Bool | cel::check::Ty::Dyn) {
        return Err(format!("must evaluate to bool or the unknown type, not {}", checked.result.name()));
    }
    // Kubernetes estimates cost for both new and stored selectors and rejects
    // a single expression above CELSelectorExpressionMaxCost.
    if estimate && cel::cost::estimate(&program, &checked).max > SELECTOR_COST_LIMIT {
        return Err("Forbidden: too complex, exceeds cost limit".into());
    }
    Ok(program)
}

fn validate_selector_list(selectors: Option<&Value>, path: &str, stored: bool, errs: &mut Vec<String>) {
    for (i, selector) in selectors.and_then(Value::as_array).into_iter().flatten().enumerate() {
        let expression = selector.pointer("/cel/expression").and_then(Value::as_str).unwrap_or("");
        let at = format!("{path}[{i}].cel.expression");
        if let Err(err) = compile_selector(expression, stored, true) {
            if err.starts_with("Too long:") || err.starts_with("Forbidden:") {
                errs.push(format!("{at}: {err}"));
            } else {
                errs.push(format!("{at}: Invalid value: \"{expression}\": {err}"));
            }
        }
    }
}

fn validate_claim_spec(spec: Option<&Value>, path: &str, stored: bool, errs: &mut Vec<String>) {
    let requests = spec.and_then(|spec| spec.pointer("/devices/requests")).and_then(Value::as_array);
    for (i, request) in requests.into_iter().flatten().enumerate() {
        validate_selector_list(request.get("selectors"), &format!("{path}.devices.requests[{i}].selectors"), stored, errs);
        validate_selector_list(
            request.pointer("/exactly/selectors"),
            &format!("{path}.devices.requests[{i}].exactly.selectors"),
            stored,
            errs,
        );
        let subs = request.get("firstAvailable").and_then(Value::as_array);
        for (j, sub) in subs.into_iter().flatten().enumerate() {
            validate_selector_list(
                sub.get("selectors"),
                &format!("{path}.devices.requests[{i}].firstAvailable[{j}].selectors"),
                stored,
                errs,
            );
        }
    }
}

/// CEL admission for DRA selectors. Creates use the fresh 1.33 environment.
/// An unchanged DeviceClass selector list, and any update of an immutable
/// claim or template spec, uses the stored environment.
pub(crate) fn validate_expressions(kind: &str, obj: &Value, old: Option<&Value>) -> Vec<String> {
    let mut errs = Vec::new();
    match kind {
        "DeviceClass" => {
            let stored = old.is_some_and(|old| obj.pointer("/spec/selectors") == old.pointer("/spec/selectors"));
            validate_selector_list(obj.pointer("/spec/selectors"), "spec.selectors", stored, &mut errs);
        }
        "ResourceClaim" => validate_claim_spec(obj.get("spec"), "spec", old.is_some(), &mut errs),
        "ResourceClaimTemplate" => validate_claim_spec(obj.pointer("/spec/spec"), "spec.spec", old.is_some(), &mut errs),
        _ => {}
    }
    errs
}

/// Keep the allocation identity fixed for prepared consumers. A claim can
/// deallocate after its last reservation is removed.
pub(crate) fn validate_claim_status(obj: &Value, old: &Value) -> Result<(), String> {
    if obj.get("status").is_some_and(|status| !status.is_object() && !status.is_null()) {
        return Err("status must be an object".into());
    }
    let new_alloc = allocation(obj);
    let old_alloc = allocation(old);
    if util::is_deleting(old) {
        let existing = list(old, "/status/reservedFor");
        if list(obj, "/status/reservedFor").iter().any(|reservation| !existing.contains(reservation)) {
            return Err("status.reservedFor: Forbidden: cannot add consumers to a deleting claim".into());
        }
    }
    if new_alloc.is_none() {
        if !list(obj, "/status/reservedFor").is_empty() {
            return Err("status.reservedFor: Forbidden: requires an allocation".into());
        }
        return Ok(());
    }
    if old_alloc.is_some() {
        return if new_alloc == old_alloc {
            Ok(())
        } else {
            Err("status.allocation: field is immutable".into())
        };
    }
    let count = list(obj, "/status/allocation/devices/results").len();
    if count > MAX_CLAIM_RESULTS {
        return Err(format!(
            "status.allocation.devices.results: Too many: {count}: must have at most {MAX_CLAIM_RESULTS} items"
        ));
    }
    Ok(())
}

struct Request {
    name: String,
    selectors: Vec<Selector>,
    tolerations: Vec<Value>,
    count: Option<usize>,
    admin: bool,
}

struct PendingClaim {
    claim: Value,
    requests: Vec<Request>,
    config: Vec<Value>,
}

/// Why allocation for one node stopped.
#[derive(Debug)]
pub(crate) enum AllocationError {
    /// The node cannot satisfy the claims. Another node may.
    Unschedulable(String),
    /// Compilation and device conversion errors abort the whole cycle.
    Failed(String),
    /// Evaluation errors also abort the cycle, with a distinct Pod diagnostic.
    SelectorRuntime(String),
}

pub(super) struct Claims {
    pending: Vec<PendingClaim>,
    allocated: Vec<Value>,
    all_claims: Vec<Value>,
    slices: Vec<Value>,
    taint_rules: Vec<Value>,
}

fn config_entries(
    source: &str,
    entries: &[Value],
    request: Option<&str>,
) -> Result<Vec<Value>, String> {
    entries
        .iter()
        .map(|entry| {
            let opaque = entry
                .get("opaque")
                .filter(|value| value.is_object())
                .ok_or_else(|| "unsupported DRA device configuration".to_string())?;
            let requests = request.map_or_else(
                || list(entry, "/requests").to_vec(),
                |name| vec![json!(name)],
            );
            Ok(json!({"source": source, "requests": requests, "opaque": opaque}))
        })
        .collect()
}

impl Claims {
    pub fn load(api: &ApiState, pod: &Value) -> Result<Self, String> {
        let (ns, _) = util::ns_name(pod);
        let mut allocated = Vec::new();
        let mut pending = Vec::new();
        let mut seen = BTreeSet::new();
        for entry in required_claims(pod) {
            let name =
                claim_name(pod, entry).ok_or_else(|| "unresolved Pod ResourceClaim".to_string())?;
            if !seen.insert(name) {
                continue;
            }
            let claim = api
                .get_object(GROUP, CLAIMS, &ns, name)
                .ok_or_else(|| format!("ResourceClaim {name:?} not found"))?;
            if !s(entry, "/resourceClaimTemplateName").is_empty() && !owned_by_pod(&claim, pod) {
                return Err(format!("ResourceClaim {name:?} has a different owner"));
            }
            if util::is_deleting(&claim) {
                return Err(format!("ResourceClaim {name:?} is being deleted"));
            }
            if allocation(&claim).is_some() {
                if !pod["metadata"]["uid"].is_null()
                    && !reserved_for(&claim, &pod["metadata"]["uid"])
                    && list(&claim, "/status/reservedFor").len() >= 256
                {
                    return Err(format!(
                        "ResourceClaim {name:?} has no room for additional consumers"
                    ));
                }
                let count = list(&claim, "/status/allocation/devices/results").len();
                if count > MAX_CLAIM_RESULTS {
                    return Err(format!(
                        "ResourceClaim {name:?} exceeds {MAX_CLAIM_RESULTS} allocated DRA devices"
                    ));
                }
                allocated.push(claim);
                continue;
            }
            if !list(&claim, "/spec/devices/constraints").is_empty() {
                return Err(format!(
                    "ResourceClaim {name:?} uses unsupported device constraints"
                ));
            }
            let mut config = Vec::new();
            let mut requests = Vec::new();
            let mut request_names = BTreeSet::new();
            let mut min_claim_results: usize = 0;
            for request in list(&claim, "/spec/devices/requests") {
                let req_name = s(request, "/name");
                if req_name.is_empty()
                    || !request_names.insert(req_name)
                    || !list(request, "/firstAvailable").is_empty()
                    || !supported_tolerations(request)
                    || !list(request, "/derivedAttributes").is_empty()
                    || request.get("capacity").is_some_and(|value| !value.is_null())
                {
                    return Err(format!(
                        "ResourceClaim {name:?} uses an unsupported device request"
                    ));
                }
                let class_name = s(request, "/deviceClassName");
                let class = api
                    .get_object(GROUP, "deviceclasses", "", class_name)
                    .ok_or_else(|| format!("DeviceClass {class_name:?} not found"))?;
                let selectors = Selector::from_list(list(&class, "/spec/selectors"))
                    .chain(Selector::from_list(list(request, "/selectors")))
                    .collect();
                let count = match s(request, "/allocationMode") {
                    "" | "ExactCount" => Some(match request.get("count").unwrap_or(&Value::Null) {
                        Value::Null => 1,
                        raw => match raw.as_u64() {
                            Some(0) => 1,
                            Some(count) if count <= MAX_CLAIM_RESULTS as u64 => count as usize,
                            _ => {
                                return Err(format!(
                                    "DRA device count must be at most {MAX_CLAIM_RESULTS}"
                                ));
                            }
                        },
                    }),
                    "All" => None,
                    _ => return Err("unsupported DRA allocation mode".into()),
                };
                min_claim_results = min_claim_results.saturating_add(count.unwrap_or(1));
                config.extend(config_entries(
                    "FromClass",
                    list(&class, "/spec/config"),
                    Some(req_name),
                )?);
                requests.push(Request {
                    name: req_name.into(),
                    selectors,
                    tolerations: list(request, "/tolerations").to_vec(),
                    count,
                    admin: request["adminAccess"] == true,
                });
            }
            if requests.is_empty() || requests.len() > MAX_CLAIM_RESULTS {
                return Err(format!(
                    "ResourceClaim {name:?} needs 1 to {MAX_CLAIM_RESULTS} device requests"
                ));
            }
            if min_claim_results > MAX_CLAIM_RESULTS {
                return Err(format!(
                    "ResourceClaim {name:?} may allocate at most {MAX_CLAIM_RESULTS} DRA devices"
                ));
            }
            config.extend(config_entries(
                "FromClaim",
                list(&claim, "/spec/devices/config"),
                None,
            )?);
            pending.push(PendingClaim {
                claim,
                requests,
                config,
            });
        }
        if allocated.is_empty() && pending.is_empty() {
            return Err("Pod does not resolve to a ResourceClaim".into());
        }
        let (all_claims, slices) = if pending.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            (
                api.store().list(GROUP, CLAIMS, None).0,
                api.store().list(GROUP, "resourceslices", None).0.into_iter()
                    .map(|slice| api::convert("ResourceSlice", "v1beta1", slice)).collect(),
            )
        };
        Ok(Self {
            pending,
            allocated,
            all_claims,
            slices,
            taint_rules: api.store().list(GROUP, "devicetaintrules", None).0,
        })
    }

    pub fn on_node(&self, node: &Value) -> Result<Vec<Value>, AllocationError> {
        let reject = |reason: String| Err(AllocationError::Unschedulable(reason));
        if node
            .pointer("/metadata/annotations")
            .and_then(|annotations| annotations.get(NODE_ENABLED))
            .and_then(Value::as_str)
            != Some("true")
        {
            return reject("node does not have Dynamic Resource Allocation enabled".into());
        }
        let mut plan = self.allocated.clone();
        for claim in &plan {
            let selector = claim.pointer("/status/allocation/nodeSelector");
            if selector
                .is_none_or(|selector| !super::scheduler::node_selector_matches(selector, node))
            {
                return reject("node does not match allocated ResourceClaim topology".into());
            }
            let results = list(claim, "/status/allocation/devices/results");
            let count = results.len();
            if count > MAX_CLAIM_RESULTS {
                return reject(format!(
                    "a ResourceClaim may allocate at most {MAX_CLAIM_RESULTS} DRA devices"
                ));
            }
            if results.iter().any(|device| {
                !supported_tolerations(device)
                    || !rules_allow(&self.taint_rules, DeviceId::allocated(device), list(device, "/tolerations"))
            }) {
                return reject("allocated ResourceClaim devices are tainted".into());
            }
        }
        if self.pending.is_empty() {
            return Ok(plan);
        }
        let inventory = eligible_devices(&self.slices, node);
        let mut used: BTreeSet<_> = self
            .all_claims
            .iter()
            .flat_map(|claim| {
                list(claim, "/status/allocation/devices/results")
                    .iter()
                    .filter(|result| result["adminAccess"] != true)
                    .map(DeviceId::allocated)
            })
            .collect();
        let mut candidates = Vec::new();
        for claim in &self.pending {
            let mut claim_results = 0usize;
            for request in &claim.requests {
                let (count, all) = match request.count {
                    Some(count) => (count, None),
                    None => {
                        let mut all = Vec::new();
                        for &device in &inventory {
                            if matches_selectors(request, device.id, device.spec)? {
                                all.push(device);
                                if claim_results + all.len() > MAX_CLAIM_RESULTS {
                                    return reject(format!("a ResourceClaim may allocate at most {MAX_CLAIM_RESULTS} DRA devices"));
                                }
                            }
                        }
                        (all.len(), Some(all))
                    }
                };
                if count == 0 || inventory.len() < count {
                    return reject("insufficient Dynamic Resource Allocation devices".into());
                }
                claim_results += count;
                if claim_results > MAX_CLAIM_RESULTS {
                    return reject(format!("a ResourceClaim may allocate at most {MAX_CLAIM_RESULTS} DRA devices"));
                }
                candidates.push(Candidates {
                    request, count, all, rules: &self.taint_rules, checked: BTreeMap::new(),
                });
            }
        }
        let mut selected = vec![Vec::new(); candidates.len()];
        let mut remaining = MAX_SEARCH_STEPS;
        if !choose(&inventory, &mut candidates, &mut selected, &mut used, 0, 0, &mut remaining)? {
            return reject("insufficient compatible Dynamic Resource Allocation devices".into());
        }
        let mut selected = selected.into_iter();
        for pending in &self.pending {
            let mut claim = pending.claim.clone();
            let mut results = Vec::new();
            let mut terms = Vec::new();
            for request in &pending.requests {
                for device in selected.next().unwrap_or_default() {
                    let id = device.id;
                    terms.push(device.node_term);
                    let mut result = json!({"driver": id.driver, "pool": id.pool, "device": id.device, "request": request.name});
                    if request.admin {
                        // Admission checks the namespace label again on the new grant.
                        result["adminAccess"] = json!(true);
                    }
                    if !request.tolerations.is_empty() {
                        result["tolerations"] = json!(request.tolerations);
                    }
                    results.push(result);
                }
            }
            claim["status"]["allocation"] = json!({
                "devices": {"results": results, "config": pending.config},
                "nodeSelector": allocation_selector(&terms, node),
            });
            plan.push(claim);
        }
        Ok(plan)
    }
}

fn matches_selectors(request: &Request, id: DeviceId<'_>, device: &Value) -> Result<bool, AllocationError> {
    if request.selectors.is_empty() {
        return Ok(true);
    }
    let mut env = None;
    for selector in &request.selectors {
        let program = selector.program()?;
        if env.is_none() {
            env = Some(device_env(id, device).map_err(AllocationError::Failed)?);
        }
        let env = env.as_ref().unwrap();
        env.cost.set(0);
        match program.eval(env) {
            Ok(Val::Bool(true)) => {}
            Ok(Val::Bool(false)) => return Ok(false),
            Ok(_) => return Err(AllocationError::SelectorRuntime("DRA selector did not return a boolean".into())),
            Err(err) => return Err(AllocationError::SelectorRuntime(err)),
        }
    }
    Ok(true)
}

// Timed tolerations require eviction support. Never turn a finite grant
// into an unlimited one or a malformed key or effect into a wildcard.
fn supported_tolerations(request: &Value) -> bool {
    let Some(raw) = request.get("tolerations").filter(|v| !v.is_null()) else { return true };
    let Some(entries) = raw.as_array() else { return false };
    entries.len() <= 16 && entries.iter().all(|t| {
        let key = s(t, "/key");
        let value = s(t, "/value");
        t.is_object()
            && t["tolerationSeconds"].is_null()
            && ["key", "value", "effect", "operator"].iter().all(|&k| t[k].is_null() || t[k].is_string())
            && (key.is_empty() || cel::lib::is_qualified_name(key).is_empty())
            && matches!(s(t, "/effect"), "" | "NoSchedule" | "NoExecute")
            && match s(t, "/operator") {
                "Exists" => value.is_empty(),
                "" | "Equal" => !key.is_empty() && cel::lib::is_label_value(value).is_empty(),
                _ => false,
            }
    })
}

fn tolerates(tolerations: &[Value], taint: &Value) -> bool {
    let effect = s(taint, "/effect");
    if effect == "None" {
        return true;
    }
    if !matches!(effect, "NoSchedule" | "NoExecute") || s(taint, "/key").is_empty() {
        return false;
    }
    tolerations.iter().any(|t| {
        let key = s(t, "/key");
        let wanted = s(t, "/effect");
        (wanted.is_empty() || wanted == effect)
            && (key.is_empty() || key == s(taint, "/key"))
            && match s(t, "/operator") {
                "Exists" => true,
                "" | "Equal" => !key.is_empty() && s(t, "/value") == s(taint, "/value"),
                _ => false,
            }
    })
}

fn rules_allow(rules: &[Value], id: DeviceId<'_>, tolerations: &[Value]) -> bool {
    !rules.iter().any(|rule| {
        rule.pointer("/spec/deviceSelector").and_then(Value::as_object).is_some_and(|selector| {
            [("driver", id.driver), ("pool", id.pool), ("device", id.device)]
                .into_iter().all(|(key, want)| selector.get(key).and_then(Value::as_str).is_none_or(|v| v == want))
        }) && !tolerates(tolerations, &rule["spec"]["taint"])
    })
}

struct Candidates<'a> {
    rules: &'a [Value],
    request: &'a Request,
    count: usize,
    all: Option<Vec<Device<'a>>>,
    checked: BTreeMap<usize, bool>,
}

// Match the whole Pod, including overlapping selectors across claims.
// Check exact-count candidates in search order and stop on success or exhaustion.
fn choose<'a>(
    inventory: &[Device<'a>],
    candidates: &mut [Candidates<'a>],
    selected: &mut [Vec<Device<'a>>],
    used: &mut BTreeSet<DeviceId<'a>>,
    request: usize,
    start: usize,
    remaining: &mut usize,
) -> Result<bool, AllocationError> {
    let Some(current) = candidates.get(request) else { return Ok(true) };
    let needed = current.count - selected[request].len();
    if needed == 0 {
        return choose(inventory, candidates, selected, used, request + 1, 0, remaining);
    }
    let len = current.all.as_ref().map_or(inventory.len(), Vec::len);
    if len < needed {
        return Ok(false);
    }
    for index in start..=len - needed {
        if *remaining == 0 {
            break;
        }
        let current = &mut candidates[request];
        let device = current.all.as_deref().unwrap_or(inventory)[index];
        let id = device.id;
        // Administrative allocations still match selectors, topology and
        // taints, but never take or release an ordinary claim's reservation.
        let exclusive = !current.request.admin;
        if exclusive && used.contains(&id) {
            continue;
        }
        // All must include every selector match. Test taints here so an
        // untolerated member blocks the request instead of shrinking it.
        let taints = list(device.spec, "/basic/taints");
        if !current.rules.is_empty() || !taints.is_empty()
            || (current.all.is_none() && !current.request.selectors.is_empty())
        {
            let selectable = match current.checked.entry(index) {
                std::collections::btree_map::Entry::Occupied(hit) => *hit.get(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let tolerations = &current.request.tolerations;
                    *slot.insert(rules_allow(current.rules, id, tolerations)
                        && taints.iter().all(|t| tolerates(tolerations, t))
                        && (current.all.is_some() || matches_selectors(current.request, id, device.spec)?))
                }
            };
            if !selectable {
                continue;
            }
        }
        *remaining -= 1;
        if exclusive {
            used.insert(id);
        }
        selected[request].push(device);
        if choose(inventory, candidates, selected, used, request, index + 1, remaining)? {
            return Ok(true);
        }
        selected[request].pop();
        if exclusive {
            used.remove(&id);
        }
    }
    Ok(false)
}

pub(super) fn reserve(api: &ApiState, pod: &Value, plan: Vec<Value>) -> Result<(), ApiError> {
    let uid = &pod["metadata"]["uid"];
    for mut claim in plan {
        if !has_finalizer(&claim, CLAIM_PROTECTION) {
            let planned = claim["status"]["allocation"].clone();
            add_finalizer(&mut claim, CLAIM_PROTECTION);
            claim = api.update_object(GROUP, CLAIMS, claim)?;
            claim["status"]["allocation"] = planned;
        }
        if !reserved_for(&claim, uid) {
            let mut reservations = list(&claim, "/status/reservedFor").to_vec();
            reservations.push(json!({"resource": "pods", "name": util::name(pod), "uid": uid}));
            claim["status"]["reservedFor"] = json!(reservations);
            api.update_status(GROUP, CLAIMS, claim)?;
        }
    }
    Ok(())
}

/// Release a reservation made before a bind that could not finish.
pub(super) fn unreserve_pending(api: &ApiState, pod: &Value) -> Result<(), ApiError> {
    let (ns, _) = util::ns_name(pod);
    for name in claim_names(pod) {
        let Some(claim) = api.get_object(GROUP, CLAIMS, &ns, name) else {
            continue;
        };
        if reserved_for(&claim, &pod["metadata"]["uid"]) {
            release(api, claim, |entry| entry["uid"] != pod["metadata"]["uid"])?;
        }
    }
    Ok(())
}

fn release(
    api: &ApiState,
    mut claim: Value,
    keep: impl Fn(&Value) -> bool,
) -> Result<Value, ApiError> {
    let before = list(&claim, "/status/reservedFor");
    let reserved: Vec<_> = before.iter().filter(|entry| keep(entry)).cloned().collect();
    if reserved.len() != before.len()
        || (reserved.is_empty() && util::is_deleting(&claim) && allocation(&claim).is_some())
    {
        if reserved.is_empty() {
            claim["status"]
                .as_object_mut()
                .unwrap()
                .remove("allocation");
            claim["status"].as_object_mut().unwrap().remove("devices");
        }
        claim["status"]["reservedFor"] = json!(reserved);
        claim = api.update_status(GROUP, CLAIMS, claim)?;
    }
    if allocation(&claim).is_none() && has_finalizer(&claim, CLAIM_PROTECTION) {
        claim["metadata"]["finalizers"]
            .as_array_mut()
            .unwrap()
            .retain(|value| value != CLAIM_PROTECTION);
        claim = api.update_object(GROUP, CLAIMS, claim)?;
    }
    Ok(claim)
}

pub(super) fn reconcile_claim(
    api: &ApiState,
    ns: &str,
    name: &str,
) -> Result<super::Requeue, ApiError> {
    let Some(claim) = api.get_object(GROUP, CLAIMS, ns, name) else {
        return Ok(None);
    };
    let claim = release(api, claim, |entry| {
        !s(entry, "/apiGroup").is_empty()
            || entry["resource"] != "pods"
            || api
                .get_object("", "pods", ns, s(entry, "/name"))
                .is_some_and(|pod| {
                    pod["metadata"]["uid"] == entry["uid"]
                        && (pod_protected(&pod)
                            || (!util::is_deleting(&pod) && !util::is_terminal(&pod)))
                })
    })?;
    let owner_done = list(&claim, "/metadata/ownerReferences")
        .iter()
        .any(|owner| {
            owner["kind"] == "Pod"
                && api
                    .get_object("", "pods", ns, s(owner, "/name"))
                    .is_some_and(|pod| {
                        owned_by_pod(&claim, &pod)
                            && util::is_terminal(&pod)
                            && !pod_protected(&pod)
                    })
        });
    if owner_done && !util::is_deleting(&claim) {
        api.delete_named(GROUP, CLAIMS, ns, name)?;
    }
    Ok(None)
}

/// The authenticated node may prepare only the claims reserved for this Pod.
pub(crate) fn node_claims(api: &ApiState, pod: &Value) -> Result<Vec<Value>, String> {
    if !pod_protected(pod) || util::is_deleting(pod) || util::is_terminal(pod) {
        return Err("Pod has no active DRA allocation".into());
    }
    let ns = s(pod, "/metadata/namespace");
    let node = api
        .get_object("", "nodes", "", s(pod, "/spec/nodeName"))
        .ok_or_else(|| "Pod node is missing".to_string())?;
    let mut claims = Vec::new();
    for entry in required_claims(pod) {
        let name =
            claim_name(pod, entry).ok_or_else(|| "unresolved Pod ResourceClaim".to_string())?;
        let claim = api
            .get_object(GROUP, CLAIMS, ns, name)
            .ok_or_else(|| format!("ResourceClaim {name:?} not found"))?;
        if !s(entry, "/resourceClaimTemplateName").is_empty() && !owned_by_pod(&claim, pod) {
            return Err(format!("ResourceClaim {name:?} has a different owner"));
        }
        if !reserved_for(&claim, &pod["metadata"]["uid"]) {
            return Err(format!("ResourceClaim {name:?} is not reserved for Pod"));
        }
        if claim
            .pointer("/status/allocation/nodeSelector")
            .is_none_or(|selector| !super::scheduler::node_selector_matches(selector, &node))
        {
            return Err(format!(
                "ResourceClaim {name:?} is allocated to a different node"
            ));
        }
        let drivers: BTreeSet<_> = list(&claim, "/status/allocation/devices/results")
            .iter()
            .map(|result| s(result, "/driver"))
            .collect();
        if drivers.is_empty() || drivers.contains("") {
            return Err(format!("ResourceClaim {name:?} has no allocated devices"));
        }
        claims.push(json!({
            "alias": entry["name"], "namespace": ns, "uid": claim["metadata"]["uid"],
            "name": name, "drivers": drivers,
        }));
    }
    if claims.is_empty() {
        return Err("unresolved Pod ResourceClaim".into());
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(dir: Option<&std::path::Path>) -> ApiState {
        let mut api = ApiState::open(dir, "127.0.0.1:0".into(), false).unwrap();
        api.enable_dra_for_test();
        api
    }

    fn create(api: &ApiState, group: &str, plural: &str, ns: Option<&str>, spec: Value) -> Value {
        api.create_object(group, plural, ns, spec).unwrap()
    }

    fn setup(api: &ApiState) {
        for name in ["node-a", "node-b"] {
            let mut node = create(
                api,
                "",
                "nodes",
                None,
                json!({
                    "metadata": {"name": name, "annotations": {NODE_ENABLED: "true"}},
                }),
            );
            node["status"]["conditions"] = json!([{"type":"Ready","status":"True"}]);
            api.update_status("", "nodes", node).unwrap();
        }
        create(
            api,
            GROUP,
            "deviceclasses",
            None,
            json!({
                "metadata": {"name": "gpu.example.com"},
                "spec": {"selectors": [{"cel": {"expression": "device.driver == 'gpu.example.com'"}}]},
            }),
        );
    }

    fn slice(name: &str, generation: u64, count: u64, device: &str) -> Value {
        json!({
            "metadata": {"name": name},
            "spec": {"nodeName": "node-b", "driver": "gpu.example.com",
                "pool": {"name": "node-b", "generation": generation, "resourceSliceCount": count},
                "devices": [{"name": device, "basic": {"capacity": {"memory": {"value": "80Gi"}}}}]},
        })
    }

    fn claim_spec() -> Value {
        json!({"devices": {"requests": [{
            "name": "gpu", "deviceClassName": "gpu.example.com",
            "selectors": [{"cel": {"expression": "device.capacity['gpu.example.com'].memory.compareTo(quantity('40Gi')) >= 0"}}],
        }]}})
    }

    fn pod(api: &ApiState, name: &str, source: Value) -> Value {
        create(
            api,
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": name},
                "spec": {"containers": [{"name": "test", "image": "busybox", "resources": {"claims": [{"name": "gpu"}]}}],
                    "resourceClaims": [source]},
            }),
        )
    }

    fn schedule(api: &ApiState, name: &str) -> Value {
        super::super::scheduler::schedule(api, "default", name).unwrap();
        api.get_object("", "pods", "default", name).unwrap()
    }

    #[test]
    fn dra_preassigned_external_claim_stays_pending_without_reserving_devices() {
        let api = api(None);
        setup(&api);
        create(&api, GROUP, "resourceslices", None, slice("pool", 1, 1, "gpu-0"));
        let external = claim(&api, "gpu", claim_spec());
        let preassigned = create(&api, "", "pods", Some("default"), json!({
            "metadata": {"name": "direct"},
            "spec": {"nodeName": "node-b", "containers": [{
                "name": "app", "image": "busybox", "resources": {"claims": [{"name": "gpu"}]}
            }], "resourceClaims": [{"name": "gpu", "resourceClaimName": "gpu"}]}
        }));
        assert_eq!(preassigned["status"]["phase"], "Pending");
        assert_eq!(schedule(&api, "direct"), preassigned);
        assert_eq!(api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap(), external);
        assert!(!pod_protected(&preassigned));
        assert!(needs_preparation(&preassigned));
        assert!(node_claims(&api, &preassigned).is_err());
        assert!(validate_pod(&preassigned, None, false).is_err());
        let mut mixed = preassigned.clone();
        mixed["spec"]["resourceClaims"].as_array_mut().unwrap().push(
            json!({"name": "other", "resourceClaimTemplateName": "card"}),
        );
        assert!(validate_pod(&mixed, None, true).is_err());
        let pending = pod_for(&api, "scheduled", &["gpu"]);
        let mut assigned = pending.clone();
        assigned["spec"]["nodeName"] = json!("node-b");
        assert!(validate_pod(&assigned, Some(&pending), true).is_err());

        // Even an allocation on the same node belongs only to its reserved Pod.
        let holder = schedule(&api, "scheduled");
        assert!(node_claims(&api, &holder).is_ok());
        let mut forged = preassigned.clone();
        protect_pod(&mut forged);
        assert!(node_claims(&api, &forged).unwrap_err().contains("not reserved"));
        api.delete_named("", "pods", "default", "direct").unwrap();
        api.finish_pod_deletion("node-b", "default", "direct", &util::uid(&preassigned), false, true);
        assert!(api.get_object("", "pods", "default", "direct").is_none());
        reconcile_claim(&api, "default", "gpu").unwrap();
        assert!(node_claims(&api, &holder).is_ok());
    }

    #[test]
    fn dra_only_explicit_nil_template_status_can_run_without_devices() {
        let api = api(None);
        let mut node = create(&api, "", "nodes", None, json!({"metadata": {"name": "plain"}}));
        node["status"]["conditions"] = json!([{"type": "Ready", "status": "True"}]);
        api.update_status("", "nodes", node).unwrap();
        let mut created = pod(&api, "consumer", json!({"name": "gpu", "resourceClaimTemplateName": "missing"}));
        let mut pending = schedule(&api, "consumer");
        // The claim controller publishes the status using the create response.
        assert_eq!(pending["metadata"]["resourceVersion"], created["metadata"]["resourceVersion"]);
        assert!(api.store().list("", "events", None).0.iter().any(|event| {
            event["reason"] == "FailedResourceClaimCreation" && event["involvedObject"]["uid"] == created["metadata"]["uid"]
        }));
        assert!(pending["spec"]["nodeName"].is_null());
        assert!(Claims::load(&api, &pending).is_err());
        for status in [
            json!({"name": "another"}),
            json!({"name": "gpu", "resourceClaimName": ""}),
            json!({"name": "gpu", "resourceClaimName": "missing"}),
        ] {
            pending["status"]["resourceClaimStatuses"] = json!([status]);
            assert!(resolve_templates(&api, &pending).unwrap().is_err());
        }
        pending["status"]["resourceClaimStatuses"] = json!([{"name": "gpu"}, {"name": "gpu"}]);
        assert!(needs_allocation(&pending));
        // A nil pointer is omitted by the Go client's JSON encoder.
        created["status"]["resourceClaimStatuses"] = json!([{"name": "gpu"}]);
        api.update_status("", "pods", created).unwrap();
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "plain");
        assert!(!pod_protected(&bound));
        assert!(!needs_preparation(&bound));
        assert!(validate_external_binding(&bound).is_err());
        assert!(validate_pod(&bound, None, true).is_err());
        assert!(api.store().list(GROUP, CLAIMS, None).0.is_empty());
    }

    #[test]
    fn dra_nil_template_keeps_other_claims_and_their_checks() {
        let api = api(None);
        setup(&api);
        create(&api, GROUP, "resourceslices", None, slice("cards", 1, 1, "gpu-a"));
        create(&api, GROUP, "resourceclaimtemplates", Some("default"), json!({
            "metadata": {"name": "template"}, "spec": {"spec": claim_spec()},
        }));
        let mut consumer = create(&api, "", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {
                "containers": [{"name": "test", "image": "busybox", "resources": {"claims": [{"name": "unused"}, {"name": "gpu"}]}}],
                "resourceClaims": [
                    {"name": "unused", "resourceClaimTemplateName": "missing"},
                    {"name": "gpu", "resourceClaimTemplateName": "template"},
                ],
            },
        }));
        let skipped = json!({"name": "unused", "resourceClaimName": null});
        consumer["status"]["resourceClaimStatuses"] = json!([skipped]);
        api.update_status("", "pods", consumer).unwrap();
        let mut bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b");
        let preserved = &bound["status"]["resourceClaimStatuses"][0];
        assert_eq!(preserved["name"], "unused");
        assert!(preserved["resourceClaimName"].is_null());
        assert!(needs_preparation(&bound));
        let contexts = node_claims(&api, &bound).unwrap();
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0]["alias"], "gpu");
        let name = s(&contexts[0], "/name");
        let mut changed = bound.clone();
        changed["status"]["resourceClaimStatuses"][1] = json!({"name": "gpu"});
        assert!(needs_preparation(&changed));
        assert!(node_claims(&api, &changed).is_err());
        bound["metadata"]["uid"] = json!("different");
        assert!(node_claims(&api, &bound).unwrap_err().contains("different owner"));
        bound["spec"]["resourceClaims"][1] = json!({"name": "gpu", "resourceClaimName": name});
        bound["status"]["resourceClaimStatuses"][1] = json!({"name": "gpu"});
        assert!(node_claims(&api, &bound).unwrap_err().contains("not reserved"));
    }

    #[test]
    fn dra_pool_selector_restricts_placement_without_making_a_network_device_node_local() {
        let api = api(None);
        setup(&api);
        let selector = json!({"nodeSelectorTerms": [{"matchExpressions": [{
            "key": "kubernetes.io/hostname", "operator": "In", "values": ["host-b"]
        }]}]});
        create(&api, GROUP, "resourceslices", None, json!({
            "metadata": {"name": "network"},
            "spec": {"driver": "gpu.example.com", "nodeSelector": selector,
                "pool": {"name": "network", "generation": 1, "resourceSliceCount": 1},
                "devices": [{"name": "device-0", "basic": {}}]},
        }));
        for name in ["first", "second"] {
            claim(&api, name, json!({"devices": {"requests": [{
                "name": "net", "deviceClassName": "gpu.example.com"
            }]}}));
            pod_for(&api, name, &[name]);
        }
        assert!(schedule(&api, "first")["spec"]["nodeName"].is_null());
        let mut node = api.get_object("", "nodes", "", "node-b").unwrap();
        node["metadata"]["labels"]["kubernetes.io/hostname"] = json!("host-b");
        api.update_object("", "nodes", node).unwrap();
        let first = schedule(&api, "first");
        assert_eq!(first["spec"]["nodeName"], "node-b", "{}", message(&api, "first"));
        let allocated = api.get_object(GROUP, CLAIMS, "default", "first").unwrap();
        assert_eq!(allocated["status"]["allocation"]["nodeSelector"], selector);
        assert_eq!(api::allocated_node(&allocated), None);
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"][0]["device"], "device-0");
        assert_eq!(allocated["status"]["reservedFor"][0]["uid"], first["metadata"]["uid"]);
        assert!(node_claims(&api, &first).is_ok());
        let mut node = api.get_object("", "nodes", "", "node-a").unwrap();
        assert!(Claims::load(&api, &first).unwrap().on_node(&node).is_err());
        node["metadata"]["labels"]["kubernetes.io/hostname"] = json!("host-b");
        let node = api.update_object("", "nodes", node).unwrap();
        assert!(Claims::load(&api, &first).unwrap().on_node(&node).is_ok());
        // A second claim cannot take the same device from a different matching node.
        assert!(schedule(&api, "second")["spec"]["nodeName"].is_null());
    }

    #[test]
    fn dra_pool_selector_does_not_broaden_malformed_exclusions() {
        let node = json!({"metadata": {"name": "node-b"}});
        let mut inventory = slice("network", 1, 1, "gpu");
        inventory["spec"].as_object_mut().unwrap().remove("nodeName");
        for term in [
            json!({"matchExpressions": [{"key": "zone", "operator": "NotIn", "values": []}]}),
            json!({"matchExpressions": [{"key": "zone", "operator": "NotIn", "values": [1]}]}),
            json!({"matchFields": [{"key": "metadata.name", "operator": "NotIn", "values": ["a", "b"]}]}),
        ] {
            inventory["spec"]["nodeSelector"] = json!({"nodeSelectorTerms": [term]});
            assert!(eligible_devices(std::slice::from_ref(&inventory), &node).is_empty(), "{term}");
        }
    }

    #[test]
    fn dra_pool_selectors_intersect_per_claim_and_respect_node_binding() {
        let api = api(None);
        setup(&api);
        let mut node = api.get_object("", "nodes", "", "node-b").unwrap();
        node["metadata"]["labels"] = json!({"zone": "east", "rack": "one"});
        api.update_object("", "nodes", node).unwrap();
        let zone = json!({"key": "zone", "operator": "In", "values": ["east"]});
        let rack = json!({"key": "rack", "operator": "Exists"});
        for (pool, expr, bound) in [("a", &zone, false), ("b", &rack, false), ("c", &zone, true)] {
            let mut inventory = slice(pool, 1, 1, "dev");
            let spec = &mut inventory["spec"];
            spec["pool"]["name"] = json!(pool);
            spec.as_object_mut().unwrap().remove("nodeName");
            spec["nodeSelector"] = json!({"nodeSelectorTerms": [{"matchExpressions": [expr]}]});
            spec["devices"][0]["basic"]["bindsToNode"] = json!(bound);
            create(&api, GROUP, "resourceslices", None, inventory);
        }
        let mut both = claim_spec();
        both["devices"]["requests"][0]["count"] = json!(2);
        claim(&api, "both", both);
        claim(&api, "pinned", claim_spec());
        pod_for(&api, "consumer", &["both", "pinned"]);
        assert_eq!(schedule(&api, "consumer")["spec"]["nodeName"], "node-b");
        let both = api.get_object(GROUP, CLAIMS, "default", "both").unwrap();
        assert_eq!(both["status"]["allocation"]["nodeSelector"], json!({
            "nodeSelectorTerms": [{"matchExpressions": [zone, rack]}]
        }));
        let pinned = api.get_object(GROUP, CLAIMS, "default", "pinned").unwrap();
        assert_eq!(api::allocated_node(&pinned), Some("node-b"));
    }

    #[test]
    fn dra_contention_survives_wal_replay_and_releases_after_node_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let uid = {
            let api = api(Some(dir.path()));
            setup(&api);
            create(
                &api,
                GROUP,
                "resourceslices",
                None,
                slice("pool", 1, 1, "gpu-0"),
            );
            for name in ["first", "second"] {
                create(
                    &api,
                    GROUP,
                    CLAIMS,
                    Some("default"),
                    json!({"metadata": {"name": name}, "spec": claim_spec()}),
                );
                pod(
                    &api,
                    name,
                    json!({"name": "gpu", "resourceClaimName": name}),
                );
            }
            let first = schedule(&api, "first");
            assert_eq!(first["spec"]["nodeName"], "node-b");
            assert!(pod_protected(&first));
            assert_eq!(
                node_claims(&api, &first).unwrap()[0]["drivers"],
                json!(["gpu.example.com"])
            );
            assert!(schedule(&api, "second")["spec"]["nodeName"].is_null());
            util::uid(&first)
        };
        let api = api(Some(dir.path()));
        assert!(schedule(&api, "second")["spec"]["nodeName"].is_null());
        api.delete_named(GROUP, CLAIMS, "default", "first").unwrap();
        api.delete_named("", "pods", "default", "first").unwrap();
        reconcile_claim(&api, "default", "first").unwrap();
        let first = api.get_object(GROUP, CLAIMS, "default", "first").unwrap();
        assert_eq!(first["status"]["reservedFor"][0]["uid"], uid);
        assert!(schedule(&api, "second")["spec"]["nodeName"].is_null());
        api.finish_pod_deletion("other-node", "default", "first", &uid, false, true);
        assert!(api.get_object("", "pods", "default", "first").is_some());
        api.finish_pod_deletion("node-b", "default", "first", &uid, false, true);
        reconcile_claim(&api, "default", "first").unwrap();
        assert!(api.get_object(GROUP, CLAIMS, "default", "first").is_none());
        assert_eq!(schedule(&api, "second")["spec"]["nodeName"], "node-b");
    }

    #[test]
    fn dra_reserves_the_plan_for_the_node_selected_by_pod_affinity() {
        let api = api(None);
        setup(&api);
        for (name, device) in [("node-a", "gpu-a"), ("node-b", "gpu-b")] {
            let mut node = api.get_object("", "nodes", "", name).unwrap();
            node["metadata"]["labels"]["zone"] = json!(name);
            api.update_object("", "nodes", node).unwrap();
            let mut inventory = slice(name, 1, 1, device);
            inventory["spec"]["nodeName"] = json!(name);
            inventory["spec"]["pool"]["name"] = json!(name);
            create(&api, GROUP, "resourceslices", None, inventory);
        }
        create(&api, "", "pods", Some("default"), json!({
            "metadata": {"name": "peer", "labels": {"group": "peer"}},
            "spec": {"nodeName": "node-b", "containers": [{"name": "peer", "image": "busybox"}]},
        }));
        create(&api, GROUP, CLAIMS, Some("default"), json!({
            "metadata": {"name": "claim"}, "spec": claim_spec(),
        }));
        create(&api, "", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {
                "containers": [{"name": "test", "image": "busybox", "resources": {"claims": [{"name": "gpu"}]}}],
                "resourceClaims": [{"name": "gpu", "resourceClaimName": "claim"}],
                "affinity": {"podAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{
                    "weight": 100,
                    "podAffinityTerm": {"topologyKey": "zone", "labelSelector": {"matchLabels": {"group": "peer"}}},
                }]}},
            },
        }));

        let assigned = schedule(&api, "consumer");
        assert_eq!(assigned["spec"]["nodeName"], "node-b");
        assert!(pod_protected(&assigned));
        let claim = api.get_object(GROUP, CLAIMS, "default", "claim").unwrap();
        assert_eq!(claim["status"]["allocation"]["devices"]["results"][0]["device"], "gpu-b");
        assert_eq!(claim["status"]["reservedFor"][0]["uid"], assigned["metadata"]["uid"]);
    }

    #[test]
    fn dra_template_metadata_uses_the_pod_claim_name() {
        let api = api(None);
        setup(&api);
        let key = "resource.kubernetes.io/pod-claim-name";
        let annotations = json!({key: "stale", "example.com/note": "keep"});
        create(&api, GROUP, "resourceclaimtemplates", Some("default"), json!({
            "metadata": {"name": "template"},
            "spec": {"metadata": {"annotations": annotations}, "spec": claim_spec()},
        }));
        let consumer = pod(
            &api,
            "consumer",
            json!({"name": "gpu", "resourceClaimTemplateName": "template"}),
        );
        let Ok(resolved) = resolve_templates(&api, &consumer).unwrap() else {
            panic!("expected a generated claim");
        };
        let name = claim_names(&resolved).next().unwrap();
        let claim = api.get_object(GROUP, CLAIMS, "default", name).unwrap();
        assert_eq!(claim["metadata"]["annotations"][key], "gpu");
        assert_eq!(claim["metadata"]["annotations"]["example.com/note"], "keep");
        let template = api.get_object(GROUP, "resourceclaimtemplates", "default", "template").unwrap();
        assert_eq!(template["spec"]["metadata"]["annotations"], annotations);
    }

    #[test]
    fn dra_waits_for_complete_latest_inventory_and_recovers_template_claim() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice("old", 1, 1, "gpu-old"),
        );
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice("new-a", 2, 2, "gpu-a"),
        );
        create(
            &api,
            GROUP,
            "resourceclaimtemplates",
            Some("default"),
            json!({
                "metadata": {"name": "template"}, "spec": {"spec": claim_spec()},
            }),
        );
        let original = pod(
            &api,
            "consumer",
            json!({"name": "gpu", "resourceClaimTemplateName": "template"}),
        );
        let pending = schedule(&api, "consumer");
        assert!(pending["spec"]["nodeName"].is_null());
        let claim = claim_names(&pending).next().unwrap().to_string();
        let generated = api.get_object(GROUP, CLAIMS, "default", &claim).unwrap();
        assert!(owned_by_pod(&generated, &original));
        assert_eq!(generated["metadata"]["annotations"]["resource.kubernetes.io/pod-claim-name"], "gpu");
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice("new-b", 2, 2, "gpu-b"),
        );
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b");
        assert_eq!(claim_names(&bound).next(), Some(claim.as_str()));
        let allocated = api.get_object(GROUP, CLAIMS, "default", &claim).unwrap();
        assert_eq!(
            allocated["status"]["allocation"]["devices"]["results"][0]["device"],
            "gpu-a"
        );
        let mut terminal = bound;
        terminal["status"]["phase"] = json!("Succeeded");
        api.update_status("", "pods", terminal).unwrap();
        reconcile_claim(&api, "default", &claim).unwrap();
        assert!(api.get_object(GROUP, CLAIMS, "default", &claim).is_some());
        api.finish_pod_deletion(
            "node-b",
            "default",
            "consumer",
            &util::uid(&original),
            false,
            true,
        );
        reconcile_claim(&api, "default", &claim).unwrap();
        assert!(api.get_object(GROUP, CLAIMS, "default", &claim).is_none());
    }

    #[test]
    fn dra_namespace_waits_for_node_cleanup() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice("pool", 1, 1, "gpu-0"),
        );
        create(
            &api,
            GROUP,
            CLAIMS,
            Some("default"),
            json!({
                "metadata": {"name": "live"}, "spec": claim_spec(),
            }),
        );
        pod(
            &api,
            "holder",
            json!({"name": "gpu", "resourceClaimName": "live"}),
        );
        let bound = schedule(&api, "holder");
        api.delete_named("", "namespaces", "", "default").unwrap();
        let namespace = api.get_object("", "namespaces", "", "default").unwrap();
        assert!(util::is_deleting(&namespace));
        super::super::csi::reconcile_namespace(&api, "default").unwrap();
        assert!(util::is_deleting(
            &api.get_object("", "pods", "default", "holder").unwrap()
        ));
        reconcile_claim(&api, "default", "live").unwrap();
        assert!(!util::is_deleting(&api.get_object(GROUP, CLAIMS, "default", "live").unwrap()));
        api.finish_pod_deletion(
            "node-b",
            "default",
            "holder",
            &util::uid(&bound),
            false,
            true,
        );
        super::super::csi::reconcile_namespace(&api, "default").unwrap();
        reconcile_claim(&api, "default", "live").unwrap();
        super::super::csi::reconcile_namespace(&api, "default").unwrap();
        assert!(api.get_object("", "namespaces", "", "default").is_none());
    }

    #[test]
    fn dra_backtracks_across_overlapping_requests() {
        let device = |name| Device {
            id: DeviceId { driver: "driver", pool: "pool", device: name },
            spec: &Value::Null,
            node_term: None,
        };
        let (a, b) = (device("a"), device("b"));
        let mut selected = vec![vec![], vec![]];
        let request = Request { name: "fixture".into(), selectors: Vec::new(), tolerations: Vec::new(), count: Some(1), admin: false };
        let mut candidates = [
            Candidates { request: &request, rules: &[], count: 1, all: Some(vec![a, b]), checked: BTreeMap::new() },
            Candidates { request: &request, rules: &[], count: 1, all: Some(vec![a]), checked: BTreeMap::new() },
        ];
        assert!(choose(&[], &mut candidates, &mut selected, &mut BTreeSet::new(), 0, 0, &mut 10).unwrap());
        assert_eq!(selected[0][0].id.device, "b");
        assert_eq!(selected[1][0].id.device, "a");
    }

    fn message(api: &ApiState, name: &str) -> String {
        let pod = api.get_object("", "pods", "default", name).unwrap();
        util::condition(&pod, "PodScheduled")
            .map(|condition| s(condition, "/message").to_string())
            .unwrap_or_default()
    }

    fn slice_with(name: &str, devices: Vec<Value>) -> Value {
        json!({
            "metadata": {"name": name},
            "spec": {"nodeName": "node-b", "driver": "gpu.example.com",
                "pool": {"name": "node-b", "generation": 1, "resourceSliceCount": 1},
                "devices": devices},
        })
    }

    fn device(name: &str, basic: Value) -> Value {
        json!({"name": name, "basic": basic})
    }

    fn claim(api: &ApiState, name: &str, spec: Value) -> Value {
        create(api, GROUP, CLAIMS, Some("default"), json!({"metadata": {"name": name}, "spec": spec}))
    }

    #[test]
    fn dra_device_tolerations_allow_only_matching_effects() {
        for (effect, other) in [("NoSchedule", "NoExecute"), ("NoExecute", "NoSchedule")] {
            let api = api(None);
            setup(&api);
            let mut inventory = slice("inventory", 1, 1, "gpu");
            inventory["spec"]["devices"][0]["basic"]["taints"] = json!([{
                "key": "example.com/taint", "value": "tainted", "effect": effect
            }]);
            create(&api, GROUP, "resourceslices", None, inventory);
            for (name, tolerations) in [
                ("absent", json!([])),
                ("wrong", json!([{"operator":"Exists", "effect":other}])),
                ("value", json!([{"key":"example.com/taint", "value":"other"}])),
                ("limited", json!([{"operator":"Exists", "effect":"NoExecute", "tolerationSeconds":5}])),
                ("matching", json!([{"operator":"Exists", "effect":effect}])),
            ] {
                let mut spec = claim_spec();
                spec["devices"]["requests"][0]["tolerations"] = tolerations.clone();
                claim(&api, name, spec);
                pod_for(&api, name, &[name]);
                let scheduled = schedule(&api, name);
                let stored = api.get_object(GROUP, CLAIMS, "default", name).unwrap();
                if name == "matching" {
                    assert_eq!(scheduled["spec"]["nodeName"], "node-b", "{effect}");
                    let results = list(&stored, "/status/allocation/devices/results");
                    assert_eq!(results.len(), 1);
                    assert_eq!(results[0]["tolerations"], tolerations);
                } else {
                    assert!(scheduled["spec"]["nodeName"].is_null(), "{name}");
                    assert!(allocation(&stored).is_none());
                }
            }
        }
    }

    #[test]
    fn dra_device_tolerations_reject_malformed_wildcards() {
        for invalid in [
            json!({"operator":"Exists", "key":false}),
            json!({"operator":"Exists", "effect":[]}),
            json!({"operator":"Exists", "value":"ignored"}),
            json!({"operator":"Equal", "value":"gpu"}),
            json!({"operator":"Exists", "tolerationSeconds":0}),
        ] {
            assert!(!supported_tolerations(&json!({"tolerations":[invalid]})), "{invalid}");
        }
    }

    #[test]
    fn dra_device_tolerations_do_not_leak_across_requests_or_drop_all_members() {
        let api = api(None);
        setup(&api);
        create(&api, GROUP, "resourceslices", None, slice_with("pool", vec![
            device("plain", json!({})),
            device("special", json!({"taints": [{"key":"lab", "value":"gpu", "effect":"NoExecute"}]})),
        ]));
        create(&api, GROUP, "devicetaintrules", None, json!({
            "metadata":{"name":"maintenance"},
            "spec":{"deviceSelector":{"device":"special"}, "taint":{"key":"busy","effect":"NoSchedule"}}
        }));
        let mut all = json!({"name":"all", "deviceClassName":"gpu.example.com", "allocationMode":"All",
            "tolerations":[{"key":"lab", "value":"gpu"}]});
        claim(&api, "partial", json!({"devices":{"requests":[all]}}));
        pod_for(&api, "partial", &["partial"]);
        assert!(schedule(&api, "partial")["spec"]["nodeName"].is_null());

        all["tolerations"].as_array_mut().unwrap().push(json!({"key":"busy", "operator":"Exists"}));
        all["allocationMode"] = json!("ExactCount");
        all["name"] = json!("flexible");
        claim(&api, "pair", json!({"devices":{"requests":[
            all, {"name":"ordinary", "deviceClassName":"gpu.example.com"}
        ]}}));
        pod_for(&api, "pair", &["pair"]);
        assert_eq!(schedule(&api, "pair")["spec"]["nodeName"], "node-b");
        let stored = api.get_object(GROUP, CLAIMS, "default", "pair").unwrap();
        let results = list(&stored, "/status/allocation/devices/results");
        assert_eq!(results[0]["device"], "special");
        assert_eq!(results[0]["tolerations"][0]["operator"], "Equal");
        assert_eq!(results[1]["device"], "plain");
        assert!(results[1].get("tolerations").is_none());

        // A second consumer must use the grant's saved tolerations.
        pod_for(&api, "reuse", &["pair"]);
        assert_eq!(schedule(&api, "reuse")["spec"]["nodeName"], "node-b");
        create(&api, GROUP, "devicetaintrules", None, json!({
            "metadata":{"name":"new-rule"},
            "spec":{"deviceSelector":{"device":"special"}, "taint":{"key":"new","effect":"NoSchedule"}}
        }));
        pod_for(&api, "late", &["pair"]);
        assert!(schedule(&api, "late")["spec"]["nodeName"].is_null());
    }

    #[test]
    fn dra_admin_monitor_shares_devices_without_relaxing_ordinary_exclusivity() {
        for admin_first in [false, true] {
            let api = api(None);
            setup(&api);
            let mut ns = api.get_object("", "namespaces", "", "default").unwrap();
            ns["metadata"]["labels"]["resource.kubernetes.io/admin-access"] = json!("true");
            api.update_object("", "namespaces", ns).unwrap();
            create(&api, GROUP, "resourceslices", None, slice("inventory", 1, 1, "gpu"));
            let mut monitor = claim_spec();
            monitor["devices"]["requests"][0]["adminAccess"] = json!(true);
            monitor["devices"]["requests"][0]["allocationMode"] = json!("All");
            claim(&api, "monitor", monitor);
            for name in ["worker", "contender"] {
                claim(&api, name, claim_spec());
            }
            let order = if admin_first { ["monitor", "worker"] } else { ["worker", "monitor"] };
            for name in order {
                pod_for(&api, name, &[name]);
                assert_eq!(schedule(&api, name)["spec"]["nodeName"], "node-b", "{name}");
                let stored = api.get_object(GROUP, CLAIMS, "default", name).unwrap();
                let results = list(&stored, "/status/allocation/devices/results");
                assert_eq!(results.len(), 1);
                assert_eq!(results[0]["device"], "gpu");
                assert_eq!(results[0]["adminAccess"] == true, name == "monitor");
            }
            pod_for(&api, "contender", &["contender"]);
            assert!(schedule(&api, "contender")["spec"]["nodeName"].is_null());
        }
    }

    #[test]
    fn dra_admin_allocation_rechecks_the_label_before_granting_access() {
        let api = api(None);
        setup(&api);
        let mut ns = api.get_object("", "namespaces", "", "default").unwrap();
        let label = "resource.kubernetes.io/admin-access";
        ns["metadata"]["labels"][label] = json!("true");
        let mut ns = api.update_object("", "namespaces", ns).unwrap();
        create(&api, GROUP, "resourceslices", None, slice("inventory", 1, 1, "gpu"));
        let mut spec = claim_spec();
        spec["devices"]["requests"][0]["adminAccess"] = json!(true);
        claim(&api, "monitor", spec);
        let pod = pod_for(&api, "monitor", &["monitor"]);
        let node = api.get_object("", "nodes", "", "node-b").unwrap();
        let plan = Claims::load(&api, &pod).unwrap().on_node(&node).unwrap();
        ns["metadata"]["labels"][label] = json!("false");
        api.update_object("", "namespaces", ns).unwrap();
        let denied = reserve(&api, &pod, plan).unwrap_err();
        assert!(denied.message.contains("status.allocation.devices.results[0].adminAccess: Forbidden"), "{denied}");
        let stored = api.get_object(GROUP, CLAIMS, "default", "monitor").unwrap();
        assert!(allocation(&stored).is_none());
        assert!(!reserved_for(&stored, &pod["metadata"]["uid"]));
    }

    fn pod_for(api: &ApiState, name: &str, claims: &[&str]) -> Value {
        let entries: Vec<_> = claims.iter().map(|claim| json!({"name": claim, "resourceClaimName": claim})).collect();
        let uses: Vec<_> = claims.iter().map(|claim| json!({"name": claim})).collect();
        create(
            api,
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": name},
                "spec": {"containers": [{"name": "test", "image": "busybox", "resources": {"claims": uses}}],
                    "resourceClaims": entries},
            }),
        )
    }

    fn allocated_claim(api: &ApiState, name: &str, count: usize) {
        let mut claim = claim(api, name, claim_spec());
        let results: Vec<_> = (0..count)
            .map(|index| json!({"driver": "gpu.example.com", "pool": "node-b", "device": format!("{name}-{index}"), "request": "gpu"}))
            .collect();
        claim["status"]["allocation"] = json!({
            "devices": {"results": results},
            "nodeSelector": {"nodeSelectorTerms": [{"matchFields": [{
                "key": "metadata.name", "operator": "In", "values": ["node-b"],
            }]}]},
        });
        api.update_status(GROUP, CLAIMS, claim).unwrap();
    }

    #[test]
    fn dra_version_selector_uses_typed_semver() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with(
                "gpus",
                vec![
                    device("old", json!({"attributes": {"driverVersion": {"version": "1.9.0"}}})),
                    device("new", json!({"attributes": {"driverVersion": {"version": "1.10.0"}}})),
                ],
            ),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{
                "name": "gpu", "deviceClassName": "gpu.example.com",
                "selectors": [{"cel": {"expression": "device.attributes['gpu.example.com'].driverVersion.isGreaterThan(semver('1.9.0'))"}}],
            }]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b");
        let allocated = api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap();
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"][0]["device"], "new");
    }

    #[test]
    fn dra_missing_attribute_domain_skips_only_that_device() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with(
                "gpus",
                vec![
                    device("plain", json!({})),
                    device("other", json!({"attributes": {"other.example.com/model": {"string": "other"}}})),
                    device("gpu", json!({"attributes": {"model": {"string": "A100"}}})),
                ],
            ),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{
                "name": "gpu", "deviceClassName": "gpu.example.com",
                "selectors": [{"cel": {"expression": "has(device.attributes['gpu.example.com'].model) && device.attributes['gpu.example.com'].model == 'A100'"}}],
            }]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "consumer"));
        let allocated = api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap();
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"][0]["device"], "gpu");
    }

    #[test]
    fn dra_claim_limit_is_the_sum_of_its_requests() {
        let api = api(None);
        setup(&api);
        let devices = (0..32).map(|index| device(&format!("gpu-{index}"), json!({}))).collect();
        create(&api, GROUP, "resourceslices", None, slice_with("gpus", devices));
        claim(
            &api,
            "pair",
            json!({"devices": {"requests": [
                {"name": "first", "deviceClassName": "gpu.example.com", "count": 16},
                {"name": "second", "deviceClassName": "gpu.example.com", "count": 16},
            ]}}),
        );
        pod_for(&api, "fits", &["pair"]);
        let bound = schedule(&api, "fits");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "fits"));
        let allocated = api.get_object(GROUP, CLAIMS, "default", "pair").unwrap();
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"].as_array().unwrap().len(), 32);

        claim(
            &api,
            "over",
            json!({"devices": {"requests": [
                {"name": "first", "deviceClassName": "gpu.example.com", "count": 17},
                {"name": "second", "deviceClassName": "gpu.example.com", "count": 16},
            ]}}),
        );
        pod_for(&api, "over", &["over"]);
        schedule(&api, "over");
        assert!(api.get_object("", "pods", "default", "over").unwrap()["spec"]["nodeName"].is_null());
        assert!(message(&api, "over").contains("at most 32"), "{}", message(&api, "over"));
    }

    #[test]
    fn dra_pod_can_reuse_claims_with_more_than_128_devices_in_total() {
        let api = api(None);
        setup(&api);
        for name in ["a", "b", "c", "d"] {
            allocated_claim(&api, name, 32);
        }
        allocated_claim(&api, "extra", 1);
        pod_for(&api, "consumer", &["a", "b", "c", "d", "extra"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(
            bound["spec"]["nodeName"],
            "node-b",
            "{}",
            message(&api, "consumer")
        );
    }

    #[test]
    fn dra_disabled_rejects_new_claims_and_accepts_an_empty_cluster() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        assert!(verify_disabled(api.store()).is_ok());
        let error = api
            .create_object(
                "",
                "pods",
                Some("default"),
                json!({
                    "metadata": {"name": "blocked"},
                    "spec": {
                        "containers": [{"name": "test", "image": "busybox"}],
                        "resourceClaims": [{"name": "gpu", "resourceClaimName": "gpu"}],
                    },
                }),
            )
            .unwrap_err();
        assert!(error.to_string().contains("Dynamic Resource Allocation is disabled"), "{error}");
    }

    #[test]
    fn dra_disabled_accepts_api_only_claims_but_requires_cleanup_of_active_state() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let key = ObjectKey::new(GROUP, CLAIMS, "default", "claim");
        let mut claim = api.store().create(key.clone(), json!({
            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
            "metadata": {"name": "claim", "namespace": "default"},
            "status": {"allocation": {"devices": {}}}
        })).unwrap();
        verify_disabled(api.store()).unwrap();
        for status in [
            json!({"allocation": {"devices": {"results": [{"device": "gpu"}]}}}),
            json!({"reservedFor": [{"uid": "consumer"}]}),
        ] {
            let rv = crate::kube::store::resource_version(&claim);
            claim["status"] = status;
            claim = api.store().update(key.clone(), claim, rv).unwrap();
            verify_disabled(api.store()).unwrap();
        }
        let rv = crate::kube::store::resource_version(&claim);
        claim["status"] = json!({});
        claim["metadata"]["finalizers"] = json!([CLAIM_PROTECTION]);
        api.store().update(key, claim, rv).unwrap();
        assert!(verify_disabled(api.store()).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dra_v1_inventory_and_claims_use_the_beta_driver_workflow() -> anyhow::Result<()> {
        use crate::ui::client::Endpoint;
        use hyper::Method;
        use std::sync::Arc;

        let api = Arc::new(api(None));
        setup(&api);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = Endpoint::parse_http(&format!("http://{}", listener.local_addr()?), None)?;
        let _server = tokio::spawn(crate::kube::server::serve_listener(api.clone(), listener));
        let stable = "/apis/resource.k8s.io/v1";
        let beta = "/apis/resource.k8s.io/v1beta1";
        let slice = endpoint.json(Method::POST, &format!("{stable}/resourceslices"), Some(&json!({
            "apiVersion": "resource.k8s.io/v1", "kind": "ResourceSlice",
            "metadata": {"name": "inventory"},
            "spec": {"driver": "gpu.example.com", "pool": {"name": "node-b", "generation": 1, "resourceSliceCount": 1},
                "nodeName": "node-b", "devices": [{"name": "gpu", "capacity": {"memory": {"value": "80Gi"}}}]}
        }))).await?;
        let beta_slice_path = format!("{beta}/resourceslices/inventory");
        let mut older = endpoint.json(Method::GET, &beta_slice_path, None).await?;
        assert_eq!(older["spec"]["devices"][0]["basic"]["capacity"]["memory"]["value"], "80Gi");
        older["spec"]["devices"][0]["basic"]["attributes"] = json!({"model": {"string": "gpu"}});
        let older = endpoint.json(Method::PUT, &beta_slice_path, Some(&older)).await?;
        let current = endpoint.json(Method::GET, &format!("{stable}/resourceslices/inventory"), None).await?;
        assert_eq!(current["metadata"]["uid"], slice["metadata"]["uid"]);
        assert_eq!(current["metadata"]["resourceVersion"], older["metadata"]["resourceVersion"]);
        assert_eq!(current["spec"]["devices"][0]["attributes"]["model"]["string"], "gpu");
        assert!(current["spec"]["devices"][0].get("basic").is_none());

        let namespace = "namespaces/default";
        let spec = api::convert("ResourceClaim", "v1", json!({"spec": claim_spec()}));
        let claim = endpoint.json(Method::POST, &format!("{stable}/{namespace}/resourceclaims"), Some(&json!({
            "apiVersion": "resource.k8s.io/v1", "kind": "ResourceClaim",
            "metadata": {"name": "gpu"}, "spec": spec["spec"]
        }))).await?;
        pod_for(&api, "consumer", &["gpu"]);
        let rules = format!("{stable}/devicetaintrules");
        endpoint.json(Method::POST, &rules, Some(&json!({
            "metadata": {"name": "blocked"},
            "spec": {"deviceSelector": {"driver": "gpu.example.com", "device": "gpu"},
                "taint": {"key": "testing", "effect": "NoSchedule"}}
        }))).await?;
        assert!(schedule(&api, "consumer")["spec"]["nodeName"].is_null());
        endpoint.json(Method::DELETE, &format!("{rules}/blocked"), None).await?;
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b");
        assert_eq!(node_claims(&api, &bound).unwrap()[0]["drivers"], json!(["gpu.example.com"]));
        let beta_claim_path = format!("{beta}/{namespace}/resourceclaims/gpu");
        let beta_claim = endpoint.json(Method::GET, &beta_claim_path, None).await?;
        assert_eq!(beta_claim["metadata"]["uid"], claim["metadata"]["uid"]);
        assert_eq!(beta_claim["spec"]["devices"]["requests"][0]["deviceClassName"], "gpu.example.com");
        assert_eq!(beta_claim["status"]["reservedFor"][0]["uid"], bound["metadata"]["uid"]);
        let status_change = json!({"status": {"devices": [{"driver": "gpu.example.com", "pool": "node-b", "device": "gpu"}]}});
        endpoint.json_typed(Method::PATCH, &format!("{beta_claim_path}/status"),
            "application/merge-patch+json", Some(&status_change)).await?;
        let status = endpoint.json(Method::GET, &format!("{stable}/{namespace}/resourceclaims/gpu/status"), None).await?;
        assert_eq!(status["spec"], claim["spec"]);
        assert_eq!(status["status"]["allocation"], beta_claim["status"]["allocation"]);
        assert_eq!(status["status"]["devices"], status_change["status"]["devices"]);
        Ok(())
    }

    #[test]
    fn dra_fresh_selector_rejects_normalized_semver() {
        let api = api(None);
        setup(&api);
        let error = api
            .create_object(
                GROUP,
                CLAIMS,
                Some("default"),
                json!({
                    "metadata": {"name": "gpu"},
                    "spec": {"devices": {"requests": [{
                        "name": "gpu", "deviceClassName": "gpu.example.com",
                        "selectors": [{"cel": {"expression": "isSemver('v1', true)"}}],
                    }]}}
                }),
            )
            .unwrap_err();
        assert!(error.to_string().contains("no matching overload for 'isSemver'"), "{error}");
        let class = api.get_object(GROUP, "deviceclasses", "", "gpu.example.com").unwrap();
        let mut changed = class.clone();
        changed["spec"]["selectors"][0]["cel"]["expression"] = json!("isSemver('v1', true)");
        let error = api.update_object(GROUP, "deviceclasses", changed).unwrap_err();
        assert!(error.to_string().contains("no matching overload for 'isSemver'"), "{error}");
        let mut kept = class.clone();
        kept["metadata"]["labels"] = json!({"kept": "yes"});
        api.update_object(GROUP, "deviceclasses", kept).unwrap();
    }

    #[test]
    fn dra_stored_selector_evaluates_normalized_semver() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with("gpus", vec![device("new", json!({"attributes": {"driverVersion": {"version": "1.2.0"}}}))]),
        );
        api.store()
            .create(
                ObjectKey::new(GROUP, CLAIMS, "default", "gpu"),
                json!({
                    "metadata": {"name": "gpu", "namespace": "default"},
                    "spec": {"devices": {"requests": [{
                        "name": "gpu", "deviceClassName": "gpu.example.com",
                        "selectors": [{"cel": {"expression": "device.attributes['gpu.example.com'].driverVersion.isGreaterThan(semver('v1.0', true))"}}],
                    }]}}
                }),
            )
            .unwrap();
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "consumer"));
        let allocated = api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap();
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"][0]["device"], "new");
    }

    #[test]
    fn dra_absent_domain_is_present_for_has() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with("gpus", vec![device("plain", json!({}))]),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{
                "name": "gpu", "deviceClassName": "gpu.example.com",
                "selectors": [{"cel": {"expression": "has(device.attributes.vendor) && !has(device.attributes['vendor'].model)"}}],
            }]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "consumer"));
        let allocated = api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap();
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"][0]["device"], "plain");
    }

    #[test]
    fn dra_selector_runtime_error_reports_pending_until_the_bad_slice_disappears() {
        let api = api(None);
        setup(&api);
        for (node, attribute) in [("node-a", "exists"), ("node-b", "other")] {
            let mut slice = slice_with(node, vec![device("gpu", json!({
                "attributes": {(attribute): {"bool": true}},
            }))]);
            slice["spec"]["nodeName"] = json!(node);
            slice["spec"]["pool"]["name"] = json!(node);
            create(&api, GROUP, "resourceslices", None, slice);
        }
        claim(&api, "gpu", json!({"devices": {"requests": [{
            "name": "gpu", "deviceClassName": "gpu.example.com",
            "selectors": [{"cel": {"expression": "device.attributes['gpu.example.com'].exists"}}],
        }]}}));
        pod_for(&api, "consumer", &["gpu"]);
        let attempt = || {
            assert!(super::super::scheduler::schedule(&api, "default", "consumer").is_err());
            let pod = api.get_object("", "pods", "default", "consumer").unwrap();
            assert!(pod["spec"]["nodeName"].is_null());
            assert!(api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap().pointer("/status/allocation").is_none());
            let condition = util::condition(&pod, "PodScheduled").expect("missing scheduling failure");
            assert_eq!(condition["status"], "False");
            assert_eq!(condition["reason"], "SchedulerError");
            assert!(s(condition, "/message").contains("CEL runtime error"));
            pod["metadata"]["resourceVersion"].clone()
        };
        assert_eq!(attempt(), attempt(), "retries must not rewrite the same condition");
        api.delete_named(GROUP, "resourceslices", "", "node-b").unwrap();
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-a");
        assert_eq!(util::condition(&bound, "PodScheduled").unwrap()["status"], "True");
    }

    #[test]
    fn dra_selector_version_conversion_aborts_scheduling() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            json!({
                "metadata": {"name": "good"},
                "spec": {"nodeName": "node-a", "driver": "gpu.example.com",
                    "pool": {"name": "node-a", "generation": 1, "resourceSliceCount": 1},
                    "devices": [device("ok", json!({}))]},
            }),
        );
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with("gpus", vec![device("bad", json!({"attributes": {"driverVersion": {"version": "v1.2.0"}}}))]),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{
                "name": "gpu", "deviceClassName": "gpu.example.com",
                "selectors": [{"cel": {"expression": "true"}}],
            }]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let err = match super::super::scheduler::schedule(&api, "default", "consumer") {
            Err(err) => err,
            Ok(_) => panic!("selector conversion should abort scheduling"),
        };
        assert!(err.to_string().contains("parse semantic version"), "{err}");
        assert!(api.get_object("", "pods", "default", "consumer").unwrap()["spec"]["nodeName"].is_null());
        assert!(api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap().pointer("/status/allocation").is_none());
    }

    #[test]
    fn dra_exact_count_stops_after_a_complete_assignment() {
        let api = api(None);
        setup(&api);
        create(&api, GROUP, "resourceslices", None, slice_with("gpus", vec![
            device("z-good", json!({"capacity": {"memory": {"value": "80Gi"}}})),
            device("a-later", json!({"attributes": {"driverVersion": {"version": "v1.2.0"}}})),
        ]));
        claim(&api, "gpu", claim_spec());
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b");
        let claim = api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap();
        assert_eq!(claim["status"]["allocation"]["devices"]["results"][0]["device"], "z-good");
    }

    #[test]
    fn dra_checks_stored_selector_types_before_evaluation() {
        // The false branch would never execute during evaluation. The stored
        // environment still checks the whole expression before using it.
        let error = compile_selector("true || unknownVariable", true, false).unwrap_err();
        assert!(error.contains("undeclared reference to 'unknownVariable'"), "{error}");
    }

    #[test]
    fn dra_typed_collections_reject_wrong_shapes() {
        let api = api(None);
        setup(&api);
        for (plural, namespace, spec, path) in [
            ("deviceclasses", None, json!({"selectors": {}}), "spec.selectors"),
            ("resourceslices", None, json!({"devices": [{"basic": {"capacity": []}}]}), "spec.devices[0].basic.capacity"),
            (CLAIMS, Some("default"), json!({"devices": {"requests": [false]}}), "spec.devices.requests[0]"),
            (CLAIMS, Some("default"), json!({"devices": {"config": [{"requests": [{"name": "gpu"}]}]}}), "spec.devices.config[0].requests[0]"),
            ("resourceclaimtemplates", Some("default"), json!({"spec": {"devices": {"requests": {}}}}), "spec.spec.devices.requests"),
            ("resourceclaimtemplates", Some("default"), json!({
                "metadata": {"annotations": {"example.com/note": 123}}, "spec": {}
            }), "spec.metadata.annotations[example.com/note]"),
        ] {
            let error = api.create_object(GROUP, plural, namespace, json!({"metadata": {"name": "wrong-shape"}, "spec": spec})).unwrap_err();
            assert!(error.to_string().contains(path), "{error}");
        }
        let template = api.create_object(GROUP, "resourceclaimtemplates", Some("default"), json!({
            "metadata": {"name": "valid-map"},
            "spec": {"metadata": {"annotations": {"example.com/note": "123"}}, "spec": {}}
        })).unwrap();
        assert_eq!(template["spec"]["metadata"]["annotations"]["example.com/note"], "123");

        let mut claim = claim(&api, "gpu", claim_spec());
        claim["status"]["allocation"] = json!({"devices": {"results": {}}});
        let error = api.update_status(GROUP, CLAIMS, claim).unwrap_err();
        assert!(error.to_string().contains("status.allocation.devices.results"), "{error}");
    }

    #[test]
    fn dra_selector_free_claim_ignores_an_unparseable_version() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "deviceclasses",
            None,
            json!({"metadata": {"name": "any"}, "spec": {}}),
        );
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with("gpus", vec![device("bad", json!({"attributes": {"driverVersion": {"version": "v1.2.0"}}}))]),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{"name": "gpu", "deviceClassName": "any"}]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "consumer"));
    }

    #[test]
    fn dra_changed_selector_list_keeps_the_fresh_semver_error() {
        let api = api(None);
        setup(&api);
        api.store()
            .create(
                ObjectKey::new(GROUP, "deviceclasses", "", "legacy"),
                json!({
                    "metadata": {"name": "legacy"},
                    "spec": {"selectors": [{"cel": {"expression": "isSemver('v1', true)"}}]}
                }),
            )
            .unwrap();
        let class = api.get_object(GROUP, "deviceclasses", "", "legacy").unwrap();
        let mut kept = class.clone();
        kept["metadata"]["labels"] = json!({"kept": "yes"});
        api.update_object(GROUP, "deviceclasses", kept).unwrap();
        let mut changed = class;
        changed["spec"]["selectors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"cel": {"expression": "device.driver == 'gpu.example.com'"}}));
        let error = api.update_object(GROUP, "deviceclasses", changed).unwrap_err();
        assert!(error.to_string().contains("no matching overload for 'isSemver'"), "{error}");
    }

    #[test]
    fn dra_selector_accepts_cel_bind_and_rejects_excessive_cost() {
        let api = api(None);
        setup(&api);
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with(
                "gpus",
                vec![
                    device("plain", json!({})),
                    device("gpu", json!({"attributes": {"model": {"string": "A100"}}})),
                ],
            ),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{
                "name": "gpu", "deviceClassName": "gpu.example.com",
                "selectors": [{"cel": {"expression": "cel.bind(gpu, device.attributes['gpu.example.com'], has(gpu.model) && gpu.model == 'A100')"}}],
            }]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "consumer"));
        let allocated = api.get_object(GROUP, CLAIMS, "default", "gpu").unwrap();
        assert_eq!(allocated["status"]["allocation"]["devices"]["results"][0]["device"], "gpu");

        let nested = "device.attributes['d'].all(a, device.attributes['d'].all(b, device.attributes['d'].all(c, device.attributes['d'].all(e, true))))";
        let error = api
            .create_object(
                GROUP,
                "deviceclasses",
                None,
                json!({"metadata": {"name": "costly"}, "spec": {"selectors": [{"cel": {"expression": nested}}]}}),
            )
            .unwrap_err();
        assert!(error.to_string().contains("exceeds cost limit"), "{error}");
    }

    #[test]
    fn dra_selector_runtime_cost_is_per_expression() {
        let api = api(None);
        setup(&api);
        // Each selector stays under the 1_000_000 runtime limit. Together they
        // pass it, so a shared per-device budget would reject the second one.
        let values = (0..55).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        let expression = format!("cel.bind(xs, [{values}], xs.all(a, xs.all(b, xs.all(c, true))))");
        api.store()
            .create(
                ObjectKey::new(GROUP, "deviceclasses", "", "budget"),
                json!({
                    "metadata": {"name": "budget"},
                    "spec": {"selectors": [{"cel": {"expression": expression}}]}
                }),
            )
            .unwrap();
        create(
            &api,
            GROUP,
            "resourceslices",
            None,
            slice_with("gpus", vec![device("gpu", json!({}))]),
        );
        claim(
            &api,
            "gpu",
            json!({"devices": {"requests": [{
                "name": "gpu", "deviceClassName": "budget",
                "selectors": [{"cel": {"expression": expression}}],
            }]}}),
        );
        pod_for(&api, "consumer", &["gpu"]);
        let bound = schedule(&api, "consumer");
        assert_eq!(bound["spec"]["nodeName"], "node-b", "{}", message(&api, "consumer"));
    }

    #[test]
    fn dra_status_rejects_a_new_allocation_over_32() {
        let api = api(None);
        setup(&api);
        let mut claim = claim(&api, "wide", claim_spec());
        let results = |count: usize| {
            (0..count)
                .map(|index| json!({"driver": "gpu.example.com", "pool": "node-b", "device": format!("d{index}"), "request": "gpu"}))
                .collect::<Vec<_>>()
        };
        claim["status"]["allocation"] = json!({"devices": {"results": results(33)}});
        let error = api.update_status(GROUP, CLAIMS, claim.clone()).unwrap_err();
        assert!(error.to_string().contains("at most 32"), "{error}");
        claim["status"]["allocation"] = json!({"devices": {"results": results(32)}});
        let allocated = api.update_status(GROUP, CLAIMS, claim).unwrap();
        let mut changed = allocated.clone();
        changed["status"]["allocation"]["devices"]["results"][0]["device"] = json!("replacement");
        let error = api.update_status(GROUP, CLAIMS, changed).unwrap_err();
        assert!(error.to_string().contains("field is immutable"), "{error}");

        let mut reserved = allocated;
        reserved["status"]["reservedFor"] = json!([{"resource": "pods", "name": "holder", "uid": "holder-uid"}]);
        let mut released = api.update_status(GROUP, CLAIMS, reserved).unwrap();
        released["status"]["allocation"] = Value::Null;
        let error = api.update_status(GROUP, CLAIMS, released.clone()).unwrap_err();
        assert!(error.to_string().contains("requires an allocation"), "{error}");
        released["status"]["reservedFor"] = json!([]);
        api.update_status(GROUP, CLAIMS, released).unwrap();

        api.store()
            .create(
                ObjectKey::new(GROUP, CLAIMS, "default", "legacy"),
                json!({
                    "metadata": {"name": "legacy", "namespace": "default"},
                    "spec": {"devices": {"requests": [{"name": "gpu", "deviceClassName": "gpu.example.com"}]}},
                    "status": {"allocation": {"devices": {"results": results(33)}}}
                }),
            )
            .unwrap();
        let mut legacy = api.get_object(GROUP, CLAIMS, "default", "legacy").unwrap();
        legacy["metadata"]["labels"] = json!({"touch": "yes"});
        api.update_status(GROUP, CLAIMS, legacy).unwrap();
    }
}
