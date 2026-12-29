//! Dynamic admission through admission policies and webhooks.
//!
//! MutatingAdmissionPolicy runs before mutating webhooks. Built-in write
//! rules then settle the object before validating webhooks and policies run.
//! Controller writes use the same admission path as external requests.
//!
//! A Service-backed webhook is called at a ready endpoint's pod address.
//! When the API server cannot reach that address (a pod on another node, or
//! Docker in a VM), the connection is tunneled through the node agent that
//! runs the pod, the way `kubectl port-forward` is.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use serde_json::{Value, json};

use super::agent::hub::StreamEvent;
use super::cel;
use super::agent::protocol::Message;
use super::controllers::util;
use super::quantity_json::JsonPatch;
use super::registry::ResourceType;
use super::selector::LabelSelector;
use super::server::{ApiError, ApiState, claim_resource_version_has_wrong_type, is_dra_claim};

pub(super) mod mutating;

struct Reinvocation<K: Ord> {
    previously_invoked: BTreeSet<K>,
    pending: BTreeSet<K>,
}

impl<K: Ord> Default for Reinvocation<K> {
    fn default() -> Self {
        Self { previously_invoked: BTreeSet::new(), pending: BTreeSet::new() }
    }
}

impl<K: Ord> Reinvocation<K> {
    fn require_reinvocation(&mut self) {
        self.pending.append(&mut self.previously_invoked);
    }
}

pub(crate) struct Attributes<'a> {
    pub rt: &'a ResourceType,
    pub operation: &'static str,
    pub namespace: &'a str,
    pub name: &'a str,
    pub sub: Option<&'a str>,
    pub old: Option<&'a Value>,
    pub dry_run: bool,
    /// Who makes the request (`None`: no credentials, AlwaysAllow).
    pub user: Option<&'a super::rbac::UserInfo>,
}

impl Attributes<'_> {
    fn request_kind(&self) -> Value {
        if self.sub == Some("scale") {
            json!({"group": "autoscaling", "version": "v1", "kind": "Scale"})
        } else {
            json!({"group": self.rt.group, "version": self.rt.version, "kind": self.rt.kind})
        }
    }
}

/// Whether any mutating or validating webhook is registered.
pub(crate) fn webhooks_configured(api: &ApiState) -> bool {
    ["mutatingwebhookconfigurations", "validatingwebhookconfigurations"]
        .iter()
        .any(|plural| !api.store().keys_of_resource("admissionregistration.k8s.io", plural).is_empty())
}

fn compile_stored(src: &str, result: cel::AdmissionResult, declarations: cel::AdmissionEnv<'_>) -> Result<(cel::Program, cel::check::Ty), String> {
    cel::compile_admission(src, cel::check::SemverLib::Normalize, result, declarations)
}

fn eval_stored(src: &str, result: cel::AdmissionResult, declarations: cel::AdmissionEnv<'_>, env: &mut cel::Env, remaining: &mut u64) -> Result<cel::Val, String> {
    compile_stored(src, result, declarations).and_then(|(program, _)| env.eval_budgeted(&program, remaining))
}

fn match_conditions(conditions: Option<&Value>, params: bool, env: &mut cel::Env) -> Result<bool, String> {
    let mut failure = None;
    let mut matched = true;
    let mut remaining = cel::eval::MATCH_BUDGET;
    let declarations = cel::AdmissionEnv { params, variables: None };
    for cond in conditions.and_then(Value::as_array).into_iter().flatten() {
        let result = eval_stored(util::s(cond, "/expression"), cel::AdmissionResult::Bool, declarations, env, &mut remaining);
        let error = match result {
            Ok(cel::Val::Bool(value)) => {
                matched &= value;
                continue;
            }
            Ok(other) => format!("expected bool, got {}", other.type_name()),
            Err(error) if error == cel::eval::BUDGET_EXCEEDED => return Err(error),
            Err(error) => error,
        };
        failure.get_or_insert_with(|| format!("matchCondition '{}' resulted in error: {error}", util::s(cond, "/name")));
    }
    if matched { failure.map_or(Ok(true), Err) } else { Ok(false) }
}

fn strings(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn rule_matches(rule: &Value, a: &Attributes) -> bool {
    let any = |list: Vec<&str>, want: &str| list.iter().any(|x| *x == "*" || *x == want);
    if !any(strings(rule.get("operations")), a.operation) {
        return false;
    }
    if !any(strings(rule.get("apiGroups")), &a.rt.group) || !any(strings(rule.get("apiVersions")), &a.rt.version) {
        return false;
    }
    let resource = match a.sub {
        Some(sub) => format!("{}/{sub}", a.rt.plural),
        None => a.rt.plural.clone(),
    };
    let resource_ok = strings(rule.get("resources")).iter().any(|r| {
        *r == resource
            || (*r == "*" && a.sub.is_none())
            || *r == "*/*"
            || r.strip_suffix("/*").is_some_and(|base| a.sub.is_some() && base == a.rt.plural)
            || r.strip_prefix("*/").is_some_and(|sub| a.sub == Some(sub))
    });
    if !resource_ok {
        return false;
    }
    match rule.get("scope").and_then(Value::as_str).unwrap_or("*") {
        "Cluster" => !a.rt.namespaced,
        "Namespaced" => a.rt.namespaced,
        _ => true,
    }
}

/// The request's `userInfo`.
fn user_info(a: &Attributes<'_>) -> Value {
    match a.user {
        Some(u) => serde_json::to_value(u).unwrap_or_default(),
        // AlwaysAllow without credentials: the administrator.
        None => json!({"username": "system:admin", "groups": ["system:masters", "system:authenticated"]}),
    }
}

fn namespace_cel_value(namespace: Option<&Value>) -> cel::Val {
    let Some(namespace) = namespace else { return cel::Val::Null };
    let timestamp = |map: &mut BTreeMap<String, cel::Val>, field: &str| {
        if let Some(cel::Val::Str(text)) = map.get(field)
            && let Some(time) = cel::lib::parse_datetime(text)
        {
            map.insert(field.into(), cel::Val::Timestamp(time));
        }
    };
    let mut value = cel::Val::from_json(namespace);
    if let cel::Val::Map(fields) = &mut value {
        if let Some(cel::Val::Map(metadata)) = fields.get_mut("metadata") {
            if let Some(uid) = metadata.remove("uid") {
                metadata.insert("UID".into(), uid);
            }
            timestamp(metadata, "creationTimestamp");
            timestamp(metadata, "deletionTimestamp");
        }
        if let Some(cel::Val::Map(status)) = fields.get_mut("status")
            && let Some(cel::Val::List(conditions)) = status.get_mut("conditions")
        {
            for condition in conditions {
                if let cel::Val::Map(fields) = condition {
                    timestamp(fields, "lastTransitionTime");
                }
            }
        }
    }
    value
}

/// The CEL variables of an admission request.
fn cel_env<'a>(api: &'a ApiState, a: &Attributes<'_>, obj: &Value) -> cel::Env<'a> {
    use super::rbac;
    let mut env = cel::Env { authorizer: Some(api), ..Default::default() };
    let user = a.user.cloned().unwrap_or_else(rbac::UserInfo::anonymous);
    let resource = rbac::Attributes {
        resource_request: true,
        namespace: a.namespace.into(),
        api_group: a.rt.group.clone(),
        api_version: "*".into(),
        resource: a.rt.plural.clone(),
        subresource: a.sub.unwrap_or_default().into(),
        name: a.name.into(),
        ..Default::default()
    };
    env.vars.insert("authorizer".into(), cel::Val::Authz(Box::new(cel::authz::Value::Authorizer(user.clone()))));
    env.vars.insert("authorizer.requestResource".into(), cel::Val::Authz(Box::new(cel::authz::Value::Resource(user, resource))));
    env.vars.insert("object".into(), if a.operation == "DELETE" { cel::Val::Null } else { cel::Val::from_json(obj) });
    env.vars.insert("oldObject".into(), a.old.map(cel::Val::from_json).unwrap_or(cel::Val::Null));
    env.vars.insert("namespaceObject".into(), cel::Val::Null);
    let kind = a.request_kind();
    env.vars.insert(
        "request".into(),
        cel::Val::from_json(&json!({
            "operation": a.operation,
            "namespace": a.namespace,
            "name": a.name,
            "kind": kind,
            "resource": {"group": a.rt.group, "version": a.rt.version, "resource": a.rt.plural},
            "requestKind": kind,
            "requestResource": {"group": a.rt.group, "version": a.rt.version, "resource": a.rt.plural},
            "requestSubResource": a.sub.unwrap_or_default(),
            "subResource": a.sub.unwrap_or_default(),
            "userInfo": user_info(a),
            "dryRun": a.dry_run,
        })),
    );
    env
}

fn webhook_matches(api: &ApiState, hook: &Value, a: &Attributes, obj: &Value) -> bool {
    let rules = hook.get("rules").and_then(Value::as_array).cloned().unwrap_or_default();
    if !rules.iter().any(|r| rule_matches(r, a)) {
        return false;
    }
    selectors_match(api, hook, a, obj)
}

fn selectors_match(api: &ApiState, criteria: &Value, a: &Attributes<'_>, obj: &Value) -> bool {
    if let Some(sel) = criteria.get("objectSelector").filter(|s| !s.is_null()) {
        let selector = LabelSelector::from_object(Some(sel)).unwrap_or_default();
        let matched = selector.matches(obj) || a.old.is_some_and(|o| selector.matches(o));
        if !matched {
            return false;
        }
    }
    if let Some(sel) = criteria.get("namespaceSelector").filter(|s| !s.is_null()) {
        let selector = LabelSelector::from_object(Some(sel)).unwrap_or_default();
        if !selector.is_empty() {
            let ns_obj = if a.rt.group.is_empty() && a.rt.plural == "namespaces" {
                Some(obj.clone())
            } else if a.rt.namespaced {
                api.get_object("", "namespaces", "", a.namespace)
            } else {
                // Cluster-scoped objects are not filtered by namespace.
                return true;
            };
            let mut ns_obj = ns_obj.unwrap_or_else(|| json!({"metadata": {"name": a.namespace}}));
            // Every namespace carries its name as a label.
            if !ns_obj["metadata"].get("labels").is_some_and(Value::is_object) {
                ns_obj["metadata"]["labels"] = json!({});
            }
            let ns_name = util::name(&ns_obj);
            ns_obj["metadata"]["labels"]["kubernetes.io/metadata.name"] = json!(ns_name);
            if !selector.matches(&ns_obj) {
                return false;
            }
        }
    }
    true
}

/// After mutating admission, make the PVC match what will be persisted.
///
/// A mutator can remove `dataSource` and leave only `dataSourceRef`. The
/// stored claim gets the sibling back, so a validator that requires the two
/// fields to match must see that pair. A status webhook can instead rewrite
/// the spec; that rewrite is discarded and validators see the stored spec.
pub(super) fn settle_pvc_admission(api: &ApiState, a: &Attributes<'_>, obj: &mut Value) -> Result<(), ApiError> {
    if a.operation == "DELETE" || !a.rt.group.is_empty() || a.rt.plural != "persistentvolumeclaims" {
        return Ok(());
    }
    if a.sub.is_some() {
        if let Some(old) = a.old {
            super::defaults::restore_stored_spec(old, obj);
        }
        return Ok(());
    }
    super::defaults::normalize_snapshot_source(obj);
    if api.integrations().enable_csi && let Some(old) = a.old {
        super::controllers::csi::validate_resize(api, old, obj).map_err(|message| {
            ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("persistentvolumeclaims {:?} is forbidden: {message}", a.name))
        })?;
    }
    Ok(())
}

/// True when a mutating or validating webhook would be called for this
/// scale update. The controller isolates that write from the shared loop.
pub(crate) fn scale_update_calls_webhook(api: &ApiState, attrs: &Attributes, new: &Value) -> bool {
    for plural in ["mutatingwebhookconfigurations", "validatingwebhookconfigurations"] {
        let (configs, _) = api.store().list("admissionregistration.k8s.io", plural, None);
        for config in &configs {
            for hook in config.get("webhooks").and_then(Value::as_array).into_iter().flatten() {
                if webhook_matches(api, hook, attrs, new)
                    && hook.get("matchConditions").is_none_or(|conditions| {
                        let mut env = cel_env(api, attrs, new);
                        match_conditions(Some(conditions), false, &mut env).unwrap_or(false)
                    })
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Run mutating then validating webhooks on `obj`; returns the (possibly
/// patched) object.
pub(crate) async fn admit(api: &Arc<ApiState>, a: &Attributes<'_>, mut obj: Value) -> Result<Value, ApiError> {
    mutate(api, a, &mut obj).await?;
    validate(api, a, &mut obj).await?;
    Ok(obj)
}

pub(crate) struct Mutation {
    pub mutated: bool,
    /// When a policy changes the object, preserve the input for field ownership.
    pub submitted: Option<Value>,
}

/// Run mutating policies and webhooks before Pod matchLabelKeys expansion.
pub(crate) async fn mutate(api: &ApiState, a: &Attributes<'_>, obj: &mut Value) -> Result<Mutation, ApiError> {
    if defaults_service(a) {
        ApiState::default_service_fields(a.rt, obj)?;
    }
    let dra = a.rt.group == super::controllers::dra::GROUP;
    let original_fields = if dra { obj.pointer("/metadata/managedFields").cloned() } else { None };
    mutating::authorize(api, a, obj)?;
    let original = mutating::active(api, a).then(|| obj.clone());
    let mut policies = Reinvocation::default();
    let mut hooks = Reinvocation::default();
    let (mut policy_changed, policies_applied) = if original.is_some() {
        mutating::run(api, a, obj, &mut policies, false).await?
    } else {
        (false, false)
    };
    let before_webhooks = (!policies.previously_invoked.is_empty()).then(|| obj.clone());
    let (mut mutated, webhooks_changed) = webhooks(api, a, obj, Some((&mut hooks, false))).await?;
    if before_webhooks.is_some_and(|before| before != *obj) {
        policies.require_reinvocation();
    }
    if policies_applied || webhooks_changed {
        let (policy_reinvoked, _) = mutating::run(api, a, obj, &mut policies, true).await?;
        policy_changed |= policy_reinvoked;
        if policy_reinvoked {
            hooks.require_reinvocation();
        }
        if !hooks.pending.is_empty() {
            mutated |= webhooks(api, a, obj, Some((&mut hooks, true))).await?.0;
        }
    }
    let mutated = mutated || policy_changed;
    api.prepare_dra_after_mutation(a, obj, mutated)?;
    if mutated && dra && !super::managed::valid_fields(obj.pointer("/metadata/managedFields"))
        && let Some(metadata) = obj.get_mut("metadata").and_then(Value::as_object_mut)
    {
        if let Some(fields) = original_fields {
            metadata.insert("managedFields".into(), fields);
        } else {
            metadata.remove("managedFields");
        }
    }
    Ok(Mutation { mutated, submitted: original.filter(|_| policy_changed) })
}

/// Validating webhooks, then validating admission policies.
pub(crate) async fn validate(api: &ApiState, a: &Attributes<'_>, obj: &mut Value) -> Result<(), ApiError> {
    settle_pvc_admission(api, a, obj)?;
    webhooks(api, a, obj, None).await?;
    if matches!(a.operation, "CREATE" | "UPDATE") && super::controllers::hpa::api::versioned(a.rt) {
        super::controllers::hpa::api::validate_metric_annotation(obj).map_err(ApiError::bad_request)?;
    }
    validating_policies(api, a, obj)?;
    Ok(())
}

fn defaults_service(a: &Attributes<'_>) -> bool {
    a.rt.group.is_empty() && a.rt.plural == "services" && a.sub.is_none()
        && matches!(a.operation, "CREATE" | "UPDATE")
}

async fn webhooks(
    api: &ApiState, a: &Attributes<'_>, obj: &mut Value,
    mutating_pass: Option<(&mut Reinvocation<(String, usize)>, bool)>,
) -> Result<(bool, bool), ApiError> {
    let mut mutating_pass = mutating_pass;
    // Webhook configurations themselves are never subject to webhooks.
    if a.rt.group == "admissionregistration.k8s.io" {
        return Ok((false, false));
    }
    let mut mutated = false;
    let mut changed = false;
    for (plural, mutating) in [("mutatingwebhookconfigurations", true), ("validatingwebhookconfigurations", false)] {
        if mutating != mutating_pass.is_some() {
            continue;
        }
        let (mut configs, _) = api.store().list("admissionregistration.k8s.io", plural, None);
        if configs.is_empty() {
            continue;
        }
        configs.sort_by_key(util::name);
        for config in &configs {
            for (index, hook) in config.get("webhooks").and_then(Value::as_array).into_iter().flatten().enumerate() {
                if !webhook_matches(api, hook, a, obj) {
                    continue;
                }
                let hook_name = util::s(hook, "/name").to_string();
                let fail_open = util::s(hook, "/failurePolicy") == "Ignore";
                if let Some(conditions) = hook.get("matchConditions") {
                    let mut env = cel_env(api, a, obj);
                    match match_conditions(Some(conditions), false, &mut env) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(_) if fail_open => continue,
                        Err(error) => return Err(ApiError::new(
                            StatusCode::INTERNAL_SERVER_ERROR, "InternalError",
                            format!("failed evaluating match conditions for webhook \"{hook_name}\": {error}"),
                        )),
                    }
                }
                let mut reinvocation = if let Some((state, reinvoking)) = &mut mutating_pass {
                    let key = (util::name(config), index);
                    if *reinvoking && !state.pending.contains(&key) {
                        continue;
                    }
                    Some((state, key))
                } else {
                    None
                };
                let before = reinvocation.as_ref().map(|_| obj.clone());
                match call(api, hook, a, obj).await {
                    Ok(response) => {
                        if response.get("allowed").and_then(Value::as_bool) != Some(true) {
                            // The API server's wording (webhookerrors.ToStatusErr).
                            let status = response.get("status").cloned().unwrap_or_default();
                            let code = status.get("code").and_then(Value::as_u64).filter(|c| *c >= 400).unwrap_or(400) as u16;
                            let text = |k: &str| status.get(k).and_then(Value::as_str).filter(|m| !m.is_empty());
                            let message = match (text("message"), text("reason")) {
                                (Some(m), _) | (None, Some(m)) => format!("admission webhook \"{hook_name}\" denied the request: {m}"),
                                (None, None) => format!("admission webhook \"{hook_name}\" denied the request without explanation"),
                            };
                            let code = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
                            let reason = match code {
                                StatusCode::FORBIDDEN => "Forbidden",
                                StatusCode::UNPROCESSABLE_ENTITY => "Invalid",
                                StatusCode::NOT_FOUND => "NotFound",
                                StatusCode::CONFLICT => "Conflict",
                                _ => "BadRequest",
                            };
                            return Err(ApiError::new(code, reason, message));
                        }
                        if mutating {
                            if let Some(p) = response.get("patch").and_then(Value::as_str)
                                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(p)
                                && let Ok(ops) = JsonPatch::decode(&bytes, a.rt, a.sub)
                                && ops.is_array()
                            {
                                ops.apply(obj).map_err(|e| {
                                    ApiError::new(
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "InternalError",
                                        format!("admission webhook \"{hook_name}\" returned an invalid patch: {e}"),
                                    )
                                })?;
                                if a.rt.group.is_empty() && a.rt.plural == "pods" && a.sub == Some("binding") {
                                    super::server::normalize_binding(obj).map_err(|error| {
                                        ApiError::new(
                                            StatusCode::INTERNAL_SERVER_ERROR,
                                            "InternalError",
                                            format!("admission webhook \"{hook_name}\" returned an invalid patch: {error}"),
                                        )
                                    })?;
                                }
                                if defaults_service(a) {
                                    ApiState::default_service_fields(a.rt, obj)?;
                                }
                                mutated |= ops.has_operations();
                                // The next webhook sees a freshly decoded typed object.
                                // The storage versioner parses the string after mutation.
                                if ops.has_operations() && is_dra_claim(a.rt) {
                                    if claim_resource_version_has_wrong_type(obj) {
                                        return Err(ApiError::new(
                                            StatusCode::INTERNAL_SERVER_ERROR,
                                            "InternalError",
                                            "Internal error occurred: cannot decode metadata.resourceVersion as a string",
                                        ));
                                    }
                                    if let Some(metadata) = obj.get_mut("metadata").and_then(Value::as_object_mut)
                                        && metadata.get("resourceVersion") == Some(&Value::Null)
                                    {
                                        metadata.remove("resourceVersion");
                                    }
                                }
                                if ops.has_operations() {
                                    super::fields::normalize_claim_annotations(&a.rt.group, &a.rt.plural, obj).map_err(|field| ApiError::new(
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "InternalError",
                                        format!("Internal error occurred: cannot decode {field} as a map of strings"),
                                    ))?;
                                }
                            }
                        }
                    }
                    Err(_) if fail_open => {}
                    Err(e) => {
                        return Err(ApiError::new(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "InternalError",
                            format!("Internal error occurred: failed calling webhook \"{hook_name}\": {e:#}"),
                        ));
                    }
                }
                if let Some((state, key)) = reinvocation.take() {
                    if before.is_some_and(|before| before != *obj) {
                        changed = true;
                        state.require_reinvocation();
                    }
                    if util::s(hook, "/reinvocationPolicy") == "IfNeeded" {
                        state.previously_invoked.insert(key);
                    }
                }
            }
        }
    }
    Ok((mutated, changed))
}

/// ValidatingAdmissionPolicies: every binding whose policy matches the
/// request evaluates the policy's CEL validations; a failed one with the
/// `Deny` action rejects the request.
pub(crate) fn validating_policies(api: &ApiState, a: &Attributes<'_>, obj: &Value) -> Result<(), ApiError> {
    const GROUP: &str = "admissionregistration.k8s.io";
    let (bindings, _) = api.store().list(GROUP, "validatingadmissionpolicybindings", None);
    if bindings.is_empty() {
        return Ok(());
    }
    let ns_obj = if a.rt.namespaced { api.get_object("", "namespaces", "", a.namespace) } else { None };
    let matches = |constraints: Option<&Value>| -> bool {
        let Some(c) = constraints.filter(|c| c.is_object()) else { return true };
        let as_hook = json!({
            "rules": c.get("resourceRules").cloned().unwrap_or(json!([{"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"]}])),
            "namespaceSelector": c.get("namespaceSelector").cloned().unwrap_or(Value::Null),
            "objectSelector": c.get("objectSelector").cloned().unwrap_or(Value::Null),
        });
        if !webhook_matches(api, &as_hook, a, obj) {
            return false;
        }
        let excluded = c.get("excludeResourceRules").and_then(Value::as_array).is_some_and(|rules| rules.iter().any(|r| rule_matches(r, a)));
        !excluded
    };
    for binding in &bindings {
        let policy_name = util::s(binding, "/spec/policyName");
        let Some(policy) = api.get_object(GROUP, "validatingadmissionpolicies", "", policy_name) else { continue };
        if !matches(policy.pointer("/spec/matchConstraints")) || !matches(binding.pointer("/spec/matchResources")) {
            continue;
        }
        let actions = strings(binding.pointer("/spec/validationActions"));
        let deny = actions.is_empty() || actions.contains(&"Deny");
        let fail_open = util::s(&policy, "/spec/failurePolicy") == "Ignore";
        let reject = |message: String, reason: &str| -> ApiError {
            let message = format!(
                "ValidatingAdmissionPolicy '{policy_name}' with binding '{}' denied request: {message}",
                util::name(binding)
            );
            match reason {
                "Forbidden" => ApiError::new(StatusCode::FORBIDDEN, "Forbidden", message),
                "Unauthorized" => ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", message),
                "RequestEntityTooLarge" => ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RequestEntityTooLarge", message),
                _ => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "Invalid", message),
            }
        };
        let mut env = cel_env(api, a, obj);
        let has_params = policy.pointer("/spec/paramKind").is_some_and(Value::is_object);
        // Parameters: the object `paramRef` names, of kind `paramKind`.
        let mut params = cel::Val::Null;
        if let Some(kind) = policy.pointer("/spec/paramKind").filter(|k| k.is_object()) {
            let (group, version) = util::s(kind, "/apiVersion").rsplit_once('/').map_or(("", util::s(kind, "/apiVersion")), |(g, v)| (g, v));
            let _ = version;
            let rt = api.resource_for_kind(group, util::s(kind, "/kind"));
            let pref = binding.pointer("/spec/paramRef");
            let pname = pref.map(|p| util::s(p, "/name")).unwrap_or_default();
            let pns = match pref.map(|p| util::s(p, "/namespace")).unwrap_or_default() {
                "" if rt.as_ref().is_some_and(|r| r.namespaced) => a.namespace,
                other => other,
            };
            let found = rt.and_then(|rt| api.get_object(&rt.group, &rt.plural, if rt.namespaced { pns } else { "" }, pname));
            match found {
                Some(p) => params = cel::Val::from_json(&p),
                None if pref.is_some_and(|p| util::s(p, "/parameterNotFoundAction") == "Allow") => continue,
                None => {
                    if deny {
                        return Err(reject(format!("failed to configure binding: no params found for policy binding with `Deny` parameterNotFoundAction"), "Invalid"));
                    }
                    continue;
                }
            }
        }
        if has_params {
            env.vars.insert("params".into(), params);
        }
        match match_conditions(policy.pointer("/spec/matchConditions"), has_params, &mut env) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) if deny && !fail_open => return Err(reject(error, "Invalid")),
            Err(_) => continue,
        }
        env.vars.insert("namespaceObject".into(), namespace_cel_value(ns_obj.as_ref()));
        let declared = policy_variables(&policy, has_params, &mut env);
        let declarations = cel::AdmissionEnv { params: has_params, variables: Some(&declared) };
        let mut remaining = cel::eval::RUNTIME_BUDGET;
        let validations = policy.pointer("/spec/validations").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let mut outcomes = Vec::with_capacity(validations.len());
        for validation in validations {
            let expr = util::s(validation, "/expression");
            let result = eval_stored(expr, cel::AdmissionResult::Bool, declarations, &mut env, &mut remaining);
            outcomes.push(result);
        }
        env.reset_variables();
        // Message expressions and their lazy variables use a fresh activation
        // without the optional authorizer bindings.
        env.vars.remove("authorizer");
        env.vars.remove("authorizer.requestResource");
        env.authorizer = None;
        let messages = validations.iter().map(|validation| {
            let text = util::s(validation, "/messageExpression");
            (!text.is_empty()).then(|| eval_stored(text, cel::AdmissionResult::String, declarations, &mut env, &mut remaining))
        }).collect::<Vec<_>>();
        let exhausted = |result: &Result<cel::Val, String>| result.as_ref().is_err_and(|error| error == cel::eval::BUDGET_EXCEEDED);
        if outcomes.iter().any(exhausted) || messages.iter().flatten().any(exhausted) {
            if deny && !fail_open {
                return Err(reject(cel::eval::BUDGET_EXCEEDED.into(), "Invalid"));
            }
            continue;
        }
        let mut failure = None;
        for ((validation, result), message) in validations.iter().zip(outcomes).zip(messages) {
            let expr = util::s(validation, "/expression");
            let error = match result {
                Ok(cel::Val::Bool(true)) => continue,
                Ok(cel::Val::Bool(false)) => {
                    let message = match message {
                        Some(Ok(cel::Val::Str(m))) if !m.trim().is_empty() && !m.trim().contains(['\r', '\n']) && m.len() <= cel::eval::MAX_MESSAGE_BYTES => m.trim().to_string(),
                        _ => match util::s(validation, "/message") {
                            "" => format!("failed expression: {expr}"),
                            m => m.to_string(),
                        },
                    };
                    if deny {
                        return Err(reject(message, util::s(validation, "/reason")));
                    }
                    continue;
                }
                Ok(other) => format!("expression '{expr}' resulted in a {} instead of a bool", other.type_name()),
                Err(error) => format!("expression '{expr}' resulted in error: {error}"),
            };
            failure.get_or_insert(error);
        }
        if let Some(error) = failure
            && deny && !fail_open
        {
            return Err(reject(error, "Invalid"));
        }
    }
    Ok(())
}

fn policy_variables(policy: &Value, has_params: bool, env: &mut cel::Env) -> BTreeMap<String, cel::check::Ty> {
    env.vars.insert("variables".into(), cel::Val::Variables);
    let mut declared = BTreeMap::new();
    for var in policy.pointer("/spec/variables").and_then(Value::as_array).into_iter().flatten() {
        let declarations = cel::AdmissionEnv { params: has_params, variables: Some(&declared) };
        let name = util::s(var, "/name");
        let program = compile_stored(util::s(var, "/expression"), cel::AdmissionResult::Any, declarations)
            .map(|(program, ty)| {
                declared.insert(name.into(), ty);
                program
            })
            .map_err(|error| format!("variable '{name}' failed to compile: {error}"));
        declared.entry(name.into()).or_insert(cel::check::Ty::Dyn);
        env.variables.insert(name.into(), cel::eval::LazyVariable::new(program));
    }
    declared
}

async fn call(api: &ApiState, hook: &Value, a: &Attributes<'_>, obj: &Value) -> Result<Value> {
    let uid = format!("{:032x}", rand_u128());
    let gvk = a.request_kind();
    let gvr = json!({"group": a.rt.group, "version": a.rt.version, "resource": a.rt.plural});
    let mut request = json!({
        "uid": uid,
        "kind": gvk,
        "resource": gvr,
        "requestKind": gvk,
        "requestResource": gvr,
        "name": a.name,
        "namespace": a.namespace,
        "operation": a.operation,
        "userInfo": user_info(a),
        "object": if a.operation == "DELETE" { Value::Null } else { obj.clone() },
        "oldObject": a.old.cloned().unwrap_or(Value::Null),
        "dryRun": a.dry_run,
        "options": {"kind": match a.operation { "CREATE" => "CreateOptions", "DELETE" => "DeleteOptions", _ => "UpdateOptions" }, "apiVersion": "meta.k8s.io/v1"},
    });
    if let Some(sub) = a.sub {
        request["subResource"] = json!(sub);
    }
    let review = json!({"apiVersion": "admission.k8s.io/v1", "kind": "AdmissionReview", "request": request});
    let timeout = Duration::from_secs(hook.get("timeoutSeconds").and_then(Value::as_u64).unwrap_or(10).clamp(1, 30));
    let config = hook.get("clientConfig").cloned().unwrap_or_default();
    let ca = ca_bundle(&config)?;
    let (backend, server_name, path) = match config.get("url").and_then(Value::as_str) {
        Some(url) => {
            let (addr, host, path) = url_parts(url)?;
            (Backend { addr, ..Default::default() }, host, path)
        }
        None => {
            let svc_ns = util::s(&config, "/service/namespace").to_string();
            let svc_name = util::s(&config, "/service/name").to_string();
            let port = config.pointer("/service/port").and_then(Value::as_i64).unwrap_or(443);
            let path = match util::s(&config, "/service/path") {
                "" => "/".to_string(),
                p => p.to_string(),
            };
            let backend = resolve_service(api, &svc_ns, &svc_name, port)?;
            (backend, format!("{svc_name}.{svc_ns}.svc"), path)
        }
    };
    // Like the API server, tell the webhook how long it has.
    let path = format!("{path}{}timeout={}s", if path.contains('?') { '&' } else { '?' }, timeout.as_secs().max(1));
    let url = format!("https://{server_name}:{}{path}", backend.addr.rsplit_once(':').map(|(_, p)| p).unwrap_or("443"));
    let body = serde_json::to_vec(&review)?;
    let response = match tokio::time::timeout(timeout, post(api, &backend, &server_name, &path, body, ca)).await {
        Ok(r) => r.with_context(|| format!("failed to call webhook: Post \"{url}\""))?,
        Err(_) => bail!("failed to call webhook: Post \"{url}\": context deadline exceeded"),
    };
    response.get("response").cloned().context("webhook returned no response")
}

/// Convert custom resources to `desired` (`group/version`) as their CRD's
/// `spec.conversion` says: `None` only relabels them, `Webhook` asks the
/// conversion webhook (a ConversionReview).
pub(crate) async fn convert_objects(api: &ApiState, crd: &Value, objects: Vec<Value>, desired: &str) -> Result<Vec<Value>, ApiError> {
    let pending: Vec<usize> = (0..objects.len()).filter(|i| util::s(&objects[*i], "/apiVersion") != desired).collect();
    if pending.is_empty() {
        return Ok(objects);
    }
    let mut objects = objects;
    if util::s(crd, "/spec/conversion/strategy") != "Webhook" {
        for i in pending {
            objects[i]["apiVersion"] = json!(desired);
        }
        return Ok(objects);
    }
    let failed = |e: anyhow::Error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", format!("conversion webhook for {} failed: {e:#}", util::name(crd)));
    let config = crd.pointer("/spec/conversion/webhook/clientConfig").cloned().unwrap_or_default();
    let ca = ca_bundle(&config).map_err(failed)?;
    let (backend, server_name, path) = match config.get("url").and_then(Value::as_str) {
        Some(url) => {
            let (addr, host, path) = url_parts(url).map_err(failed)?;
            (Backend { addr, ..Default::default() }, host, path)
        }
        None => {
            let ns = util::s(&config, "/service/namespace").to_string();
            let name = util::s(&config, "/service/name").to_string();
            let port = config.pointer("/service/port").and_then(Value::as_i64).unwrap_or(443);
            let path = match util::s(&config, "/service/path") {
                "" => "/".to_string(),
                p => p.to_string(),
            };
            (resolve_service(api, &ns, &name, port).map_err(failed)?, format!("{name}.{ns}.svc"), path)
        }
    };
    let review_versions = crd.pointer("/spec/conversion/webhook/conversionReviewVersions").and_then(Value::as_array).cloned().unwrap_or_default();
    let version = if review_versions.iter().any(|v| v == "v1") { "apiextensions.k8s.io/v1" } else { "apiextensions.k8s.io/v1beta1" };
    let review = json!({
        "apiVersion": version,
        "kind": "ConversionReview",
        "request": {
            "uid": format!("{:032x}", rand_u128()),
            "desiredAPIVersion": desired,
            "objects": pending.iter().map(|i| objects[*i].clone()).collect::<Vec<_>>(),
        },
    });
    let body = serde_json::to_vec(&review).map_err(|e| failed(e.into()))?;
    let mut response = tokio::time::timeout(Duration::from_secs(30), post(api, &backend, &server_name, &path, body, ca))
        .await
        .map_err(|_| failed(anyhow::anyhow!("timed out")))?
        .map_err(failed)?;
    let result = response.pointer("/response/result/status").and_then(Value::as_str).unwrap_or("Success");
    if result != "Success" {
        let msg = response.pointer("/response/result/message").and_then(Value::as_str).unwrap_or("conversion failed");
        return Err(failed(anyhow::anyhow!("{msg}")));
    }
    let converted = response.pointer_mut("/response/convertedObjects")
        .and_then(Value::as_array_mut).map(std::mem::take).unwrap_or_default();
    if converted.len() != pending.len() {
        return Err(failed(anyhow::anyhow!("returned {} objects for {}", converted.len(), pending.len())));
    }
    for (i, mut obj) in pending.into_iter().zip(converted) {
        if !obj.is_object() || obj["apiVersion"] != desired || obj["kind"] != objects[i]["kind"] {
            return Err(failed(anyhow::anyhow!("invalid converted object at index {i}")));
        }
        // Retain the original identity and bookkeeping metadata.
        obj["metadata"] = objects[i]["metadata"].take();
        objects[i] = obj;
    }
    Ok(objects)
}

/// Where a webhook listens: `ip:port`, and for a Service endpoint the pod
/// behind it and its node.
#[derive(Default)]
pub(crate) struct Backend {
    addr: String,
    node: String,
    pod_uid: String,
    port: u16,
}

/// A ready backend of a Service port.
pub(crate) fn resolve_service(api: &ApiState, ns: &str, name: &str, port: i64) -> Result<Backend> {
    let svc = api.get_object("", "services", ns, name).with_context(|| format!("service \"{ns}/{name}\" not found"))?;
    let svc_port = svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten()
        .find(|p| p["port"].as_i64() == Some(port) && super::service::port_protocol(p).eq_ignore_ascii_case("TCP"))
        .with_context(|| format!("service \"{ns}/{name}\" has no port {port}"))?;
    super::service::ready_backend(api, ns, name, svc_port, |address, ip, target| {
        let mut backend = Backend { addr: std::net::SocketAddr::new(ip, target).to_string(), port: target, ..Default::default() };
        if let Some(pod) = super::service::endpoint_pod(api, ns, address, ip) {
            backend.node = util::s(&pod, "/spec/nodeName").to_owned();
            backend.pod_uid = util::uid(&pod);
        }
        Some(backend)
    })
}

pub(crate) trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

/// Addresses the API server could not reach directly; tunneled from then on.
static UNREACHABLE: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

async fn dial(api: &ApiState, backend: &Backend) -> Result<Box<dyn Io>> {
    let addr = &backend.addr;
    let tunnel = !backend.pod_uid.is_empty()
        && (api.hub.is_connected(&backend.node) || api.etcd_multi().is_some() || api.node_server_addr(&backend.node).is_some());
    if !tunnel || !UNREACHABLE.lock().unwrap().as_ref().is_some_and(|s| s.contains(addr)) {
        match tokio::time::timeout(Duration::from_secs(1), tokio::net::TcpStream::connect(addr.as_str())).await {
            Ok(Ok(tcp)) => return Ok(Box::new(tcp)),
            Ok(Err(e)) if !tunnel || e.kind() == std::io::ErrorKind::ConnectionRefused => {
                return Err(e).with_context(|| format!("failed to connect to {addr}"));
            }
            Err(_) if !tunnel => bail!("timed out connecting to {addr}"),
            _ => {
                let mut cache = UNREACHABLE.lock().unwrap();
                let addresses = cache.get_or_insert_default();
                if addresses.len() >= 4096 {
                    addresses.clear();
                }
                addresses.insert(addr.clone());
            }
        }
    }
    pod_stream(api, &backend.node, &backend.pod_uid, backend.port).await
}

/// A byte stream to `port` of a pod, through its node's agent connection:
/// on this server, or (HA) through the server the node is connected to.
pub(crate) async fn pod_stream(api: &ApiState, node: &str, pod_uid: &str, port: u16) -> Result<Box<dyn Io>> {
    if !api.hub.is_connected(node) {
        if let (Some(cluster), Some(addr)) = (api.ha(), api.node_server_addr(node)) {
            return Ok(Box::new(super::ha::tunnel(&cluster.peers, &addr, node, pod_uid, port).await?));
        }
        if let Some((peers, addr)) = api.etcd_agent_peer().await? {
            return Ok(Box::new(super::ha::tunnel(peers, &addr, node, pod_uid, port).await?));
        }
    }
    let pod_uid = pod_uid.to_string();
    let mut handle = api.hub.open_stream(node, |stream| Message::PortForward { stream, pod_uid, port }).await?;
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    let (mut from_us, mut to_us) = tokio::io::split(theirs);
    let input = handle.input();
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n) = from_us.read(&mut buf).await {
            if n == 0 || !input.send(0, Bytes::copy_from_slice(&buf[..n])).await {
                break;
            }
        }
        input.close().await;
    });
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        while let Some(event) = handle.events.recv().await {
            match event {
                StreamEvent::Data { channel: 2, .. } => {}
                StreamEvent::Data { bytes, .. } => {
                    if to_us.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                StreamEvent::Done { .. } => break,
            }
        }
        let _ = to_us.shutdown().await;
    });
    Ok(Box::new(ours))
}

/// A TLS connection to `backend` that verifies `server_name` against the
/// CA bundle (the system roots without one), or nothing when `insecure`.
pub(crate) async fn tls_dial(
    api: &ApiState,
    backend: &Backend,
    server_name: &str,
    ca: Option<Vec<u8>>,
    insecure: bool,
) -> Result<Box<dyn Io>> {
    tls_dial_with_identity(api, backend, server_name, ca, insecure, None).await
}

pub(crate) async fn tls_dial_with_identity(
    api: &ApiState,
    backend: &Backend,
    server_name: &str,
    ca: Option<Vec<u8>>,
    insecure: bool,
    identity: Option<(
        CertificateDer<'static>,
        rustls::pki_types::PrivateKeyDer<'static>,
    )>,
) -> Result<Box<dyn Io>> {
    let tcp = dial(api, backend).await?;
    if insecure {
        anyhow::ensure!(identity.is_none(), "client identity requires verified TLS");
        return Ok(Box::new(
            super::agent::probe::tls_connect_any(tcp, server_name).await?,
        ));
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?;
    let roots = match ca.filter(|c| !c.is_empty()) {
        Some(pem) => {
            let mut roots = rustls::RootCertStore::empty();
            for cert in CertificateDer::pem_slice_iter(&pem) {
                let _ = roots.add(cert?);
            }
            roots
        }
        // Without a CA bundle the system roots apply, as in Kubernetes: an
        // in-cluster webhook's own certificate then fails verification.
        None => rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        },
    };
    let builder = builder.with_root_certificates(roots);
    let config = match identity {
        Some((cert, key)) => builder.with_client_auth_cert(vec![cert], key)?,
        None => builder.with_no_client_auth(),
    };
    let name = ServerName::try_from(server_name.to_string())?;
    Ok(Box::new(
        tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await?,
    ))
}

pub(super) fn ca_bundle(config: &Value) -> Result<Option<Vec<u8>>> {
    match config.get("caBundle") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let encoded = value.as_str().context("caBundle must be a base64 string")?;
            Ok(Some(base64::engine::general_purpose::STANDARD.decode(encoded).context("invalid caBundle")?))
        }
    }
}

/// HTTPS URL as (dial address, TLS server name, request target).
pub(super) fn url_parts(url: &str) -> Result<(String, String, String)> {
    let rest = url.strip_prefix("https://").context("webhook URL must be https")?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    anyhow::ensure!(!authority.contains('@') && !url.contains('#'), "invalid HTTPS URL");
    let authority: hyper::http::uri::Authority = authority.parse()?;
    let host = authority.host();
    let port = if host == authority.as_str() { 443 } else { authority.port_u16().context("invalid HTTPS port")? };
    let path = if path.starts_with('/') { path.to_owned() } else { format!("/{path}") };
    Ok((format!("{host}:{port}"), host.trim_matches(['[', ']']).to_owned(), path))
}

async fn post(api: &ApiState, backend: &Backend, server_name: &str, path: &str, body: Vec<u8>, ca: Option<Vec<u8>>) -> Result<Value> {
    let tls = tls_dial(api, backend, server_name, ca, false).await?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    // Leave room for bulk ConversionReviews while bounding the reply
    // independently of Content-Length (including chunked responses).
    let limit = super::server::MAX_BODY_BYTES.saturating_add(body.len());
    let req = Request::post(path)
        .header(hyper::header::HOST, server_name)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .header(hyper::header::ACCEPT, "application/json")
        .body(Full::new(Bytes::from(body)))?;
    let resp = sender.send_request(req).await?;
    let status = resp.status();
    let bytes = http_body_util::Limited::new(resp.into_body(), limit).collect().await
        .map_err(|err| anyhow::anyhow!("reading webhook response: {err}"))?.to_bytes();
    if !status.is_success() {
        bail!("webhook answered {status}: {}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)]));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn rand_u128() -> u128 {
    use rand_core::RngCore;
    let mut b = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut b);
    u128::from_le_bytes(b)
}

#[cfg(test)]
pub(super) mod tests {
    mod mutating_policy;

    use super::*;

    fn rt() -> ResourceType {
        ResourceType {
            group: "cert-manager.io".into(),
            version: "v1".into(),
            kind: "CertificateRequest".into(),
            plural: "certificaterequests".into(),
            singular: "certificaterequest".into(),
            namespaced: true,
            short_names: vec![],
            categories: vec![],
            has_status: true,
            has_scale: false,
            printer_columns: vec![],
            custom: true,
            aggregated: false,
            storage_version_hash: None,
            legacy_discovery: None,
        }
    }

    #[test]
    fn rules_match_groups_resources_and_scope() {
        let rt = rt();
        let a = Attributes { rt: &rt, operation: "CREATE", namespace: "x", name: "n", sub: None, old: None, dry_run: false, user: None };
        let rule = json!({"operations": ["CREATE", "UPDATE"], "apiGroups": ["cert-manager.io"], "apiVersions": ["v1"], "resources": ["*/*"]});
        assert!(rule_matches(&rule, &a));
        let rule = json!({"operations": ["DELETE"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"]});
        assert!(!rule_matches(&rule, &a));
        let rule = json!({"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["certificaterequests"], "scope": "Cluster"});
        assert!(!rule_matches(&rule, &a));
        let status = Attributes { sub: Some("status"), ..a };
        let rule = json!({"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["certificaterequests"]});
        assert!(!rule_matches(&rule, &status));
        let rule = json!({"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["certificaterequests/status"]});
        assert!(rule_matches(&rule, &status));
    }

    use std::sync::Mutex;

    use super::super::store::ObjectKey;

    fn api() -> Arc<ApiState> {
        Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap())
    }

    fn put(api: &ApiState, group: &str, plural: &str, ns: &str, obj: Value) {
        api.store().create(ObjectKey::new(group, plural, ns, util::s(&obj, "/metadata/name")), obj).unwrap();
    }

    fn attrs<'a>(rt: &'a ResourceType, operation: &'static str) -> Attributes<'a> {
        Attributes { rt, operation, namespace: "default", name: "p", sub: None, old: None, dry_run: false, user: None }
    }

    fn pod() -> Value {
        json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "p", "namespace": "default", "labels": {"app": "a"}}, "spec": {"containers": [{"name": "c", "image": "nginx"}]}})
    }

    const ALL_PODS: &str = r#"[{"operations": ["CREATE", "UPDATE", "DELETE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods", "pods/status"]}]"#;

    pub(in crate::kube) type Handler = Box<dyn Fn(&str, &Value) -> (u16, Value) + Send + Sync>;

    pub(in crate::kube) struct Server {
        port: u16,
        ca: String,
        seen: Arc<Mutex<Vec<(String, Value)>>>,
    }

    /// An HTTPS server for `localhost` and `hook.default.svc` that answers
    /// every POST with `handler(path and query, body)` after `delay`.
    pub(in crate::kube) async fn server(delay: Duration, handler: Handler) -> Server {
        server_on("127.0.0.1:0", delay, handler).await.unwrap()
    }

    /// None when `bind` is not available (no IPv6 loopback).
    async fn server_on(bind: &str, delay: Duration, handler: Handler) -> Option<Server> {
        gated_server_on(bind, delay, handler, None).await
    }

    async fn gated_server_on(
        bind: &str, delay: Duration, handler: Handler,
        gate: Option<(&'static str, Arc<tokio::sync::Semaphore>)>,
    ) -> Option<Server> {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_string(), "hook.default.svc".to_string(), "::1".to_string()])
            .unwrap()
            .signed_by(&key, &ca, &ca_key)
            .unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap())
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind(bind).await.ok()?;
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let recorded = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let (acceptor, handler, seen, gate) = (acceptor.clone(), handler.clone(), recorded.clone(), gate.clone());
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else { return };
                    let svc = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
                        let (handler, seen, gate) = (handler.clone(), seen.clone(), gate.clone());
                        async move {
                            let path = req.uri().to_string();
                            let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
                            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                            seen.lock().unwrap().push((path.clone(), body.clone()));
                            if let Some((route, gate)) = gate && path.split('?').next() == Some(route) {
                                drop(gate.acquire().await.unwrap());
                            }
                            tokio::time::sleep(delay).await;
                            let (status, reply) = handler(&path, &body);
                            let bytes = Bytes::from(serde_json::to_vec(&reply).unwrap());
                            Ok::<_, std::convert::Infallible>(hyper::Response::builder().status(status).body(Full::new(bytes)).unwrap())
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), svc).await;
                });
            }
        });
        Some(Server { port, ca: base64::engine::general_purpose::STANDARD.encode(ca.pem()), seen })
    }

    pub(in crate::kube) fn review(request: &Value, response: Value) -> (u16, Value) {
        let mut response = response;
        response["uid"] = request.pointer("/request/uid").cloned().unwrap_or_default();
        (200, json!({"apiVersion": "admission.k8s.io/v1", "kind": "AdmissionReview", "response": response}))
    }

    fn b64_patch(ops: Value) -> String {
        base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&ops).unwrap())
    }

    pub(in crate::kube) fn webhook_config(api: &ApiState, mutating: bool, name: &str, hooks: Value) {
        let (plural, kind) = if mutating {
            ("mutatingwebhookconfigurations", "MutatingWebhookConfiguration")
        } else {
            ("validatingwebhookconfigurations", "ValidatingWebhookConfiguration")
        };
        put(api, "admissionregistration.k8s.io", plural, "", json!({"apiVersion": "admissionregistration.k8s.io/v1", "kind": kind, "metadata": {"name": name}, "webhooks": hooks}));
    }

    pub(in crate::kube) fn url_hook(name: &str, s: &Server, path: &str, extra: Value) -> Value {
        let mut hook = json!({
            "name": name,
            "clientConfig": {"url": format!("https://localhost:{}{path}", s.port), "caBundle": s.ca},
            "rules": serde_json::from_str::<Value>(ALL_PODS).unwrap(),
            "sideEffects": "None",
            "admissionReviewVersions": ["v1"],
        });
        for (k, v) in extra.as_object().into_iter().flatten() {
            hook[k] = v.clone();
        }
        hook
    }

    #[tokio::test]
    async fn dra_claim_update_checks_resource_version_written_by_a_webhook() {
        const GROUP: &str = "resource.k8s.io";
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.enable_dra_for_test();
        let api = Arc::new(api);
        api.create_object(GROUP, "resourceclaims", Some("default"), json!({
            "metadata": {"name": "claim"}, "spec": {}
        })).unwrap();
        let status = json!({"allocation": {"devices": {"results": [
            {"request": "gpu", "driver": "test.example.com", "pool": "pool", "device": "device"}
        ]}}});
        let s = server(Duration::ZERO, Box::new({
            let api = api.clone();
            let status = status.clone();
            move |path, body| {
                if path.starts_with("/validate") {
                    return review(body, json!({"allowed": true}));
                }
                let old = &body["request"]["oldObject"];
                let object = &body["request"]["object"];
                let mode = util::s(object, "/metadata/labels/version");
                let mut ops = json!([]);
                if let Some(race) = object.pointer("/metadata/labels/race") {
                    if old.pointer("/metadata/annotations/race") != Some(race) {
                        let mut concurrent = old.clone();
                        concurrent["metadata"]["annotations"]["race"] = race.clone();
                        concurrent["status"] = status.clone();
                        let key = crate::kube::store::ObjectKey::new(GROUP, "resourceclaims", "default", "claim");
                        api.store().update(key, concurrent, crate::kube::store::resource_version(old)).unwrap();
                    }
                    ops.as_array_mut().unwrap().push(json!({
                        "op": "add", "path": "/metadata/annotations",
                        "value": {"observed-rv": old["metadata"]["resourceVersion"]}
                    }));
                }
                if mode == "remove" {
                    ops.as_array_mut().unwrap().push(json!({"op": "remove", "path": "/metadata/resourceVersion"}));
                } else if mode != "leave" {
                    let version = if mode == "current" { old["metadata"]["resourceVersion"].clone() } else { json!(mode) };
                    ops.as_array_mut().unwrap().push(json!({"op": "add", "path": "/metadata/resourceVersion", "value": version}));
                }
                review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
            }
        })).await;
        let rules = json!({"rules": [{
            "operations": ["UPDATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": ["resourceclaims", "resourceclaims/status"]
        }]});
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/mutate", rules.clone())]));
        webhook_config(&api, false, "validate", json!([url_hook("validate.example.com", &s, "/validate", rules)]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(super::super::server::serve_listener(api.clone(), listener));
        let path = "/apis/resource.k8s.io/v1beta1/namespaces/default/resourceclaims/claim";
        for sub in ["", "/status"] {
            for content_type in ["application/json", "application/merge-patch+json", "application/json-patch+json", "application/apply-patch+yaml"] {
                let method = if content_type == "application/json" { hyper::Method::PUT } else { hyper::Method::PATCH };
                for (submitted, version, expected) in [
                    ("999998", "leave", StatusCode::CONFLICT),
                    ("999998", "999999", StatusCode::CONFLICT),
                    ("999998", "invalid", StatusCode::INTERNAL_SERVER_ERROR),
                    ("999998", "current", StatusCode::OK),
                    ("invalid", "current", StatusCode::OK),
                    ("999998", "remove", StatusCode::OK),
                    ("999998", "", StatusCode::OK),
                    ("999998", "0", StatusCode::OK),
                ] {
                    let before = api.get_object(GROUP, "resourceclaims", "default", "claim").unwrap();
                    let body = if content_type == "application/json-patch+json" {
                        json!([
                            {"op": "add", "path": "/metadata/resourceVersion", "value": submitted},
                            {"op": "add", "path": "/metadata/labels", "value": {"version": version}}
                        ])
                    } else {
                        json!({
                            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
                            "metadata": {"name": "claim", "resourceVersion": submitted, "labels": {"version": version}},
                            "spec": {}
                        })
                    };
                    s.seen.lock().unwrap().clear();
                    let mut url = format!("{path}{sub}?dryRun=All&fieldManager=tester");
                    if content_type == "application/apply-patch+yaml" {
                        url.push_str("&force=true");
                    }
                    let response = endpoint.send(method.clone(), &url, Some(content_type), body.to_string().into_bytes()).await.unwrap();
                    assert_eq!(response.status(), expected, "{method} {sub} {content_type} {version:?}");
                    let seen = s.seen.lock().unwrap();
                    assert_eq!(seen.len(), if expected == StatusCode::OK { 2 } else { 1 });
                    assert_eq!(seen[0].1["request"]["object"]["metadata"]["resourceVersion"], submitted);
                    if expected == StatusCode::OK {
                        assert_eq!(seen[1].1["request"]["object"]["metadata"]["resourceVersion"], before["metadata"]["resourceVersion"]);
                    }
                    assert_eq!(api.get_object(GROUP, "resourceclaims", "default", "claim").unwrap(), before);
                }
            }
        }

        for (method, content_type) in [(hyper::Method::PUT, "application/json"), (hyper::Method::PATCH, "application/merge-patch+json")] {
            for dry_run in [true, false] {
                s.seen.lock().unwrap().clear();
                let before = api.get_object(GROUP, "resourceclaims", "default", "claim").unwrap();
                let race = format!("{method}-{dry_run}");
                let url = if dry_run { format!("{path}?dryRun=All") } else { path.to_string() };
                let updated = endpoint.json_typed(method.clone(), &url, content_type, Some(&json!({
                    "metadata": {"name": "claim", "resourceVersion": "999998", "labels": {"version": "", "race": race}},
                    "spec": {}
                }))).await.unwrap();
                let stored = api.get_object(GROUP, "resourceclaims", "default", "claim").unwrap();
                let seen = s.seen.lock().unwrap();
                let attempts: Vec<_> = seen.iter().filter(|(path, _)| path.starts_with("/mutate")).collect();
                let first_rv = &before["metadata"]["resourceVersion"];
                assert_eq!(&attempts[0].1["request"]["oldObject"]["metadata"]["resourceVersion"], first_rv);
                if dry_run {
                    assert_eq!(attempts.len(), 1);
                    assert_eq!(&updated["metadata"]["resourceVersion"], first_rv);
                    assert_eq!(&updated["metadata"]["annotations"]["observed-rv"], first_rv);
                    assert_eq!(updated.get("status"), before.get("status"));
                    assert_eq!(stored["metadata"]["annotations"]["race"], race);
                    assert_ne!(stored["metadata"]["resourceVersion"], *first_rv);
                } else {
                    assert_eq!(attempts.len(), 2);
                    let second_rv = &attempts[1].1["request"]["oldObject"]["metadata"]["resourceVersion"];
                    assert_ne!(second_rv, first_rv);
                    assert_eq!(&updated["metadata"]["annotations"]["observed-rv"], second_rv);
                    assert_eq!(updated["status"], status);
                    assert_eq!(stored, updated);
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dra_internal_claim_updates_check_the_version_after_mutation() {
        use crate::kube::controllers::dra::{CLAIMS, GROUP, api as dra_api};
        use crate::kube::store::{ObjectKey, resource_version};

        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.enable_dra_for_test();
        let api = Arc::new(state);
        api.adopt();
        let claim = api.create_object(GROUP, CLAIMS, Some("default"), json!({
            "metadata": {"name": "claim"}, "spec": {}
        })).unwrap();
        let key = ObjectKey::new(GROUP, CLAIMS, "default", "claim");
        let s = server(Duration::ZERO, Box::new({
            let api = api.clone();
            let key = key.clone();
            move |_, body| {
                let old = &body["request"]["oldObject"];
                let mode = util::s(body, "/request/object/metadata/annotations/mode");
                let ops = match mode {
                    "correct" => json!([{"op": "replace", "path": "/metadata/resourceVersion", "value": old["metadata"]["resourceVersion"]}]),
                    "clear" | "race" => json!([{"op": "remove", "path": "/metadata/resourceVersion"}]),
                    _ => json!([]),
                };
                if mode == "race" {
                    let mut concurrent = old.clone();
                    concurrent["metadata"]["annotations"]["mode"] = json!("concurrent");
                    api.store().update(key.clone(), concurrent, resource_version(old)).unwrap();
                }
                review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
            }
        })).await;
        let rules = json!({"rules": [{
            "operations": ["UPDATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": [CLAIMS, "resourceclaims/status"]
        }]});
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/mutate", rules)]));

        for status in [false, true] {
            for mode in ["leave", "correct", "clear", "race"] {
                let before = api.store().get(&key).unwrap();
                let mut submitted = claim.clone();
                submitted["metadata"]["resourceVersion"] = json!("999999");
                submitted["metadata"]["annotations"]["mode"] = json!(mode);
                submitted["status"] = json!({"reservedFor": []});
                s.seen.lock().unwrap().clear();
                let updated = if status { api.update_status(GROUP, CLAIMS, submitted) } else { api.update_object(GROUP, CLAIMS, submitted) };
                let stored = api.store().get(&key).unwrap();
                let seen = s.seen.lock().unwrap();
                assert_eq!(seen.len(), 1, "{status} {mode}");
                let req = &seen[0].1["request"];
                assert_eq!(req["userInfo"]["username"], "system:kube-controller-manager");
                assert_eq!(req["object"]["metadata"]["resourceVersion"], "999999");
                assert_eq!(req["oldObject"], dra_api::convert("ResourceClaim", "v1beta1", before.clone()));
                match mode {
                    "leave" => {
                        assert!(updated.unwrap_err().is_conflict());
                        assert_eq!(stored, before);
                    }
                    "race" => {
                        assert!(updated.unwrap_err().is_conflict());
                        assert_eq!(stored["metadata"]["annotations"]["mode"], "concurrent");
                    }
                    _ => {
                        assert_eq!(updated.unwrap(), dra_api::convert("ResourceClaim", "v1beta1", stored.clone()));
                        if status {
                            assert_eq!(stored["status"], json!({"reservedFor": []}));
                        } else {
                            assert_eq!(stored["metadata"]["annotations"]["mode"], mode);
                        }
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn dra_claim_validates_metadata_and_decodes_each_webhook_patch() {
        use crate::kube::controllers::dra::{CLAIMS, GROUP};

        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.enable_dra_for_test();
        let api = Arc::new(state);
        api.create_object(GROUP, CLAIMS, Some("default"), json!({"metadata": {"name": "claim"}, "spec": {}})).unwrap();
        let s = server(Duration::ZERO, Box::new(|path, body| {
            let mode = util::s(body, "/request/object/metadata/annotations/mode");
            let ops = if path.starts_with("/first") {
                match mode {
                    "invalid-label" => json!([{"op": "add", "path": "/metadata/labels", "value": {"project": "wrong label"}}]),
                    "number" => json!([{"op": "add", "path": "/metadata/resourceVersion", "value": 123}]),
                    "string" => json!([{"op": "add", "path": "/metadata/resourceVersion", "value": "123"}]),
                    _ => json!([]),
                }
            } else if path.starts_with("/second") && matches!(mode, "string" | "number") {
                json!([{"op": "add", "path": "/metadata/resourceVersion", "value": body["request"]["oldObject"]["metadata"]["resourceVersion"]}])
            } else {
                json!([])
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        let rules = json!({"rules": [{
            "operations": ["CREATE", "UPDATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": [CLAIMS]
        }]});
        webhook_config(&api, true, "mutate", json!([
            url_hook("first.example.com", &s, "/first", rules.clone()),
            url_hook("second.example.com", &s, "/second", rules.clone()),
        ]));
        webhook_config(&api, false, "validate", json!([url_hook("validate.example.com", &s, "/validate", rules)]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(super::super::server::serve_listener(api.clone(), listener));
        let path = "/apis/resource.k8s.io/v1beta1/namespaces/default/resourceclaims";
        for (method, name, mode, status, calls) in [
            (hyper::Method::POST, "new", "invalid-label", StatusCode::UNPROCESSABLE_ENTITY, 2),
            (hyper::Method::PUT, "claim", "invalid-label", StatusCode::UNPROCESSABLE_ENTITY, 2),
            (hyper::Method::PUT, "claim", "client-label", StatusCode::UNPROCESSABLE_ENTITY, 2),
            (hyper::Method::PUT, "claim", "number", StatusCode::INTERNAL_SERVER_ERROR, 1),
            (hyper::Method::PUT, "claim", "string", StatusCode::OK, 3),
        ] {
            let before = api.get_object(GROUP, CLAIMS, "default", name);
            let url = if method == hyper::Method::POST { path.to_string() } else { format!("{path}/{name}") };
            let mut body = json!({"metadata": {"name": name, "annotations": {"mode": mode}}, "spec": {}});
            if mode == "client-label" {
                body["metadata"]["labels"] = json!({"project": "wrong label"});
            }
            s.seen.lock().unwrap().clear();
            let response = endpoint.send(method, &url, Some("application/json"), body.to_string().into_bytes()).await.unwrap();
            assert_eq!(response.status(), status, "{mode}");
            if status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::INTERNAL_SERVER_ERROR {
                let error: Value = serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
                let field = if mode == "number" { "metadata.resourceVersion" } else { "metadata.labels" };
                assert!(util::s(&error, "/message").contains(field), "{error}");
            }
            let seen = s.seen.lock().unwrap();
            assert_eq!(seen.len(), calls, "{mode}");
            if mode == "string" {
                assert_eq!(seen[1].1["request"]["object"]["metadata"]["resourceVersion"], "123");
                assert_eq!(seen[2].1["request"]["object"]["metadata"]["resourceVersion"], before.unwrap()["metadata"]["resourceVersion"]);
            } else {
                assert_eq!(api.get_object(GROUP, CLAIMS, "default", name), before);
            }
        }
    }

    #[tokio::test]
    async fn dra_claim_status_admission_resets_spec_and_metadata_after_mutation() {
        const GROUP: &str = "resource.k8s.io";
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.enable_dra_for_test();
        let api = Arc::new(api);
        api.create_object(GROUP, "resourceclaims", Some("default"), json!({
            "metadata": {"name": "claim", "labels": {"label": "stored"}, "annotations": {"note": "stored"}, "finalizers": ["example.com/keep"]},
            "spec": {}
        })).unwrap();
        let submitted_spec = json!({"devices": {"requests": [
            {"name": "submitted", "deviceClassName": "test.example.com", "tolerations": [{"key": "taint"}]},
            {"name": "prioritized", "firstAvailable": [
                {"name": "exact", "deviceClassName": "test.example.com", "count": 0},
                {"name": "all", "deviceClassName": "test.example.com", "allocationMode": "All"}
            ]}
        ]}});
        let mut defaulted_spec = submitted_spec.clone();
        defaulted_spec["devices"]["requests"][0]["allocationMode"] = json!("ExactCount");
        defaulted_spec["devices"]["requests"][0]["count"] = json!(1);
        defaulted_spec["devices"]["requests"][0]["tolerations"][0]["operator"] = json!("Equal");
        defaulted_spec["devices"]["requests"][1]["firstAvailable"][0]["allocationMode"] = json!("ExactCount");
        defaulted_spec["devices"]["requests"][1]["firstAvailable"][0]["count"] = json!(1);
        let s = server(Duration::ZERO, Box::new(|path, body| {
            if path.starts_with("/validate") {
                return review(body, json!({"allowed": true}));
            }
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(json!([
                {"op": "add", "path": "/metadata/labels", "value": {"label": "wrong label"}},
                {"op": "remove", "path": "/metadata/finalizers"},
                {"op": "add", "path": "/spec", "value": {"devices": {"requests": [{"name": "mutated"}]}}},
                {"op": "add", "path": "/status", "value": {"reservedFor": []}}
            ]))}))
        })).await;
        let rules = json!({"rules": [{
            "operations": ["UPDATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": ["resourceclaims/status"]
        }]});
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/mutate", rules.clone())]));
        webhook_config(&api, false, "validate", json!([url_hook("validate.example.com", &s, "/validate", rules)]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(super::super::server::serve_listener(api.clone(), listener));
        let path = "/apis/resource.k8s.io/v1beta1/namespaces/default/resourceclaims/claim/status";
        for (method, content_type) in [
            (hyper::Method::PUT, "application/json"),
            (hyper::Method::PATCH, "application/strategic-merge-patch+json"),
            (hyper::Method::PATCH, "application/merge-patch+json"),
            (hyper::Method::PATCH, "application/apply-patch+yaml"),
        ] {
            s.seen.lock().unwrap().clear();
            let mut url = format!("{path}?fieldManager=status-tester");
            if content_type == "application/apply-patch+yaml" {
                url.push_str("&force=true");
            }
            let updated = endpoint.json_typed(method, &url, content_type, Some(&json!({
                "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
                "spec": submitted_spec,
                "metadata": {"name": "claim", "labels": {"label": "submitted"}, "annotations": {"note": "submitted"}, "finalizers": ["example.com/submitted"]},
                "status": {}
            }))).await.unwrap();
            let seen = s.seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            assert_eq!(seen[0].1["request"]["object"]["spec"], defaulted_spec);
            let candidate = &seen[0].1["request"]["object"]["metadata"];
            assert_eq!(candidate["labels"]["label"], "submitted");
            assert_eq!(candidate["annotations"]["note"], "submitted");
            if matches!(content_type, "application/apply-patch+yaml" | "application/strategic-merge-patch+json") {
                assert_eq!(candidate["finalizers"], json!(["example.com/keep", "example.com/submitted"]));
            } else {
                assert_eq!(candidate["finalizers"], json!(["example.com/submitted"]));
            }
            let stored = api.get_object(GROUP, "resourceclaims", "default", "claim").unwrap();
            for obj in [&seen[1].1["request"]["object"], &updated, &stored] {
                assert_eq!(obj["metadata"]["labels"]["label"], "stored");
                assert_eq!(obj["metadata"]["annotations"]["note"], "stored");
                assert_eq!(obj["metadata"]["finalizers"], json!(["example.com/keep"]));
                assert_eq!(obj["spec"], json!({}));
                assert_eq!(obj["status"], json!({"reservedFor": []}));
            }
        }
    }

    #[tokio::test]
    async fn dra_claim_template_webhook_decodes_annotation_strings() {
        const GROUP: &str = "resource.k8s.io";
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.enable_dra_for_test();
        let api = Arc::new(api);
        let s = server(Duration::ZERO, Box::new(|path, body| {
            if path.starts_with("/observe") || util::s(body, "/request/name") == "client-null" {
                return review(body, json!({"allowed": true}));
            }
            let value = match util::s(body, "/request/name") {
                "null-value" => Value::Null,
                "number-value" => json!(3),
                _ => json!({"nested": "value"}),
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(json!([
                {"op": "add", "path": "/spec/metadata/annotations", "value": {"example.com/note": value}}
            ]))}))
        })).await;
        let rules = json!({"rules": [{
            "operations": ["CREATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": ["resourceclaimtemplates"]
        }]});
        webhook_config(&api, true, "mutate", json!([
            url_hook("mutate.example.com", &s, "/mutate", rules.clone()),
            url_hook("observe.example.com", &s, "/observe", rules)
        ]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(super::super::server::serve_listener(api.clone(), listener));
        let path = "/apis/resource.k8s.io/v1beta1/namespaces/default/resourceclaimtemplates";
        for (name, code) in [
            ("client-null", StatusCode::CREATED),
            ("null-value", StatusCode::CREATED),
            ("number-value", StatusCode::INTERNAL_SERVER_ERROR),
            ("object-value", StatusCode::INTERNAL_SERVER_ERROR),
        ] {
            s.seen.lock().unwrap().clear();
            let mut body = json!({"metadata": {"name": name}, "spec": {"metadata": {}, "spec": {}}});
            if name == "client-null" {
                body["metadata"]["annotations"] = json!({"outer": null});
                body["spec"]["metadata"]["annotations"] = json!({"example.com/note": null, "example.com/keep": "kept"});
            }
            let response = endpoint.send(hyper::Method::POST, path, Some("application/json"), body.to_string().into_bytes()).await.unwrap();
            assert_eq!(response.status(), code, "{name}");
            let stored = api.get_object(GROUP, "resourceclaimtemplates", "default", name);
            let seen = s.seen.lock().unwrap();
            if code == StatusCode::CREATED {
                assert_eq!(seen.len(), 2);
                if name == "client-null" {
                    assert_eq!(seen[0].1["request"]["object"]["spec"]["metadata"]["annotations"], json!({"example.com/note": "", "example.com/keep": "kept"}));
                    assert_eq!(stored.as_ref().unwrap()["metadata"]["annotations"]["outer"], "");
                }
                assert_eq!(seen[1].1["request"]["object"]["spec"]["metadata"]["annotations"]["example.com/note"], "");
                assert_eq!(stored.unwrap()["spec"]["metadata"]["annotations"]["example.com/note"], "");
            } else {
                assert_eq!(seen.len(), 1);
                assert!(stored.is_none());
            }
        }
    }

    #[test]
    fn rules_match_wildcards_subresources_versions_and_scope() {
        let rt = rt();
        let a = Attributes { rt: &rt, operation: "UPDATE", namespace: "x", name: "n", sub: None, old: None, dry_run: false, user: None };
        let rule = |resources: Value| json!({"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": resources});
        assert!(rule_matches(&rule(json!(["*"])), &a));
        assert!(!rule_matches(&rule(json!(["certificaterequests/*"])), &a));
        assert!(!rule_matches(&json!({"operations": ["UPDATE"], "apiGroups": ["cert-manager.io"], "apiVersions": ["v1alpha1"], "resources": ["*"]}), &a));
        assert!(!rule_matches(&json!({"operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["*"], "resources": ["*"]}), &a));
        assert!(!rule_matches(&json!({"apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"]}), &a));
        assert!(rule_matches(&json!({"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"], "scope": "Namespaced"}), &a));

        let status = Attributes { sub: Some("status"), ..a };
        assert!(!rule_matches(&rule(json!(["*"])), &status));
        assert!(rule_matches(&rule(json!(["certificaterequests/*"])), &status));
        assert!(rule_matches(&rule(json!(["*/status"])), &status));
        assert!(!rule_matches(&rule(json!(["*/scale"])), &status));
        assert!(!rule_matches(&rule(json!(["orders/*"])), &status));

        let cluster = ResourceType { namespaced: false, ..rt.clone() };
        let c = Attributes { rt: &cluster, operation: "CREATE", namespace: "", name: "n", sub: None, old: None, dry_run: false, user: None };
        assert!(rule_matches(&json!({"operations": ["CREATE"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"], "scope": "Cluster"}), &c));
        assert!(!rule_matches(&json!({"operations": ["CREATE"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"], "scope": "Namespaced"}), &c));
    }

    #[test]
    fn webhooks_without_matching_rules_or_rules_are_skipped() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        let a = attrs(&pods, "CREATE");
        assert!(!webhook_matches(&api, &json!({"name": "h"}), &a, &pod()));
        let rules = json!({"rules": [{"operations": ["DELETE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]}]});
        assert!(!webhook_matches(&api, &rules, &a, &pod()));
        let rules = json!({"rules": [{"operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]}], "objectSelector": null, "namespaceSelector": null});
        assert!(webhook_matches(&api, &rules, &a, &pod()));
    }

    #[test]
    fn object_selector_matches_the_new_or_the_old_object() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        let hook = |labels: Value| json!({"rules": serde_json::from_str::<Value>(ALL_PODS).unwrap(), "objectSelector": {"matchLabels": labels}});
        let a = attrs(&pods, "CREATE");
        assert!(webhook_matches(&api, &hook(json!({"app": "a"})), &a, &pod()));
        assert!(!webhook_matches(&api, &hook(json!({"app": "b"})), &a, &pod()));
        let old = json!({"metadata": {"name": "p", "labels": {"app": "b"}}});
        let update = Attributes { old: Some(&old), ..attrs(&pods, "UPDATE") };
        assert!(webhook_matches(&api, &hook(json!({"app": "b"})), &update, &pod()));
        assert!(!webhook_matches(&api, &hook(json!({"app": "c"})), &update, &pod()));
        let expr = json!({"rules": serde_json::from_str::<Value>(ALL_PODS).unwrap(), "objectSelector": {"matchExpressions": [{"key": "app", "operator": "Exists"}]}});
        assert!(webhook_matches(&api, &expr, &a, &pod()));
    }

    #[test]
    fn namespace_selector_reads_the_namespace_labels_and_its_name_label() {
        let api = api();
        put(&api, "", "namespaces", "", json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": "prod", "labels": {"env": "prod"}}}));
        put(&api, "", "namespaces", "", json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": "bare"}}));
        let pods = api.resource("", "pods").unwrap();
        let hook = |labels: Value| json!({"rules": [{"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"]}], "namespaceSelector": {"matchLabels": labels}});
        let in_ns = |ns: &'static str| Attributes { namespace: ns, ..attrs(&pods, "CREATE") };
        assert!(webhook_matches(&api, &hook(json!({"env": "prod"})), &in_ns("prod"), &pod()));
        assert!(!webhook_matches(&api, &hook(json!({"env": "prod"})), &in_ns("bare"), &pod()));
        assert!(webhook_matches(&api, &hook(json!({"kubernetes.io/metadata.name": "bare"})), &in_ns("bare"), &pod()));
        assert!(webhook_matches(&api, &hook(json!({"kubernetes.io/metadata.name": "ghost"})), &in_ns("ghost"), &pod()));
        assert!(!webhook_matches(&api, &hook(json!({"env": "prod"})), &in_ns("ghost"), &pod()));
        // An empty selector matches everything.
        assert!(webhook_matches(&api, &json!({"rules": [{"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"]}], "namespaceSelector": {}}), &in_ns("ghost"), &pod()));

        // Cluster-scoped objects are not filtered, a Namespace by its own labels.
        let nodes = api.resource("", "nodes").unwrap();
        let node = Attributes { namespace: "", ..attrs(&nodes, "CREATE") };
        assert!(webhook_matches(&api, &hook(json!({"env": "prod"})), &node, &json!({"metadata": {"name": "n1"}})));
        let namespaces = api.resource("", "namespaces").unwrap();
        let ns = Attributes { namespace: "", name: "new", ..attrs(&namespaces, "CREATE") };
        assert!(webhook_matches(&api, &hook(json!({"env": "dev"})), &ns, &json!({"metadata": {"name": "new", "labels": {"env": "dev"}}})));
        assert!(!webhook_matches(&api, &hook(json!({"env": "prod"})), &ns, &json!({"metadata": {"name": "new", "labels": {"env": "dev"}}})));
        assert!(webhook_matches(&api, &hook(json!({"kubernetes.io/metadata.name": "new"})), &ns, &json!({"metadata": {"name": "new"}})));
    }

    #[test]
    fn match_conditions_distinguish_false_from_evaluation_errors() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        let evaluate = |a: &Attributes<'_>, exprs: &[&str]| {
            let conds = json!(exprs.iter().enumerate().map(|(i, e)| json!({"name": format!("c{i}"), "expression": e})).collect::<Vec<_>>());
            match_conditions(Some(&conds), false, &mut cel_env(&api, a, &pod()))
        };
        let a = attrs(&pods, "CREATE");
        assert!(evaluate(&a, &["object.metadata.name == 'p'", "request.operation == 'CREATE'"]).unwrap());
        assert!(!evaluate(&a, &["object.metadata.nope.deeper == 1", "request.namespace == 'other'"]).unwrap());
        assert!(evaluate(&a, &["object.metadata.nope.deeper == 1"]).is_err());
        assert!(evaluate(&a, &[]).unwrap());
        let old = pod();
        let delete = Attributes { old: Some(&old), ..attrs(&pods, "DELETE") };
        assert!(evaluate(&delete, &["object == null && oldObject.metadata.name == 'p'"]).unwrap());
        let dry = Attributes { dry_run: true, sub: Some("status"), ..attrs(&pods, "UPDATE") };
        assert!(evaluate(&dry, &["request.dryRun && request.subResource == 'status' && request.userInfo.username == 'system:admin'"]).unwrap());
    }

    #[tokio::test]
    async fn webhook_match_errors_follow_failure_policy() {
        let pods = api().resource("", "pods").unwrap();
        let a = attrs(&pods, "CREATE");
        let s = server(Duration::ZERO, Box::new(|_, body| review(body, json!({"allowed": true})))).await;
        for policy in ["Fail", "Ignore"] {
            let api = api();
            let hook = url_hook("condition.example.com", &s, "/", json!({
                "failurePolicy": policy,
                "matchConditions": [{"name": "check", "expression": "object.metadata.missing == 'fixture'"}],
            }));
            webhook_config(&api, false, "condition", json!([hook]));
            let result = admit(&api, &a, pod()).await;
            if policy == "Fail" {
                assert!(result.unwrap_err().message.contains("failed evaluating match conditions"));
            } else {
                assert_eq!(result.unwrap(), pod());
            }
        }
        assert!(s.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn match_conditions_use_null_namespace_and_apply_aggregate_failure_policy() {
        let pods = api().resource("", "pods").unwrap();
        let a = attrs(&pods, "CREATE");
        let s = server(Duration::ZERO, Box::new(|_, body| review(body, json!({"allowed": true})))).await;
        let namespace_match = json!([{"name": "namespace", "expression": "namespaceObject == null"}]);
        let mut expensive = vec![json!({"name": "skip", "expression": "false"})];
        for i in 0..8 {
            expensive.push(json!({
                "name": format!("check-{i}"),
                "expression": "authorizer.requestResource.check('get').allowed()",
            }));
        }
        for (conditions, failure_policy, rejects) in [
            (namespace_match.clone(), "Fail", false),
            (json!(expensive), "Fail", true),
            (json!(expensive), "Ignore", false),
        ] {
            let api = api();
            assert!(api.get_object("", "namespaces", "", a.namespace).is_some());
            let hook = url_hook("condition.example.com", &s, "/", json!({
                "failurePolicy": failure_policy, "matchConditions": conditions
            }));
            webhook_config(&api, false, "condition", json!([hook]));
            let result = admit(&api, &a, pod()).await;
            assert_eq!(result.is_err(), rejects, "{result:?}");
            if let Err(error) = result {
                assert!(error.message.contains("cost budget"), "{error}");
            }

            policy(&api, "p", json!({
                "failurePolicy": failure_policy,
                "matchConditions": conditions,
                "validations": [{"expression": "namespaceObject.metadata.name != 'default'", "message": "namespace available in validation"}],
            }));
            binding(&api, "binding", json!({"policyName": "p", "validationActions": ["Deny"]}));
            let error = denial(&api, &a, &pod());
            if conditions == namespace_match {
                assert!(error.unwrap().2.contains("namespace available in validation"));
            } else if rejects {
                assert!(error.unwrap().2.contains("cost budget"));
            } else {
                assert!(error.is_none());
            }
        }
        assert_eq!(s.seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_scale_webhook_sees_the_controller_identity_and_replica_change() {
        let api = api();
        let deployments = api.resource("apps", "deployments").unwrap();
        webhook_config(&api, false, "scale", json!([{
            "name": "scale.example.com",
            "rules": [{"operations": ["UPDATE"], "apiGroups": ["apps"], "apiVersions": ["v1"], "resources": ["deployments/scale"]}],
            "matchConditions": [{"name": "up", "expression": "object.spec.replicas > oldObject.spec.replicas && request.userInfo.username == 'system:kube-controller-manager' && 'system:authenticated' in request.userInfo.groups"}]
        }]));
        let current = json!({"apiVersion": "autoscaling/v1", "kind": "Scale", "metadata": {"name": "web", "namespace": "default"}, "spec": {"replicas": 1}});
        let mut up = current.clone();
        up["spec"]["replicas"] = json!(3);
        assert!(!api.scale_update_is_remote(&deployments, "default", "web", &current, &current));
        assert!(api.scale_update_is_remote(&deployments, "default", "web", &current, &up));
    }

    #[tokio::test]
    async fn admit_without_configurations_or_for_webhook_configurations_returns_the_object() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        assert_eq!(admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap(), pod());
        // A configuration whose webhook cannot be reached does not apply to its own group.
        webhook_config(&api, false, "v", json!([{"name": "v.example.com", "clientConfig": {"url": "https://127.0.0.1:1/"}, "rules": [{"operations": ["*"], "apiGroups": ["*"], "apiVersions": ["*"], "resources": ["*"]}]}]));
        let vwc = api.resource("admissionregistration.k8s.io", "validatingwebhookconfigurations").unwrap();
        let obj = json!({"metadata": {"name": "x"}});
        assert_eq!(admit(&api, &Attributes { namespace: "", ..attrs(&vwc, "CREATE") }, obj.clone()).await.unwrap(), obj);
        assert!(admit(&api, &attrs(&pods, "CREATE"), pod()).await.is_err());
    }

    #[tokio::test]
    async fn malformed_binding_patch_stops_before_the_next_webhook() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|path, request| {
            let value = if path.starts_with("/invalid") { json!(7) } else { json!("node-a") };
            let patch = b64_patch(json!([{"op": "replace", "path": "/target/name", "value": value}]));
            review(request, json!({"allowed": true, "patchType": "JSONPatch", "patch": patch}))
        })).await;
        let rules = json!({"rules": [{"operations": ["CREATE"], "apiGroups": [""],
            "apiVersions": ["v1"], "resources": ["pods/binding"]}]});
        webhook_config(&api, true, "binding", json!([
            url_hook("invalid.example.com", &s, "/invalid", rules.clone()),
            url_hook("restore.example.com", &s, "/restore", rules),
        ]));
        let pods = api.resource("", "pods").unwrap();
        let binding = ResourceType { kind: "Binding".into(), ..pods };
        let request = Attributes { sub: Some("binding"), ..attrs(&binding, "CREATE") };
        let object = json!({"apiVersion": "v1", "kind": "Binding", "metadata": {"name": "p"},
            "target": {"kind": "Node", "name": "node-a"}});
        let error = admit(&api, &request, object).await.unwrap_err();
        assert!(error.to_string().contains("binding target.name must be a string"), "{error}");
        let seen = s.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0.starts_with("/invalid"));
    }

    #[tokio::test]
    async fn binding_normalizes_null_map_entries_between_webhooks() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|path, request| {
            let response = if path.starts_with("/first") {
                let ops = json!([
                    {"op":"add", "path":"/metadata/labels", "value":{"zone":null}},
                    {"op":"add", "path":"/metadata/annotations", "value":{"note":null}}
                ]);
                json!({"allowed":true, "patchType":"JSONPatch", "patch":b64_patch(ops)})
            } else {
                let metadata = &request["request"]["object"]["metadata"];
                json!({"allowed":metadata["labels"]["zone"] == "" && metadata["annotations"]["note"] == ""})
            };
            review(request, response)
        })).await;
        let rules = json!({"rules":[{"operations":["CREATE"],"apiGroups":[""],"apiVersions":["v1"],"resources":["pods/binding"]}]});
        webhook_config(&api, true, "binding-maps", json!([
            url_hook("first.example.com", &s, "/first", rules.clone()),
            url_hook("second.example.com", &s, "/second", rules),
        ]));
        let pods = api.resource("", "pods").unwrap();
        let binding = ResourceType { kind: "Binding".into(), ..pods };
        let request = Attributes { sub: Some("binding"), ..attrs(&binding, "CREATE") };
        let object = json!({"apiVersion":"v1", "kind":"Binding", "metadata":{"name":"p"},
            "target":{"kind":"Node", "name":"node-a"}});
        admit(&api, &request, object).await.unwrap();
        assert_eq!(s.seen.lock().unwrap().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn controller_retries_when_a_victim_status_webhook_returns_404() {
        controller_retries_after_victim_denial("UPDATE", "pods/status").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn controller_retries_when_a_victim_delete_webhook_returns_404() {
        controller_retries_after_victim_denial("DELETE", "pods").await;
    }

    async fn controller_retries_after_victim_denial(operation: &'static str, resource: &str) {
        use std::sync::atomic::{AtomicBool, Ordering};

        let api = api();
        put(&api, "", "nodes", "", json!({"apiVersion":"v1", "kind":"Node",
            "metadata":{"name":"node-a"}, "status":{"allocatable":{"cpu":"1","memory":"1Gi","pods":"10"},
            "conditions":[{"type":"Ready","status":"True"}]}}));
        let container = json!({"name":"work","image":"nginx","resources":{"requests":{"cpu":"1"}}});
        put(&api, "", "pods", "default", json!({"apiVersion":"v1", "kind":"Pod",
            "metadata":{"name":"victim","namespace":"default","uid":"victim-uid"},
            "spec":{"priority":1,"nodeName":"node-a","containers":[container.clone()]}}));
        put(&api, "", "pods", "default", json!({"apiVersion":"v1", "kind":"Pod",
            "metadata":{"name":"pending","namespace":"default","uid":"pending-uid"},
            "spec":{"priority":10,"containers":[container]}}));
        let rejected = AtomicBool::new(false);
        let s = server(Duration::ZERO, Box::new(move |_, request| {
            let preempting = operation == "DELETE"
                || request["request"]["object"]["status"]["conditions"].as_array().is_some_and(|conditions| {
                    conditions.iter().any(|condition| condition["type"] == "DisruptionTarget")
                });
            let first_attempt = request["request"]["name"] == "victim"
                && preempting && !rejected.swap(true, Ordering::SeqCst);
            let response = if first_attempt {
                json!({"allowed":false,"status":{"code":404,"message":"retry after temporary denial"}})
            } else {
                json!({"allowed":true})
            };
            review(request, response)
        })).await;
        webhook_config(&api, false, "victim", json!([url_hook("victim.example.com", &s, "/", json!({
            "rules":[{"operations":[operation],"apiGroups":[""],"apiVersions":["v1"],"resources":[resource]}]
        }))]));
        let worker = tokio::spawn(super::super::controllers::run(api.clone()));
        let result = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let pending = api.get_object("", "pods", "default", "pending").unwrap();
                if pending["status"]["nominatedNodeName"] == "node-a" || pending["spec"]["nodeName"] == "node-a" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await;
        worker.abort();
        result.expect("controller never retried the pending Pod after the victim admission denial");
        let victim = api.get_object("", "pods", "default", "victim");
        assert!(victim.is_none_or(|pod| pod["metadata"]["deletionTimestamp"].is_string()));
        assert!(s.seen.lock().unwrap().iter().filter(|(_, request)| request["request"]["name"] == "victim").count() >= 2);
    }

    #[tokio::test]
    async fn mutating_webhooks_patch_in_name_order_and_get_an_admission_review() {
        let api = api();
        let s = server(
            Duration::ZERO,
            Box::new(|path: &str, body: &Value| {
                let op = if path.starts_with("/first") {
                    json!([{"op": "add", "path": "/metadata/labels/first", "value": "yes"}])
                } else {
                    // Sees the first webhook's change.
                    let seen = body.pointer("/request/object/metadata/labels/first").cloned().unwrap_or_default();
                    json!([{"op": "add", "path": "/metadata/labels/second", "value": seen}])
                };
                review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(op)}))
            }),
        )
        .await;
        webhook_config(&api, true, "b-second", json!([url_hook("second.example.com", &s, "/second", json!({"timeoutSeconds": 7}))]));
        webhook_config(&api, true, "a-first", json!([url_hook("first.example.com", &s, "/first?x=1", json!({}))]));
        let pods = api.resource("", "pods").unwrap();
        let out = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap();
        assert_eq!(out["metadata"]["labels"], json!({"app": "a", "first": "yes", "second": "yes"}));

        let seen = s.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0, "/first?x=1&timeout=10s");
        assert_eq!(seen[1].0, "/second?timeout=7s");
        let review = &seen[0].1;
        assert_eq!(review["apiVersion"], "admission.k8s.io/v1");
        assert_eq!(review["kind"], "AdmissionReview");
        let req = &review["request"];
        assert_eq!(req["uid"].as_str().unwrap().len(), 32);
        assert_ne!(req["uid"], seen[1].1["request"]["uid"]);
        assert_eq!(req["kind"], json!({"group": "", "version": "v1", "kind": "Pod"}));
        assert_eq!(req["resource"], json!({"group": "", "version": "v1", "resource": "pods"}));
        assert_eq!(req["requestKind"], req["kind"]);
        assert_eq!(req["requestResource"], req["resource"]);
        assert_eq!((req["name"].as_str(), req["namespace"].as_str(), req["operation"].as_str()), (Some("p"), Some("default"), Some("CREATE")));
        assert_eq!(req["object"], pod());
        assert_eq!(req["oldObject"], Value::Null);
        assert_eq!(req["dryRun"], false);
        assert_eq!(req["options"]["kind"], "CreateOptions");
        assert_eq!(req["userInfo"]["username"], "system:admin");
        assert!(req.get("subResource").is_none());
    }

    #[tokio::test]
    async fn mutating_webhook_quantity_patch_tests_numeric_values_before_conversion() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|_, body| {
            let patch = br#"[
                {"op":"replace","path":"/spec/containers/0/resources/requests/cpu","value":1},
                {"op":"test","path":"/spec/containers/0/resources/requests/cpu","value":1},
                {"op":"replace","path":"/spec/containers/0/resources/requests/cpu","value":0.00100000000000000001}
            ]"#;
            let encoded = base64::engine::general_purpose::STANDARD.encode(patch);
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": encoded}))
        })).await;
        webhook_config(&api, true, "quantity", json!([url_hook("quantity.example.com", &s, "/", json!({}))]));
        let pods = api.resource("", "pods").unwrap();
        let mut object = pod();
        object["spec"]["containers"] = json!([{"resources": {"requests": {"cpu": "1m"}}}]);
        let out = admit(&api, &attrs(&pods, "CREATE"), object).await.unwrap();
        assert_eq!(out["spec"]["containers"][0]["resources"]["requests"]["cpu"], "2m");
    }

    #[tokio::test]
    async fn webhook_hpa_annotation_validation_matches_dry_run_and_persisted_writes() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|_, body| {
            let metrics = r#"[{"type":"Resource","resource":{"name":"memory","targetAverageValue":1e4294967296}}]"#;
            let patch = json!([{"op": "add", "path": "/metadata/annotations", "value": {
                "autoscaling.alpha.kubernetes.io/metrics": metrics
            }}]);
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(patch)}))
        })).await;
        webhook_config(&api, true, "hpa-quantity", json!([url_hook("hpa-quantity.example.com", &s, "/", json!({
            "rules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": ["autoscaling"],
                "apiVersions": ["v1"], "resources": ["horizontalpodautoscalers"]}]
        }))]));
        let hpa = ResourceType { version: "v1".into(), ..api.resource("autoscaling", "horizontalpodautoscalers").unwrap() };
        let object = json!({"apiVersion": "autoscaling/v1", "metadata": {"name": "p"}});
        for operation in ["CREATE", "UPDATE"] {
            for dry_run in [false, true] {
                let request = Attributes { dry_run, ..attrs(&hpa, operation) };
                let error = admit(&api, &request, object.clone()).await.unwrap_err();
                assert!(error.to_string().contains("numeric quantity exponent is out of range"), "{error}");
            }
        }
        assert_eq!(s.seen.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn csr_ordinary_update_restores_status_after_webhook_mutation() {
        use crate::kube::{certificates::GROUP, server::{Req, route}};
        let api = api();
        let plural = "certificatesigningrequests";
        let original = api.create_object(GROUP, plural, None, json!({
            "metadata":{"name":"client"}, "spec":{"signerName":"example.org/client","usages":["client auth"]}
        })).unwrap();
        let hook = server(Duration::ZERO, Box::new(|_, body| {
            let ops = json!([
                {"op":"add","path":"/metadata/labels","value":{"reviewed":"yes"}},
                {"op":"add","path":"/status","value":{"conditions":[{"type":"Approved","status":"True"}]}}
            ]);
            review(body, json!({"allowed":true,"patchType":"JSONPatch","patch":b64_patch(ops)}))
        })).await;
        let rules = json!([{"operations":["UPDATE"],"apiGroups":[GROUP],"apiVersions":["v1"],"resources":[plural]}]);
        webhook_config(&api, true, "csr", json!([url_hook("csr.example.org", &hook, "/mutate", json!({"rules":rules}))]));
        let req = Req::for_test(hyper::Method::PUT, "", "application/json", original.to_string().as_bytes());
        route(&api, &format!("/apis/{GROUP}/v1/{plural}/client"), &req, None).await.unwrap();
        let stored = api.get_object(GROUP, plural, "", "client").unwrap();
        assert_eq!(stored["metadata"]["labels"]["reviewed"], "yes");
        assert_eq!(stored["status"], original["status"]);
    }

    #[tokio::test]
    async fn csr_approval_patch_is_bound_to_the_version_reviewed() {
        use crate::kube::{certificates::GROUP, server::{Req, route}, store::resource_version};
        let api = api();
        let plural = "certificatesigningrequests";
        let original = api.create_object(GROUP, plural, None, json!({
            "metadata":{"name":"client"}, "spec":{"signerName":"example.org/client","usages":["client auth"]}
        })).unwrap();
        let rv = resource_version(&original).unwrap();
        let concurrent = api.clone();
        let hook = server(Duration::ZERO, Box::new(move |_, body| {
            let mut newer = concurrent.get_object(GROUP, plural, "", "client").unwrap();
            newer["status"] = json!({"conditions":[{"type":"Denied","status":"True"}]});
            concurrent.store().update(ObjectKey::new(GROUP, plural, "", "client"), newer, Some(rv)).unwrap();
            review(body, json!({"allowed":true}))
        })).await;
        let rules = json!([{"operations":["UPDATE"],"apiGroups":[GROUP],"apiVersions":["v1"],"resources":["certificatesigningrequests/approval"]}]);
        webhook_config(&api, false, "csr", json!([url_hook("csr.example.org", &hook, "/validate", json!({"rules":rules}))]));
        let path = format!("/apis/{GROUP}/v1/{plural}/client/approval");
        for version in [rv - 1, rv + 1, rv] {
            let body = json!({"metadata":{"resourceVersion":version.to_string()},
                "status":{"conditions":[{"type":"Approved","status":"True"}]}}).to_string();
            let req = Req::for_test(hyper::Method::PATCH, "", "application/merge-patch+json", body.as_bytes());
            let err = route(&api, &path, &req, None).await.unwrap_err();
            assert_eq!(err.code, hyper::StatusCode::CONFLICT, "{err}");
            assert_eq!(hook.seen.lock().unwrap().len(), usize::from(version == rv));
        }
        let stored = api.get_object(GROUP, plural, "", "client").unwrap();
        assert!(util::condition_true(&stored, "Denied"));
        assert!(!util::condition_true(&stored, "Approved"));
    }

    #[tokio::test]
    async fn dra_ordinary_put_preserves_mutated_and_concurrent_status() {
        const GROUP: &str = "resource.k8s.io";
        const CLAIMS: &str = "resourceclaims";
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.enable_dra_for_test();
        let api = Arc::new(state);
        let spec = json!({"devices": {"requests": [{"name": "gpu", "deviceClassName": "gpu.example.com"}]}});
        let mut claim = api.create_object(GROUP, CLAIMS, Some("default"), json!({
            "metadata": {"name": "claim"}, "spec": spec,
        })).unwrap();
        claim["status"]["allocation"] = json!({"devices": {"results": [
            {"driver": "gpu.example.com", "pool": "pool", "device": "a", "request": "gpu"}
        ]}});
        api.update_status(GROUP, CLAIMS, claim).unwrap();

        let concurrent = api.clone();
        let updated = std::sync::atomic::AtomicBool::new(false);
        let s = server(Duration::ZERO, Box::new(move |path, body| {
            if path.starts_with("/validate") {
                return review(body, json!({"allowed": body["request"]["object"]["status"] == body["request"]["oldObject"]["status"]}));
            }
            if !updated.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let mut claim = concurrent.get_object(GROUP, CLAIMS, "default", "claim").unwrap();
                claim["status"]["reservedFor"] = json!([{"resource": "pods", "name": "consumer", "uid": "consumer-uid"}]);
                concurrent.update_status(GROUP, CLAIMS, claim).unwrap();
            }
            let ops = json!([
                {"op": "remove", "path": "/status"},
                {"op": "add", "path": "/metadata/labels", "value": {"mutated": "yes"}}
            ]);
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        let rules = json!([{"operations": ["UPDATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": [CLAIMS]}]);
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/mutate", json!({"rules": rules}))]));
        webhook_config(&api, false, "validate", json!([url_hook("validate.example.com", &s, "/validate", json!({"rules": rules}))]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(super::super::server::serve_listener(api, listener));
        let object = endpoint.json(hyper::Method::PUT, "/apis/resource.k8s.io/v1beta1/namespaces/default/resourceclaims/claim", Some(&json!({
            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
            "metadata": {"name": "claim"}, "spec": spec,
        }))).await.unwrap();
        assert_eq!(object["status"]["reservedFor"][0]["uid"], "consumer-uid");
        assert_eq!(object["metadata"]["labels"]["mutated"], "yes");
        assert_eq!(s.seen.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn dual_stack_service_allocation_follows_mutating_admission() {
        use crate::kube::server::{Req, route};
        use hyper::Method;

        let mut api = api();
        Arc::get_mut(&mut api).unwrap().network.service_cidr_v6 = Some("fd43:43:43::/124".into());
        let s = server(Duration::ZERO, Box::new(|path, body| {
            let name = util::s(body, "/request/name");
            let spec = &body["request"]["object"]["spec"];
            if path.starts_with("/validate") {
                let allocated = spec["clusterIPs"].as_array().is_some_and(|ips| {
                    ips.len() == 2 && ips[0] == spec["clusterIP"]
                        && ips[1].as_str().is_some_and(|ip| ip.starts_with("fd43:43:43:"))
                });
                let node_port = spec["ports"][0]["nodePort"].as_i64();
                let health_port = spec["healthCheckNodePort"].as_i64();
                let ports_allocated = node_port.is_some() && health_port.is_some() && node_port != health_port;
                return review(body, json!({"allowed": allocated && ports_allocated
                    && spec["type"] == "LoadBalancer" && spec["externalTrafficPolicy"] == "Local"}));
            }
            let mut ops = vec![
                json!({"op": "add", "path": "/spec/ipFamilyPolicy", "value": "RequireDualStack"}),
                json!({"op": "add", "path": "/spec/type", "value": "LoadBalancer"}),
                json!({"op": "add", "path": "/spec/externalTrafficPolicy", "value": "Local"}),
            ];
            if name == "invalid" {
                ops.push(json!({"op": "add", "path": "/spec/ipFamilies", "value": ["IPv4", "IPv4"]}));
            }
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(json!(ops))}))
        })).await;
        let rules = json!({"rules": [{
            "operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services"],
        }]});
        webhook_config(&api, true, "services", json!([url_hook("mutate.example.com", &s, "/mutate", rules.clone())]));
        webhook_config(&api, false, "services", json!([url_hook("validate.example.com", &s, "/validate", rules)]));
        let base = "/api/v1/namespaces/default/services";
        let single = json!({"ports": [{"port": 80}], "ipFamilyPolicy": "SingleStack"});

        // Repeat dry runs beyond the subnet capacity, then create for real.
        // Dry-run allocation must leave the same candidate available.
        let create = |name: &str, query: &str| Req::for_test(Method::POST, query, "application/json",
            json!({"metadata": {"name": name}, "spec": single}).to_string().as_bytes());
        for _ in 0..16 {
            let response = route(&api, base, &create("dry", "dryRun=All"), None).await.unwrap();
            assert_eq!(response.status(), StatusCode::CREATED);
        }
        assert!(api.get_object("", "services", "default", "dry").is_none());
        let error = route(&api, base, &create("invalid", "dryRun=All"), None).await.unwrap_err();
        assert_eq!(error.code, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(error.message.contains("distinct"), "{error}");
        assert!(!s.seen.lock().unwrap().iter().any(|(path, review)| {
            path.starts_with("/validate") && util::s(review, "/request/name") == "invalid"
        }));

        let response = route(&api, base, &create("created", ""), None).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let created = api.get_object("", "services", "default", "created").unwrap();
        assert_eq!(created["spec"]["ipFamilies"], json!(["IPv4", "IPv6"]));

        let apply = json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": "applied"}, "spec": single});
        let apply_request = |query| Req::for_test(Method::PATCH, query, "application/apply-patch+yaml",
            apply.to_string().as_bytes());
        let applied_path = format!("{base}/applied");
        let dry_apply = apply_request("fieldManager=fixture&dryRun=All");
        assert_eq!(route(&api, &applied_path, &dry_apply, None).await.unwrap().status(), StatusCode::CREATED);
        assert!(api.get_object("", "services", "default", "applied").is_none());
        let live_apply = apply_request("fieldManager=fixture");
        assert_eq!(route(&api, &applied_path, &live_apply, None).await.unwrap().status(), StatusCode::CREATED);
        let applied = api.get_object("", "services", "default", "applied").unwrap();
        assert_eq!(applied["spec"]["ipFamilies"], json!(["IPv4", "IPv6"]));

        for (name, method, query, content_type) in [
            ("put", Method::PUT, "", "application/json"),
            ("patch", Method::PATCH, "", "application/merge-patch+json"),
            ("apply", Method::PATCH, "fieldManager=fixture", "application/apply-patch+yaml"),
        ] {
            let original = api.create_object("", "services", Some("default"),
                json!({"metadata": {"name": name}, "spec": single})).unwrap();
            let change = json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name}, "spec": single});
            let request = |query| Req::for_test(method.clone(), query, content_type, change.to_string().as_bytes());
            let path = format!("{base}/{name}");
            let dry_query = if query.is_empty() { "dryRun=All".into() } else { format!("{query}&dryRun=All") };
            assert_eq!(route(&api, &path, &request(&dry_query), None).await.unwrap().status(), StatusCode::OK);
            assert_eq!(api.get_object("", "services", "default", name).unwrap(), original);
            assert_eq!(route(&api, &path, &request(query), None).await.unwrap().status(), StatusCode::OK);
            let stored = api.get_object("", "services", "default", name).unwrap();
            assert_eq!(stored["spec"]["clusterIP"], original["spec"]["clusterIP"]);
            assert_eq!(stored["spec"]["ipFamilies"], json!(["IPv4", "IPv6"]));
            assert_eq!(stored["metadata"]["generation"], 2);
        }
    }

    #[tokio::test]
    async fn dual_stack_service_put_retries_against_live_ip_ownership() {
        use crate::kube::server::{Req, route};
        use hyper::Method;

        let mut api = api();
        Arc::get_mut(&mut api).unwrap().network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        let store = api.store_arc();
        // Interleave a downgrade and a second Service claiming the released IP
        // before the first request can commit its prepared PUT.
        let s = server(Duration::ZERO, Box::new(move |path, body| {
            if path.starts_with("/mutate") {
                let ops = json!([{"op": "replace", "path": "/spec/clusterIPs", "value": ["203.0.113.5"]}]);
                return review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}));
            }
            let name = util::s(body, "/request/name");
            let key = ObjectKey::new("", "services", "default", name);
            let mut current = store.get(&key).unwrap();
            if util::s(body, "/request/subResource") == "status"
                && body["request"]["object"]["spec"] != current["spec"]
            {
                return review(body, json!({"allowed": false}));
            }
            if current["spec"]["ipFamilyPolicy"] == "RequireDualStack" {
                let released = current["spec"]["clusterIPs"][1].clone();
                let primary = current["spec"]["clusterIP"].clone();
                current["spec"]["ipFamilyPolicy"] = json!("SingleStack");
                current["spec"]["clusterIPs"] = json!([primary]);
                current["spec"]["ipFamilies"] = json!(["IPv4"]);
                store.update(key, current, None).unwrap();
                let claimant = format!("{name}-claimant");
                store.create(ObjectKey::new("", "services", "default", &claimant), json!({
                    "metadata": {"name": claimant},
                    "spec": {"clusterIP": released, "clusterIPs": [released], "ipFamilies": ["IPv6"]},
                })).unwrap();
            }
            review(body, json!({"allowed": true}))
        })).await;
        webhook_config(&api, true, "service-status", json!([url_hook("rewrite.example.com", &s, "/mutate", json!({"rules": [{
            "operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services/status"],
        }]}))]));
        webhook_config(&api, false, "services", json!([url_hook("race.example.com", &s, "/validate", json!({"rules": [{
            "operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services", "services/status"],
        }]}))]));
        let base = "/api/v1/namespaces/default/services";
        for (name, sub, explicit_rv) in [
            ("replace", "", false),
            ("status-zero", "/status", false),
            ("status-explicit", "/status", true),
        ] {
            let spec = json!({"ports": [{"port": 80}], "ipFamilyPolicy": "RequireDualStack"});
            let original = api.create_object("", "services", Some("default"), json!({
                "metadata": {"name": name}, "spec": spec,
            })).unwrap();
            let mut body = json!({"metadata": {"name": name}, "spec": spec,
                "status": {"loadBalancer": {"ingress": [{"ip": "192.0.2.1"}]}}});
            if explicit_rv {
                body["metadata"]["resourceVersion"] = original["metadata"]["resourceVersion"].clone();
            } else if !sub.is_empty() {
                body["metadata"]["resourceVersion"] = json!("0");
            }
            let put = Req::for_test(Method::PUT, "", "application/json", body.to_string().as_bytes());
            let result = route(&api, &format!("{base}/{name}{sub}"), &put, None).await;
            let stored = api.get_object("", "services", "default", name).unwrap();
            let claimant = api.get_object("", "services", "default", &format!("{name}-claimant")).unwrap();
            assert_eq!(original["spec"]["clusterIPs"][1], claimant["spec"]["clusterIP"]);
            assert_eq!(stored["spec"]["clusterIP"], original["spec"]["clusterIP"]);
            if explicit_rv {
                assert_eq!(result.unwrap_err().code, StatusCode::CONFLICT);
            } else {
                assert_eq!(result.unwrap().status(), StatusCode::OK);
            }
            if sub.is_empty() {
                assert_eq!(stored["spec"]["ipFamilies"], json!(["IPv4", "IPv6"]));
                assert_ne!(stored["spec"]["clusterIPs"][1], claimant["spec"]["clusterIP"]);
            } else {
                assert_eq!(stored["spec"]["clusterIPs"], json!([original["spec"]["clusterIP"]]));
                if !explicit_rv {
                    assert_eq!(stored["status"], body["status"]);
                }
            }
        }
    }

    #[tokio::test]
    async fn service_allocations_follow_mutation_and_status_preserves_the_spec() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|path: &str, body: &Value| {
            if path.starts_with("/validate") {
                return review(body, json!({"allowed": true}));
            }
            let ops = if body.pointer("/request/dryRun") == Some(&Value::Bool(true)) {
                json!([{"op": "add", "path": "/metadata/finalizers", "value": ["bad/name/extra"]}])
            } else if body.pointer("/request/subResource").and_then(Value::as_str) == Some("status") {
                json!([{"op": "replace", "path": "/spec/ports/0/port", "value": 9000}])
            } else {
                json!([
                    {"op": "replace", "path": "/spec/type", "value": "LoadBalancer"},
                    {"op": "add", "path": "/spec/externalTrafficPolicy", "value": "Local"},
                ])
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        let rules = json!([{
            "operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"],
            "resources": ["services", "services/status"],
        }]);
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/mutate", json!({"rules": rules}))]));
        webhook_config(&api, false, "validate", json!([url_hook("validate.example.com", &s, "/validate", json!({"rules": rules}))]));
        let rt = api.resource("", "services").unwrap();
        let object = json!({
            "metadata": {"name": "svc", "namespace": "default"},
            "spec": {"type": "ClusterIP", "ports": [{"port": 80}]},
        });
        let mut allocation = api.service_allocation(false);
        let object = api.admit_write(&attrs(&rt, "CREATE"), object, &mut allocation).await.unwrap();
        assert_eq!(object["spec"]["type"], "LoadBalancer");
        assert!(object["spec"]["healthCheckNodePort"].is_number(), "{object}");
        assert!(object["spec"]["ports"][0]["nodePort"].is_number(), "{object}");
        let status = Attributes { sub: Some("status"), old: Some(&object), ..attrs(&rt, "UPDATE") };
        let updated = api.admit_write(&status, object.clone(), &mut allocation).await.unwrap();
        assert_eq!(updated["spec"], object["spec"]);
        let dry_run = Attributes { dry_run: true, ..status };
        let mut dry_allocation = api.service_allocation(true);
        let error = api.admit_write(&dry_run, object.clone(), &mut dry_allocation).await.unwrap_err();
        assert_eq!(error.code, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(error.message.contains("metadata.finalizers"), "{error}");
        let seen = s.seen.lock().unwrap();
        let validated: Vec<_> = seen.iter().filter(|(path, _)| path.starts_with("/validate")).collect();
        assert_eq!(validated.len(), 2, "the invalid mutation did not reach validating admission");
        for (_, request) in validated {
            assert_eq!(request.pointer("/request/object/spec"), Some(&object["spec"]));
        }
        assert_eq!(seen.len(), 5);
    }

    #[tokio::test]
    async fn mutating_webhooks_see_load_balancer_defaults_before_allocation() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|_: &str, body: &Value| review(body, json!({"allowed": true})))).await;
        let rules = json!([{
            "operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services"],
        }]);
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/mutate", json!({"rules": rules}))]));
        webhook_config(&api, false, "validate", json!([url_hook("validate.example.com", &s, "/validate", json!({"rules": rules}))]));
        let rt = api.resource("", "services").unwrap();
        let object = json!({
            "metadata": {"name": "svc", "namespace": "default"},
            "spec": {"type": "LoadBalancer", "ports": [{"port": 80}]},
        });
        let mut allocation = api.service_allocation(false);
        let stored = api.admit_write(&attrs(&rt, "CREATE"), object, &mut allocation).await.unwrap();
        assert!(stored["spec"]["ports"][0]["nodePort"].is_number(), "{stored}");
        assert_eq!(stored["spec"]["allocateLoadBalancerNodePorts"], true);
        assert_eq!(stored["spec"]["externalTrafficPolicy"], "Cluster");
        let seen = s.seen.lock().unwrap();
        let mutate = seen.iter().find(|(path, _)| path.starts_with("/mutate")).unwrap();
        let spec = &mutate.1["request"]["object"]["spec"];
        assert_eq!(spec["allocateLoadBalancerNodePorts"], true);
        assert_eq!(spec["externalTrafficPolicy"], "Cluster");
        assert!(spec["ports"][0].get("nodePort").is_none(), "allocation follows mutation: {spec}");
        let validate = seen.iter().find(|(path, _)| path.starts_with("/validate")).unwrap();
        assert_eq!(validate.1["request"]["object"]["spec"], stored["spec"]);
    }

    #[tokio::test]
    async fn each_webhook_sees_service_defaults_and_ports_are_reserved_after_mutation() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|path: &str, body: &Value| {
            if path.starts_with("/second") {
                return review(body, json!({"allowed": true}));
            }
            let ops = json!([{"op": "replace", "path": "/spec/type", "value": "LoadBalancer"}]);
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        }))
        .await;
        let rules = json!([{
            "operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services"],
        }]);
        webhook_config(&api, true, "a-first", json!([url_hook("first.example.com", &s, "/first", json!({"rules": rules.clone()}))]));
        webhook_config(&api, true, "b-second", json!([url_hook("second.example.com", &s, "/second", json!({"rules": rules}))]));
        let rt = api.resource("", "services").unwrap();
        let object = json!({
            "metadata": {"name": "svc", "namespace": "default"},
            "spec": {"ports": [{"port": 80}]},
        });
        let mut allocation = api.service_allocation(false);
        let stored = api.admit_write(&attrs(&rt, "CREATE"), object, &mut allocation).await.unwrap();
        let node_port = stored["spec"]["ports"][0]["nodePort"].as_i64().unwrap();
        assert_eq!(stored["spec"]["type"], "LoadBalancer");
        assert_eq!(stored["spec"]["sessionAffinity"], "None");
        assert_eq!(stored["spec"]["allocateLoadBalancerNodePorts"], true);
        assert_eq!(stored["spec"]["externalTrafficPolicy"], "Cluster");
        let (first, second) = {
            let seen = s.seen.lock().unwrap();
            let first = seen.iter().find(|(path, _)| path.starts_with("/first")).unwrap().1["request"]["object"]["spec"].clone();
            let second = seen.iter().find(|(path, _)| path.starts_with("/second")).unwrap().1["request"]["object"]["spec"].clone();
            (first, second)
        };
        assert_eq!(first["type"], "ClusterIP");
        assert_eq!(first["sessionAffinity"], "None");
        assert!(first.get("allocateLoadBalancerNodePorts").is_none(), "{first}");
        assert!(first.get("externalTrafficPolicy").is_none(), "{first}");
        assert!(first["ports"][0].get("nodePort").is_none(), "{first}");
        assert_eq!(second["type"], "LoadBalancer");
        assert_eq!(second["sessionAffinity"], "None");
        assert_eq!(second["allocateLoadBalancerNodePorts"], true);
        assert_eq!(second["externalTrafficPolicy"], "Cluster");
        assert!(second["ports"][0].get("nodePort").is_none(), "allocation follows every webhook: {second}");
        let clash = json!({
            "metadata": {"name": "other", "namespace": "default"},
            "spec": {"type": "NodePort", "ports": [{"port": 81, "nodePort": node_port}]},
        });
        let mut other = api.service_allocation(false);
        let err = api.admit_write(&Attributes { name: "other", ..attrs(&rt, "CREATE") }, clash, &mut other).await.unwrap_err();
        assert!(err.message.contains(&node_port.to_string()), "{}", err.message);
    }

    #[tokio::test]
    async fn client_ip_timeout_and_empty_protocol_are_defaulted_between_webhooks() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|path: &str, body: &Value| {
            if path.starts_with("/third") {
                return review(body, json!({"allowed": true}));
            }
            if path.starts_with("/second") && body["request"]["name"] == "switch-affinity" {
                let ops = json!([{"op": "replace", "path": "/spec/sessionAffinity", "value": "None"}]);
                return review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}));
            }
            if path.starts_with("/second") {
                return review(body, json!({"allowed": true}));
            }
            let ops = json!([
                {"op": "replace", "path": "/spec/type", "value": "LoadBalancer"},
                {"op": "replace", "path": "/spec/sessionAffinity", "value": "ClientIP"},
                {"op": "replace", "path": "/spec/ports/0/protocol", "value": ""},
                {"op": "add", "path": "/spec/ports/-", "value": {"name": "dns", "port": 53, "protocol": "UDP"}}
            ]);
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        }))
        .await;
        let rules = json!([{
            "operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services"],
        }]);
        webhook_config(&api, true, "a-first", json!([url_hook("first.example.com", &s, "/first", json!({"rules": rules.clone()}))]));
        webhook_config(&api, true, "b-second", json!([url_hook("second.example.com", &s, "/second", json!({"rules": rules.clone()}))]));
        webhook_config(&api, true, "c-third", json!([url_hook("third.example.com", &s, "/third", json!({"rules": rules}))]));
        let rt = api.resource("", "services").unwrap();
        let object = json!({
            "metadata": {"name": "svc", "namespace": "default"},
            "spec": {"ports": [{"name": "http", "port": 80, "protocol": ""}]},
        });
        let mut allocation = api.service_allocation(false);
        let stored = api.admit_write(&attrs(&rt, "CREATE"), object, &mut allocation).await.unwrap();
        assert_eq!(stored["spec"]["sessionAffinity"], "ClientIP");
        assert_eq!(stored["spec"]["sessionAffinityConfig"]["clientIP"]["timeoutSeconds"], 10800);
        assert_eq!(stored["spec"]["ports"][0]["protocol"], "TCP");
        assert_eq!(stored["spec"]["ports"][1]["protocol"], "UDP");
        assert!(stored["spec"]["ports"][0]["nodePort"].is_number(), "{stored}");
        let (first, second) = {
            let seen = s.seen.lock().unwrap();
            let first = seen.iter().find(|(path, _)| path.starts_with("/first")).unwrap().1["request"]["object"]["spec"].clone();
            let second = seen.iter().find(|(path, _)| path.starts_with("/second")).unwrap().1["request"]["object"]["spec"].clone();
            (first, second)
        };
        assert_eq!(first["ports"][0]["protocol"], "TCP");
        assert!(first.get("sessionAffinityConfig").is_none(), "{first}");
        assert_eq!(second["sessionAffinity"], "ClientIP");
        assert_eq!(second["sessionAffinityConfig"]["clientIP"]["timeoutSeconds"], 10800);
        assert_eq!(second["ports"][0]["protocol"], "TCP");
        assert_eq!(second["ports"][1]["protocol"], "UDP");
        assert_eq!(second["externalTrafficPolicy"], "Cluster");
        assert_eq!(second["allocateLoadBalancerNodePorts"], true);
        assert!(second["ports"][0].get("nodePort").is_none(), "allocation follows every webhook: {second}");
        let switched = json!({
            "metadata": {"name": "switch-affinity", "namespace": "default"},
            "spec": {"ports": [{"name": "http", "port": 81, "protocol": ""}]},
        });
        let mut allocation = api.service_allocation(false);
        let stored = api.admit_write(&Attributes { name: "switch-affinity", ..attrs(&rt, "CREATE") }, switched, &mut allocation)
            .await.unwrap();
        let seen = s.seen.lock().unwrap();
        let third = &seen.iter().find(|(path, value)| path.starts_with("/third") && value["request"]["name"] == "switch-affinity")
            .unwrap().1["request"]["object"]["spec"];
        for spec in [third, &stored["spec"]] {
            assert_eq!(spec["sessionAffinity"], "None");
            assert!(spec.get("sessionAffinityConfig").is_none(), "{spec}");
        }
    }

    #[tokio::test]
    async fn dra_apply_keeps_pre_mutation_ownership_and_status_resets_metadata() {
        const CLAIMS: &str = "resourceclaims";
        const GROUP: &str = "resource.k8s.io";
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.enable_dra_for_test();
        let api = Arc::new(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(super::super::server::serve_listener(api.clone(), listener));
        let path = "/apis/resource.k8s.io/v1beta1/namespaces/default/resourceclaims/claim";
        let config = |value| json!({
            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
            "metadata": {"name": "claim", "labels": {"project": value}},
            "spec": {"devices": {"requests": [{"name": "gpu", "deviceClassName": "gpu.example.com"}]}}
        });
        let content_type = "application/apply-patch+yaml";
        endpoint.json_typed(hyper::Method::PATCH, &format!("{path}?fieldManager=owner"), content_type, Some(&config("original"))).await.unwrap();

        let s = server(Duration::ZERO, Box::new(|_, body| {
            let object = &body["request"]["object"];
            let ops = if body["request"]["subResource"] == "status" {
                json!([{"op": "add", "path": "/metadata/annotations", "value": {"from-webhook": "yes"}}])
            } else if object["metadata"]["labels"]["project"] == "temporary" {
                assert!(object["metadata"]["managedFields"].as_array().unwrap().iter().any(|f| f["manager"] == "editor"));
                json!([{"op": "replace", "path": "/metadata/labels/project", "value": "original"}])
            } else {
                json!([])
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        let rules = json!([{"operations": ["UPDATE"], "apiGroups": [GROUP], "apiVersions": ["v1beta1"], "resources": [CLAIMS, "resourceclaims/status"]}]);
        webhook_config(&api, true, "mutate", json!([url_hook("mutate.example.com", &s, "/", json!({"rules": rules}))]));

        let forced = endpoint.json_typed(hyper::Method::PATCH, &format!("{path}?fieldManager=editor&force=true"), content_type, Some(&config("temporary"))).await.unwrap();
        assert_eq!(forced["metadata"]["labels"]["project"], "original");
        let next = endpoint.json_typed(hyper::Method::PATCH, &format!("{path}?fieldManager=editor"), content_type, Some(&config("next"))).await.unwrap();
        assert_eq!(next["metadata"]["labels"]["project"], "next");

        let status_path = format!("{path}/status");
        let patch = json!({
            "metadata": {"labels": {"project": "status-label"}, "annotations": {"from-status": "yes"}},
            "status": {"allocation": {"devices": {"results": [
                {"driver": "gpu.example.com", "pool": "pool", "device": "a", "request": "gpu"}
            ]}}}
        });
        let status = endpoint.json_typed(hyper::Method::PATCH, &format!("{status_path}?fieldManager=allocator"), "application/merge-patch+json", Some(&patch)).await.unwrap();
        assert_eq!(status["metadata"]["labels"]["project"], "next");
        assert!(status["metadata"].get("annotations").is_none());
        assert_eq!(status["status"], patch["status"]);
        let owner = status["metadata"]["managedFields"].as_array().unwrap().iter().find(|entry| entry["manager"] == "allocator").unwrap();
        assert!(owner["fieldsV1"].get("f:metadata").is_none());
    }

    #[tokio::test]
    async fn update_and_delete_requests_carry_the_old_object_and_subresource() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|_: &str, body: &Value| review(body, json!({"allowed": true})))).await;
        webhook_config(&api, false, "v", json!([url_hook("v.example.com", &s, "", json!({}))]));
        let pods = api.resource("", "pods").unwrap();
        let old = json!({"metadata": {"name": "p", "labels": {"app": "old"}}});
        let update = Attributes { old: Some(&old), sub: Some("status"), dry_run: true, ..attrs(&pods, "UPDATE") };
        admit(&api, &update, pod()).await.unwrap();
        let delete = Attributes { old: Some(&old), ..attrs(&pods, "DELETE") };
        admit(&api, &delete, pod()).await.unwrap();
        let seen = s.seen.lock().unwrap().clone();
        assert_eq!(seen[0].0, "/?timeout=10s");
        let req = &seen[0].1["request"];
        assert_eq!(req["subResource"], "status");
        assert_eq!(req["oldObject"], old);
        assert_eq!(req["dryRun"], true);
        assert_eq!(req["options"]["kind"], "UpdateOptions");
        let req = &seen[1].1["request"];
        assert_eq!(req["object"], Value::Null);
        assert_eq!(req["oldObject"], old);
        assert_eq!(req["operation"], "DELETE");
        assert_eq!(req["options"]["kind"], "DeleteOptions");
    }

    #[tokio::test]
    async fn validating_webhooks_deny_with_the_api_server_wording() {
        let cases = [
            (json!({"code": 403, "message": "no privileged pods"}), StatusCode::FORBIDDEN, "Forbidden", "admission webhook \"v.example.com\" denied the request: no privileged pods"),
            (json!({"code": 422, "reason": "bad spec"}), StatusCode::UNPROCESSABLE_ENTITY, "Invalid", "admission webhook \"v.example.com\" denied the request: bad spec"),
            (json!({"code": 404, "message": ""}), StatusCode::NOT_FOUND, "NotFound", "admission webhook \"v.example.com\" denied the request without explanation"),
            (json!({"code": 409, "message": "taken"}), StatusCode::CONFLICT, "Conflict", "admission webhook \"v.example.com\" denied the request: taken"),
            (json!({"code": 200, "message": "low code"}), StatusCode::BAD_REQUEST, "BadRequest", "admission webhook \"v.example.com\" denied the request: low code"),
            (json!({"code": 503, "message": "other code"}), StatusCode::SERVICE_UNAVAILABLE, "BadRequest", "admission webhook \"v.example.com\" denied the request: other code"),
            (Value::Null, StatusCode::BAD_REQUEST, "BadRequest", "admission webhook \"v.example.com\" denied the request without explanation"),
        ];
        for (status, code, reason, message) in cases {
            let api = api();
            let reply = json!({"allowed": false, "status": status});
            let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| review(body, reply.clone()))).await;
            webhook_config(&api, false, "v", json!([url_hook("v.example.com", &s, "/validate", json!({}))]));
            let pods = api.resource("", "pods").unwrap();
            let err = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap_err();
            assert_eq!((err.code, err.reason, err.message.as_str()), (code, reason, message));
        }
    }

    #[tokio::test]
    async fn validating_webhooks_do_not_patch() {
        let api = api();
        let patch = b64_patch(json!([{"op": "add", "path": "/metadata/labels/x", "value": "y"}]));
        let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| review(body, json!({"allowed": true, "patch": patch})))).await;
        webhook_config(&api, false, "v", json!([url_hook("v.example.com", &s, "/", json!({}))]));
        let pods = api.resource("", "pods").unwrap();
        assert_eq!(admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap(), pod());
    }

    #[tokio::test]
    async fn invalid_or_undecodable_patches() {
        let api = api();
        let bad = b64_patch(json!([{"op": "replace", "path": "/spec/nothing/here", "value": 1}]));
        let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| review(body, json!({"allowed": true, "patch": bad})))).await;
        webhook_config(&api, true, "m", json!([url_hook("m.example.com", &s, "/", json!({}))]));
        let pods = api.resource("", "pods").unwrap();
        let err = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap_err();
        assert_eq!((err.code, err.reason), (StatusCode::INTERNAL_SERVER_ERROR, "InternalError"));
        assert!(err.message.starts_with("admission webhook \"m.example.com\" returned an invalid patch: "), "{}", err.message);

        // Not base64, or not a JSON array: ignored.
        for patch in [json!("%%%"), json!(b64_patch(json!({"op": "add"})))] {
            let api = self::api();
            let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| review(body, json!({"allowed": true, "patch": patch})))).await;
            webhook_config(&api, true, "m", json!([url_hook("m.example.com", &s, "/", json!({}))]));
            assert_eq!(admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap(), pod());
        }
    }

    #[tokio::test]
    async fn failure_policy_ignore_skips_unreachable_or_broken_webhooks() {
        let s = server(Duration::ZERO, Box::new(|_: &str, _: &Value| (500, json!({"error": "boom"})))).await;
        let pods = api().resource("", "pods").unwrap();
        let hooks = [
            json!({"name": "down.example.com", "clientConfig": {"url": "https://127.0.0.1:1/"}, "rules": serde_json::from_str::<Value>(ALL_PODS).unwrap()}),
            url_hook("broken.example.com", &s, "/", json!({})),
            json!({"name": "plain.example.com", "clientConfig": {"url": "http://127.0.0.1:1/"}, "rules": serde_json::from_str::<Value>(ALL_PODS).unwrap()}),
            json!({"name": "nosvc.example.com", "clientConfig": {"service": {"namespace": "default", "name": "missing"}}, "rules": serde_json::from_str::<Value>(ALL_PODS).unwrap()}),
        ];
        let wanted = [
            "failed to call webhook: Post \"https://127.0.0.1:1/?timeout=10s\": failed to connect to 127.0.0.1:1",
            "webhook answered 500 Internal Server Error: {\"error\":\"boom\"}",
            "webhook URL must be https",
            "service \"default/missing\" not found",
        ];
        for (hook, want) in hooks.iter().zip(wanted) {
            for (policy, mutating) in [("Ignore", true), ("Ignore", false), ("Fail", true), ("Fail", false)] {
                let api = api();
                let mut hook = hook.clone();
                hook["failurePolicy"] = json!(policy);
                let name = util::s(&hook, "/name").to_string();
                webhook_config(&api, mutating, "c", json!([hook]));
                let result = admit(&api, &attrs(&pods, "CREATE"), pod()).await;
                if policy == "Ignore" {
                    assert_eq!(result.unwrap(), pod());
                    continue;
                }
                let err = result.unwrap_err();
                assert_eq!((err.code, err.reason), (StatusCode::INTERNAL_SERVER_ERROR, "InternalError"));
                let prefix = format!("Internal error occurred: failed calling webhook \"{name}\": ");
                assert!(err.message.starts_with(&prefix) && err.message.contains(want), "{}", err.message);
            }
        }
    }

    #[tokio::test]
    async fn a_webhook_without_a_response_or_with_bad_json_fails() {
        let pods = api().resource("", "pods").unwrap();
        let s = server(Duration::ZERO, Box::new(|_: &str, _: &Value| (200, json!({"kind": "AdmissionReview"})))).await;
        let api = api();
        webhook_config(&api, false, "v", json!([url_hook("v.example.com", &s, "/", json!({}))]));
        let err = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap_err();
        assert!(err.message.ends_with("webhook returned no response"), "{}", err.message);
    }

    #[tokio::test]
    async fn slow_webhooks_time_out_after_timeout_seconds() {
        let api = api();
        let s = server(Duration::from_millis(1500), Box::new(|_: &str, body: &Value| review(body, json!({"allowed": true})))).await;
        // 0 is raised to the 1 s minimum.
        webhook_config(&api, false, "v", json!([url_hook("v.example.com", &s, "/slow", json!({"timeoutSeconds": 0}))]));
        let pods = api.resource("", "pods").unwrap();
        let started = std::time::Instant::now();
        let err = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap_err();
        assert!(started.elapsed() < Duration::from_millis(1400));
        let url = format!("https://localhost:{}/slow?timeout=1s", s.port);
        assert_eq!(err.message, format!("Internal error occurred: failed calling webhook \"v.example.com\": failed to call webhook: Post \"{url}\": context deadline exceeded"));
    }

    #[tokio::test]
    async fn the_ca_bundle_is_checked() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|_: &str, body: &Value| review(body, json!({"allowed": true})))).await;
        let other = server(Duration::ZERO, Box::new(|_: &str, body: &Value| review(body, json!({"allowed": true})))).await;
        let mut hook = url_hook("v.example.com", &s, "/", json!({}));
        hook["clientConfig"]["caBundle"] = json!(other.ca);
        webhook_config(&api, false, "v", json!([hook]));
        let pods = api.resource("", "pods").unwrap();
        assert!(admit(&api, &attrs(&pods, "CREATE"), pod()).await.is_err());
        // Without one, the system roots do not know the test CA either.
        let api = self::api();
        let mut hook = url_hook("v.example.com", &s, "/", json!({}));
        hook["clientConfig"].as_object_mut().unwrap().remove("caBundle");
        webhook_config(&api, false, "v", json!([hook]));
        assert!(admit(&api, &attrs(&pods, "CREATE"), pod()).await.is_err());
        assert!(s.seen.lock().unwrap().is_empty());
    }

    fn service(api: &ApiState, port: u16, endpoints: Value) {
        put(api, "", "services", "default", json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": "hook", "namespace": "default"}, "spec": {"ports": [{"name": "metrics", "port": 9090}, {"name": "https", "port": 443, "targetPort": port}]}}));
        if !endpoints.is_null() {
            put(api, "", "endpoints", "default", json!({"apiVersion": "v1", "kind": "Endpoints", "metadata": {"name": "hook", "namespace": "default"}, "subsets": endpoints}));
        }
    }

    #[tokio::test]
    async fn service_webhooks_are_called_at_a_ready_endpoint() {
        let api = api();
        let s = server(Duration::ZERO, Box::new(|_: &str, body: &Value| review(body, json!({"allowed": false, "status": {"message": "from the service"}})))).await;
        service(
            &api,
            s.port,
            json!([
                {"notReadyAddresses": [{"ip": "10.0.0.9"}], "ports": [{"name": "https", "port": 1}]},
                {"addresses": [{"ip": "127.0.0.1"}], "ports": [{"name": "metrics", "port": 1}, {"name": "https", "port": s.port}]},
            ]),
        );
        let hook = json!({
            "name": "svc.example.com",
            "clientConfig": {"service": {"namespace": "default", "name": "hook", "path": "/validate"}, "caBundle": s.ca},
            "rules": serde_json::from_str::<Value>(ALL_PODS).unwrap(),
        });
        webhook_config(&api, false, "v", json!([hook]));
        let pods = api.resource("", "pods").unwrap();
        let err = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap_err();
        assert_eq!(err.message, "admission webhook \"svc.example.com\" denied the request: from the service");
        assert_eq!(s.seen.lock().unwrap()[0].0, "/validate?timeout=10s");
    }

    #[test]
    fn service_resolution_prefers_ready_slices_and_checks_tunnel_identity() {
        let api = api();
        service(&api, 8443, json!([{"addresses":[{"ip":"10.0.0.1"}],"ports":[{"name":"https","port":8443}]}]));
        let publish = |name, port, ready| put(&api, "discovery.k8s.io", "endpointslices", "default", json!({
            "metadata":{"name":name,"labels":{"kubernetes.io/service-name":"hook"}},
            "addressType":"IPv6","ports":[port],
            "endpoints":[{"conditions":{"ready":ready},"addresses":["fd42::10"]}]
        }));
        publish("a", json!({"name":"https","port":443}), false);
        publish("b", json!({"name":"https","port":444,"protocol":"UDP"}), true);
        publish("c", json!({"name":"metrics","port":9090}), true);
        assert!(resolve_service(&api, "default", "hook", 443).is_err());
        publish("d", json!({"name":"https","port":8443}), true);
        assert_eq!(resolve_service(&api, "default", "hook", 443).unwrap().addr, "[fd42::10]:8443");

        put(&api, "", "pods", "default", json!({
            "metadata":{"name":"server","uid":"current"},"status":{"podIP":"fd42::10"}
        }));
        let matches = |namespace, uid, ip: &str| super::super::service::endpoint_pod(&api, "default",
            &json!({"targetRef":{"kind":"Pod","name":"server","namespace":namespace,"uid":uid}}),
            ip.parse().unwrap()).is_some();
        assert!(matches("default", "current", "fd42::10"));
        assert!(!matches("other", "current", "fd42::10"));
        assert!(!matches("default", "previous", "fd42::10"));
        assert!(!matches("default", "current", "fd42::11"));
    }

    #[test]
    fn resolve_service_picks_the_named_port_of_a_ready_address() {
        let api = api();
        let err = |r: Result<Backend>| format!("{:#}", r.err().unwrap());
        assert_eq!(err(resolve_service(&api, "default", "hook", 443)), "service \"default/hook\" not found");
        service(&api, 8443, Value::Null);
        assert_eq!(err(resolve_service(&api, "default", "hook", 443)), "no endpoints for service \"default/hook\"");

        let api = self::api();
        service(&api, 8443, json!([{"notReadyAddresses": [{"ip": "10.0.0.9"}], "ports": [{"port": 1}]}, {"addresses": [{"ip": "10.0.0.8"}]}]));
        assert_eq!(err(resolve_service(&api, "default", "hook", 443)), "no ready endpoints for service \"default/hook\"");

        let api = self::api();
        service(
            &api,
            8443,
            json!([{"addresses": [{"ip": "10.0.0.7", "nodeName": "n1", "targetRef": {"kind": "Pod", "name": "server", "uid": "u-1"}}], "ports": [{"name": "metrics", "port": 9100}, {"name": "https", "port": 8443}]}]),
        );
        put(&api, "", "pods", "default", json!({
            "metadata":{"name":"server","uid":"u-1"}, "spec":{"nodeName":"n1"}, "status":{"podIP":"10.0.0.7"}
        }));
        let b = resolve_service(&api, "default", "hook", 443).unwrap();
        assert_eq!((b.addr.as_str(), b.node.as_str(), b.pod_uid.as_str(), b.port), ("10.0.0.7:8443", "n1", "u-1", 8443));
        assert!(resolve_service(&api, "default", "hook", 1234).is_err());

        let api = self::api();
        put(&api, "", "services", "default", json!({"metadata": {"name": "hook", "namespace": "default"}, "spec": {}}));
        assert_eq!(err(resolve_service(&api, "default", "hook", 443)), "service \"default/hook\" has no port 443");
    }

    #[tokio::test]
    async fn the_tunnel_is_not_used_for_backends_without_a_pod() {
        let api = api();
        let backend = Backend { addr: "127.0.0.1:1".into(), ..Default::default() };
        let e = dial(&api, &backend).await.err().unwrap();
        assert_eq!(format!("{e}"), "failed to connect to 127.0.0.1:1");
    }

    fn crd(conversion: Value) -> Value {
        json!({"metadata": {"name": "widgets.example.com"}, "spec": {"group": "example.com", "conversion": conversion}})
    }

    fn widget(version: &str, name: &str) -> Value {
        json!({"apiVersion": version, "kind": "Widget", "metadata": {"name": name, "uid": format!("uid-{name}"), "labels": {"l": name}, "annotations": {"a": name}}, "spec": {"size": 1}})
    }

    #[tokio::test]
    async fn conversion_without_a_webhook_relabels() {
        let api = api();
        let objects = vec![widget("example.com/v1", "a"), widget("example.com/v2", "b")];
        let out = convert_objects(&api, &crd(json!({"strategy": "None"})), objects.clone(), "example.com/v2").await.unwrap();
        assert_eq!(out[0]["apiVersion"], "example.com/v2");
        assert_eq!(out[0]["spec"], objects[0]["spec"]);
        assert_eq!(out[1], objects[1]);
        // Nothing to convert: the webhook is not called.
        let hook = crd(json!({"strategy": "Webhook", "webhook": {"clientConfig": {"url": "https://127.0.0.1:1/"}}}));
        let same = vec![widget("example.com/v2", "b")];
        assert_eq!(convert_objects(&api, &hook, same.clone(), "example.com/v2").await.unwrap(), same);
    }

    #[tokio::test]
    async fn conversion_webhooks_convert_and_keep_the_metadata() {
        let api = api();
        let s = server(
            Duration::ZERO,
            Box::new(|_: &str, body: &Value| {
                let desired = body.pointer("/request/desiredAPIVersion").cloned().unwrap_or_default();
                let converted: Vec<Value> = body.pointer("/request/objects").and_then(Value::as_array).into_iter().flatten().map(|o| {
                    json!({"apiVersion": desired, "kind": "Widget", "metadata": {"name": "renamed", "labels": {"l": "changed"}}, "spec": {"sizeV2": o["spec"]["size"]}})
                }).collect();
                (200, json!({"apiVersion": body["apiVersion"], "kind": "ConversionReview", "response": {"uid": body["request"]["uid"], "convertedObjects": converted, "result": {"status": "Success"}}}))
            }),
        )
        .await;
        let conversion = json!({"strategy": "Webhook", "webhook": {"conversionReviewVersions": ["v1beta1", "v1"], "clientConfig": {"url": format!("https://localhost:{}/convert", s.port), "caBundle": s.ca}}});
        let objects = vec![widget("example.com/v1", "a"), widget("example.com/v2", "b"), widget("example.com/v1", "c")];
        let out = convert_objects(&api, &crd(conversion), objects.clone(), "example.com/v2").await.unwrap();
        assert_eq!(out[0]["apiVersion"], "example.com/v2");
        assert_eq!(out[0]["spec"], json!({"sizeV2": 1}));
        assert_eq!(out[0]["metadata"], objects[0]["metadata"]);
        assert_eq!(out[1], objects[1]);
        assert_eq!(out[2]["metadata"], objects[2]["metadata"]);
        let seen = s.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "/convert");
        assert_eq!(seen[0].1["apiVersion"], "apiextensions.k8s.io/v1");
        assert_eq!(seen[0].1["request"]["objects"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn webhook_urls_split_into_address_server_name_and_path() {
        let parts = |u: &str| url_parts(u).unwrap();
        assert_eq!(parts("https://hook.example.com/convert?x=1"), ("hook.example.com:443".into(), "hook.example.com".into(), "/convert?x=1".into()));
        assert_eq!(parts("https://10.0.0.1:8443"), ("10.0.0.1:8443".into(), "10.0.0.1".into(), "/".into()));
        assert_eq!(parts("https://[::1]:8443/v"), ("[::1]:8443".into(), "::1".into(), "/v".into()));
        assert_eq!(parts("https://[::1]?x=1"), ("[::1]:443".into(), "::1".into(), "/?x=1".into()));
        for bad in ["http://hook/", "https://user@host/", "https://hook:65536/", "https://hook/#fragment"] {
            assert!(url_parts(bad).is_err());
        }
        assert!(ca_bundle(&json!({"caBundle":"%"})).is_err());
        assert!(ca_bundle(&json!({"caBundle":42})).is_err());
    }

    #[tokio::test]
    async fn conversion_webhooks_at_an_ipv6_address() {
        let api = api();
        let handler: Handler = Box::new(|_: &str, body: &Value| {
            let objects = body.pointer("/request/objects").cloned().unwrap_or_default();
            let converted: Vec<Value> = objects.as_array().into_iter().flatten().map(|o| {
                let mut o = o.clone();
                o["apiVersion"] = body["request"]["desiredAPIVersion"].clone();
                o
            }).collect();
            (200, json!({"apiVersion": body["apiVersion"], "kind": "ConversionReview", "response": {"uid": body["request"]["uid"], "convertedObjects": converted, "result": {"status": "Success"}}}))
        });
        let Some(s) = server_on("[::1]:0", Duration::ZERO, handler).await else {
            eprintln!("no IPv6 loopback, skipped");
            return;
        };
        let conversion = json!({"strategy": "Webhook", "webhook": {"clientConfig": {"url": format!("https://[::1]:{}/", s.port), "caBundle": s.ca}}});
        let out = convert_objects(&api, &crd(conversion), vec![widget("example.com/v1", "a")], "example.com/v2").await.unwrap();
        assert_eq!(out[0]["apiVersion"], "example.com/v2");
    }

    #[tokio::test]
    async fn conversion_webhook_failures() {
        let api = api();
        let s = server(
            Duration::ZERO,
            Box::new(|path: &str, body: &Value| match path {
                "/fail" => (200, json!({"response": {"result": {"status": "Failure", "message": "cannot convert"}}})),
                "/fail-quietly" => (200, json!({"response": {"result": {"status": "Failure"}}})),
                "/short" => (200, json!({"response": {"convertedObjects": []}})),
                "/invalid" => (200, json!({"response": {"convertedObjects": [false]}})),
                "/wrong-version" => (200, json!({"response": {"convertedObjects": body["request"]["objects"]}})),
                _ => (200, json!({"apiVersion": body["apiVersion"]})),
            }),
        )
        .await;
        let objects = vec![widget("example.com/v1", "a")];
        let run = |config: Value| {
            let api = api.clone();
            let objects = objects.clone();
            async move {
                let conversion = json!({"strategy": "Webhook", "webhook": {"clientConfig": config}});
                convert_objects(&api, &crd(conversion), objects, "example.com/v2").await.unwrap_err().message
            }
        };
        let url = |p: &str| json!({"url": format!("https://localhost:{}{p}", s.port), "caBundle": s.ca});
        assert_eq!(run(url("/fail")).await, "conversion webhook for widgets.example.com failed: cannot convert");
        assert_eq!(run(url("/fail-quietly")).await, "conversion webhook for widgets.example.com failed: conversion failed");
        for path in ["/invalid", "/wrong-version"] {
            assert!(run(url(path)).await.contains("invalid converted object"));
        }
        assert_eq!(run(url("/short")).await, "conversion webhook for widgets.example.com failed: returned 0 objects for 1");
        assert_eq!(run(json!({"url": "http://localhost/"})).await, "conversion webhook for widgets.example.com failed: webhook URL must be https");
        assert_eq!(run(json!({"service": {"namespace": "default", "name": "hook"}})).await, "conversion webhook for widgets.example.com failed: service \"default/hook\" not found");
        // Without `v1` among conversionReviewVersions, a v1beta1 review; no convertedObjects at all.
        let conversion = json!({"strategy": "Webhook", "webhook": {"clientConfig": url("/")}});
        let err = convert_objects(&api, &crd(conversion), objects.clone(), "example.com/v2").await.unwrap_err();
        assert_eq!(err.message, "conversion webhook for widgets.example.com failed: returned 0 objects for 1");
        assert_eq!(s.seen.lock().unwrap().last().unwrap().1["apiVersion"], "apiextensions.k8s.io/v1beta1");
    }

    #[tokio::test]
    async fn conversion_webhooks_behind_a_service() {
        let api = api();
        let s = server(
            Duration::ZERO,
            Box::new(|_: &str, body: &Value| {
                let objs: Vec<Value> = body["request"]["objects"].as_array().unwrap().iter().map(|o| {
                    let mut o = o.clone();
                    o["apiVersion"] = body["request"]["desiredAPIVersion"].clone();
                    o
                }).collect();
                (200, json!({"response": {"convertedObjects": objs}}))
            }),
        )
        .await;
        service(&api, s.port, json!([{"addresses": [{"ip": "127.0.0.1"}], "ports": [{"name": "https", "port": s.port}]}]));
        let conversion = json!({"strategy": "Webhook", "webhook": {"clientConfig": {"service": {"namespace": "default", "name": "hook", "port": 443, "path": "/convert"}, "caBundle": s.ca}}});
        let out = convert_objects(&api, &crd(conversion), vec![widget("example.com/v1", "a")], "example.com/v2").await.unwrap();
        assert_eq!(out[0]["apiVersion"], "example.com/v2");
        assert_eq!(s.seen.lock().unwrap()[0].0, "/convert");
    }

    const GROUP: &str = "admissionregistration.k8s.io";

    fn policy(api: &ApiState, name: &str, spec: Value) {
        put(api, GROUP, "validatingadmissionpolicies", "", json!({"apiVersion": "admissionregistration.k8s.io/v1", "kind": "ValidatingAdmissionPolicy", "metadata": {"name": name}, "spec": spec}));
    }

    fn binding(api: &ApiState, name: &str, spec: Value) {
        put(api, GROUP, "validatingadmissionpolicybindings", "", json!({"apiVersion": "admissionregistration.k8s.io/v1", "kind": "ValidatingAdmissionPolicyBinding", "metadata": {"name": name}, "spec": spec}));
    }

    fn pod_constraints() -> Value {
        json!({"resourceRules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]}]})
    }

    fn denial(api: &ApiState, a: &Attributes, obj: &Value) -> Option<(StatusCode, &'static str, String)> {
        validating_policies(api, a, obj).err().map(|e| (e.code, e.reason, e.message))
    }

    #[test]
    fn policies_deny_with_message_reason_and_message_expression() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        let a = attrs(&pods, "CREATE");
        assert_eq!(denial(&api, &a, &pod()), None);
        policy(
            &api,
            "labels",
            json!({"matchConstraints": pod_constraints(), "validations": [
                {"expression": "has(object.metadata.labels)"},
                {"expression": "object.metadata.labels.app != 'a'", "messageExpression": "'app ' + object.metadata.labels.app + ' is reserved'", "reason": "Forbidden"},
            ]}),
        );
        // A policy without a binding does nothing; a binding to a missing policy neither.
        assert_eq!(denial(&api, &a, &pod()), None);
        binding(&api, "ghost", json!({"policyName": "missing", "validationActions": ["Deny"]}));
        assert_eq!(denial(&api, &a, &pod()), None);
        binding(&api, "labels-binding", json!({"policyName": "labels", "validationActions": ["Deny"]}));
        assert_eq!(
            denial(&api, &a, &pod()),
            Some((StatusCode::FORBIDDEN, "Forbidden", "ValidatingAdmissionPolicy 'labels' with binding 'labels-binding' denied request: app a is reserved".into()))
        );
        let unlabeled = json!({"metadata": {"name": "p", "namespace": "default"}});
        assert_eq!(
            denial(&api, &a, &unlabeled),
            Some((StatusCode::UNPROCESSABLE_ENTITY, "Invalid", "ValidatingAdmissionPolicy 'labels' with binding 'labels-binding' denied request: failed expression: has(object.metadata.labels)".into()))
        );
        let other = json!({"metadata": {"name": "p", "namespace": "default", "labels": {"app": "b"}}});
        assert_eq!(denial(&api, &a, &other), None);
        // Not matched: another resource, an excluded operation.
        let secrets = api.resource("", "secrets").unwrap();
        assert_eq!(denial(&api, &attrs(&secrets, "CREATE"), &unlabeled), None);
        let old = pod();
        assert_eq!(denial(&api, &Attributes { old: Some(&old), ..attrs(&pods, "DELETE") }, &pod()), None);
    }

    #[test]
    fn policy_messages_and_reasons() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        policy(
            &api,
            "p",
            json!({"validations": [
                {"expression": "object.metadata.name != 'unauth'", "message": "who are you", "reason": "Unauthorized"},
                {"expression": "object.metadata.name != 'big'", "message": "too big", "reason": "RequestEntityTooLarge"},
                {"expression": "object.metadata.name != 'blank'", "messageExpression": "' '", "message": "fallback"},
                {"expression": "object.metadata.name != 'broken'", "messageExpression": "1 +", "message": "fallback too"},
            ]}),
        );
        binding(&api, "b", json!({"policyName": "p"}));
        let deny = |name: &'static str| {
            let a = Attributes { name, ..attrs(&pods, "CREATE") };
            denial(&api, &a, &json!({"metadata": {"name": name}})).map(|(code, reason, m)| (code, reason, m.rsplit(": ").next().unwrap().to_string()))
        };
        assert_eq!(deny("unauth"), Some((StatusCode::UNAUTHORIZED, "Unauthorized", "who are you".into())));
        assert_eq!(deny("big"), Some((StatusCode::PAYLOAD_TOO_LARGE, "RequestEntityTooLarge", "too big".into())));
        assert_eq!(deny("blank"), Some((StatusCode::UNPROCESSABLE_ENTITY, "Invalid", "fallback".into())));
        assert_eq!(deny("broken"), Some((StatusCode::UNPROCESSABLE_ENTITY, "Invalid", "fallback too".into())));
        assert_eq!(deny("fine"), None);
    }

    #[test]
    fn policies_with_only_warn_or_audit_actions_do_not_deny() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        policy(&api, "p", json!({"validations": [{"expression": "false"}, {"expression": "1 + 'a'"}]}));
        binding(&api, "b", json!({"policyName": "p", "validationActions": ["Warn", "Audit"]}));
        assert_eq!(denial(&api, &attrs(&pods, "CREATE"), &pod()), None);
    }

    #[test]
    fn policy_errors_follow_the_failure_policy() {
        let pods = api().resource("", "pods").unwrap();
        for (validation, want) in [
            ("object.metadata.missing.field == 1", "expression 'object.metadata.missing.field == 1' resulted in error: "),
            ("object.metadata.name", "expression 'object.metadata.name' resulted in error: must evaluate to bool but got dyn"),
        ] {
            for fail in ["Fail", "Ignore"] {
                let api = api();
                policy(&api, "p", json!({"failurePolicy": fail, "validations": [{"expression": validation}]}));
                binding(&api, "b", json!({"policyName": "p", "validationActions": ["Deny"]}));
                let got = denial(&api, &attrs(&pods, "CREATE"), &pod());
                if fail == "Ignore" {
                    assert_eq!(got, None);
                    continue;
                }
                let (code, reason, message) = got.unwrap();
                assert_eq!((code, reason), (StatusCode::UNPROCESSABLE_ENTITY, "Invalid"));
                let prefix = format!("ValidatingAdmissionPolicy 'p' with binding 'b' denied request: {want}");
                assert!(message.starts_with(&prefix), "{message}");
            }
        }
        // A failed validation is reported before an error of a later one.
        let api = api();
        policy(&api, "p", json!({"validations": [{"expression": "1 + 'a'"}, {"expression": "false", "message": "plain no"}]}));
        binding(&api, "b", json!({"policyName": "p"}));
        assert_eq!(denial(&api, &attrs(&pods, "CREATE"), &pod()).unwrap().2, "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: plain no");
    }

    #[test]
    fn policy_variables_and_match_conditions() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        policy(
            &api,
            "p",
            json!({
                "variables": [
                    {"name": "app", "expression": "object.metadata.labels.app"},
                    {"name": "loud", "expression": "variables.app + '!'"},
                ],
                "matchConditions": [{"name": "only-labeled", "expression": "has(object.metadata.labels)"}],
                "validations": [{"expression": "variables.loud != 'a!'", "messageExpression": "'got ' + variables.loud"}],
            }),
        );
        binding(&api, "b", json!({"policyName": "p"}));
        let a = attrs(&pods, "CREATE");
        assert_eq!(denial(&api, &a, &pod()).unwrap().2, "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: got a!");
        // The match condition is false: the policy does not apply.
        assert_eq!(denial(&api, &a, &json!({"metadata": {"name": "p"}})), None);

        let api = self::api();
        policy(&api, "p", json!({"variables": [{"name": "bad", "expression": "object.nope.deeper == true"}], "validations": [{"expression": "true"}]}));
        binding(&api, "b", json!({"policyName": "p"}));
        assert_eq!(denial(&api, &a, &pod()), None);

        let api = self::api();
        policy(&api, "p", json!({"variables": [{"name": "bad", "expression": "object.nope.deeper"}], "validations": [{"expression": "variables.bad == 'fixture'"}]}));
        binding(&api, "b", json!({"policyName": "p"}));
        let error = denial(&api, &a, &pod()).unwrap().2;
        assert!(error.contains("no such key: nope"), "{error}");

        let api = self::api();
        policy(&api, "p", json!({"matchConditions": [{"name": "boom", "expression": "object.nope.deeper == true"}], "validations": [{"expression": "true"}]}));
        binding(&api, "b", json!({"policyName": "p"}));
        let message = denial(&api, &a, &pod()).unwrap().2;
        assert!(message.contains("matchCondition 'boom' resulted in error: "), "{message}");
    }

    #[test]
    fn policy_message_variables_do_not_inherit_the_validation_authorizer() {
        for (message, fallback, expected) in [
            ("variables.cached", "fallback", "fallback"),
            ("variables.requestResource", "", "failed expression: variables.cached == 'denied'"),
            ("authorizer.requestResource.check('get').reason()", "direct fallback", "direct fallback"),
        ] {
            let api = api();
            let pods = api.resource("", "pods").unwrap();
            policy(&api, "p", json!({
                "variables": [
                    {"name": "cached", "expression": "authorizer.group('').resource('pods').check('get').allowed() ? 'authorized' : 'other'"},
                    {"name": "requestResource", "expression": "authorizer.requestResource.check('get').allowed() ? 'authorized' : 'other'"}
                ],
                "validations": [{"expression": "variables.cached == 'denied'", "messageExpression": message, "message": fallback}]
            }));
            binding(&api, "b", json!({"policyName": "p"}));
            let error = denial(&api, &attrs(&pods, "CREATE"), &pod()).unwrap().2;
            assert_eq!(error, format!("ValidatingAdmissionPolicy 'p' with binding 'b' denied request: {expected}"));
        }
    }

    #[tokio::test]
    async fn admission_authorizer_uses_the_authenticated_users_rbac_decision() {
        let dir = tempfile::tempdir().unwrap();
        let tokens = dir.path().join("tokens.csv");
        std::fs::write(&tokens, "editor-token,editor,editor-uid\n").unwrap();
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.set_authorization_mode(super::super::rbac::Mode::Rbac);
        state.configure_token_auth(&super::super::token_auth::TokenAuthConfig { token_file: Some(tokens), ..Default::default() }).unwrap();
        let api = Arc::new(state);
        put(&api, super::super::rbac::GROUP, "roles", "default", json!({
            "metadata": {"name": "editor", "namespace": "default"},
            "rules": [
                {"apiGroups": [""], "resources": ["configmaps"], "verbs": ["create"]},
                {"apiGroups": [""], "resources": ["configmaps"], "resourceNames": ["approved"], "verbs": ["get"]}
            ],
        }));
        put(&api, super::super::rbac::GROUP, "rolebindings", "default", json!({
            "metadata": {"name": "editor", "namespace": "default"},
            "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "editor"},
            "subjects": [{"kind": "User", "name": "editor", "apiGroup": "rbac.authorization.k8s.io"}],
        }));
        put(&api, super::super::rbac::GROUP, "roles", "default", json!({
            "metadata": {"name": "authenticated-reader", "namespace": "default"},
            "rules": [{"apiGroups": [""], "resources": ["pods"], "verbs": ["get"]}],
        }));
        put(&api, super::super::rbac::GROUP, "rolebindings", "default", json!({
            "metadata": {"name": "authenticated-reader", "namespace": "default"},
            "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "authenticated-reader"},
            "subjects": [{"kind": "Group", "name": "system:authenticated", "apiGroup": "rbac.authorization.k8s.io"}],
        }));
        let spec = json!({
            "matchConstraints": {"resourceRules": [
                {"operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["configmaps"]}
            ]},
            "matchConditions": [{"name": "authenticated", "expression": "authorizer.group('').resource('configmaps').namespace(request.namespace).check('create').allowed()"}],
            "variables": [{"name": "decision", "expression": "authorizer.requestResource.check('get')"}],
            "validations": [
                {"expression": "variables.decision.allowed() && !variables.decision.errored() && variables.decision.reason().startsWith('RBAC:')", "message": "missing named get permission"},
                {"expression": "!authorizer.serviceAccount('default', 'default').group('').resource('pods').namespace('default').check('get').allowed()", "message": "simulated service account inherited the caller's group"}
            ]
        });
        api.create_object(GROUP, "validatingadmissionpolicies", None, json!({"metadata": {"name": "authorizer"}, "spec": spec})).unwrap();
        binding(&api, "binding", json!({"policyName": "authorizer", "validationActions": ["Deny"]}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        endpoint.headers.push(("Authorization".into(), "Bearer editor-token".into()));
        tokio::spawn(super::super::server::serve_listener(api, listener));
        let path = "/api/v1/namespaces/default/configmaps";
        let config = |name| json!({"metadata": {"name": name}});
        assert_eq!(endpoint.json(hyper::Method::POST, path, Some(&config("approved"))).await.unwrap()["metadata"]["name"], "approved");
        let error = endpoint.json(hyper::Method::POST, path, Some(&config("other"))).await.unwrap_err();
        assert!(error.to_string().contains("missing named get permission"), "{error}");
    }

    #[test]
    fn policy_and_binding_match_resources_and_exclusions() {
        let api = api();
        put(&api, "", "namespaces", "", json!({"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": "prod", "labels": {"env": "prod"}}}));
        let pods = api.resource("", "pods").unwrap();
        let mut constraints = pod_constraints();
        constraints["excludeResourceRules"] = json!([{"operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]}]);
        policy(&api, "p", json!({"matchConstraints": constraints, "validations": [{"expression": "namespaceObject.metadata.name != 'prod'", "message": "not in prod"}]}));
        binding(&api, "b", json!({"policyName": "p", "matchResources": {"namespaceSelector": {"matchLabels": {"env": "prod"}}, "objectSelector": {"matchLabels": {"app": "a"}}}}));
        let in_prod = |op: &'static str| Attributes { namespace: "prod", ..attrs(&pods, op) };
        assert_eq!(denial(&api, &in_prod("CREATE"), &pod()).unwrap().2, "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: not in prod");
        let old = pod();
        assert_eq!(denial(&api, &Attributes { old: Some(&old), ..in_prod("UPDATE") }, &pod()), None);
        assert_eq!(denial(&api, &attrs(&pods, "CREATE"), &pod()), None);
        assert_eq!(denial(&api, &in_prod("CREATE"), &json!({"metadata": {"name": "p", "labels": {"app": "b"}}})), None);
    }

    #[test]
    fn policy_params_come_from_the_param_ref() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        put(&api, "", "configmaps", "default", json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "limits", "namespace": "default"}, "data": {"blocked": "p"}}));
        put(&api, "", "configmaps", "other", json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "limits", "namespace": "other"}, "data": {"blocked": "q"}}));
        policy(
            &api,
            "p",
            json!({"paramKind": {"apiVersion": "v1", "kind": "ConfigMap"}, "validations": [{"expression": "object.metadata.name != params.data.blocked", "messageExpression": "'blocked by ' + params.metadata.namespace"}]}),
        );
        let a = attrs(&pods, "CREATE");
        // The request's namespace by default.
        binding(&api, "b", json!({"policyName": "p", "paramRef": {"name": "limits"}}));
        assert_eq!(denial(&api, &a, &pod()).unwrap().2, "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: blocked by default");

        let with_binding = |spec: Value| {
            let api = self::api();
            put(&api, "", "configmaps", "other", json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "limits", "namespace": "other"}, "data": {"blocked": "p"}}));
            policy(&api, "p", json!({"paramKind": {"apiVersion": "v1", "kind": "ConfigMap"}, "validations": [{"expression": "object.metadata.name != params.data.blocked"}]}));
            binding(&api, "b", spec);
            denial(&api, &attrs(&pods, "CREATE"), &pod()).map(|d| d.2)
        };
        assert!(with_binding(json!({"policyName": "p", "paramRef": {"name": "limits", "namespace": "other"}})).is_some());
        assert_eq!(with_binding(json!({"policyName": "p", "paramRef": {"name": "limits", "parameterNotFoundAction": "Allow"}})), None);
        assert_eq!(
            with_binding(json!({"policyName": "p", "paramRef": {"name": "limits", "parameterNotFoundAction": "Deny"}})).unwrap(),
            "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: failed to configure binding: no params found for policy binding with `Deny` parameterNotFoundAction"
        );
        assert_eq!(with_binding(json!({"policyName": "p", "paramRef": {"name": "limits"}, "validationActions": ["Warn"]})), None);
        assert!(with_binding(json!({"policyName": "p"})).is_some());
    }

    #[test]
    fn cluster_scoped_params_and_policy_on_delete() {
        let api = api();
        let nodes = api.resource("", "nodes").unwrap();
        policy(
            &api,
            "p",
            json!({"paramKind": {"apiVersion": "admissionregistration.k8s.io/v1", "kind": "ValidatingAdmissionPolicy"}, "validations": [{"expression": "object == null && oldObject.metadata.name != params.metadata.name", "message": "keep it"}]}),
        );
        binding(&api, "b", json!({"policyName": "p", "paramRef": {"name": "p"}}));
        let old = json!({"metadata": {"name": "p"}});
        let a = Attributes { namespace: "", old: Some(&old), ..attrs(&nodes, "DELETE") };
        assert_eq!(denial(&api, &a, &old).unwrap().2, "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: keep it");
        let other = json!({"metadata": {"name": "n2"}});
        assert_eq!(denial(&api, &Attributes { old: Some(&other), ..a }, &other), None);
    }

    #[tokio::test]
    async fn admit_runs_validating_policies_after_webhooks() {
        let api = api();
        let patch = b64_patch(json!([{"op": "add", "path": "/metadata/labels/team", "value": "x"}]));
        let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| review(body, json!({"allowed": true, "patch": patch})))).await;
        webhook_config(&api, true, "m", json!([url_hook("m.example.com", &s, "/", json!({}))]));
        policy(&api, "p", json!({"validations": [{"expression": "object.metadata.labels.team != 'x'", "message": "team x is full"}]}));
        binding(&api, "b", json!({"policyName": "p"}));
        let pods = api.resource("", "pods").unwrap();
        let err = admit(&api, &attrs(&pods, "CREATE"), pod()).await.unwrap_err();
        assert_eq!(err.message, "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: team x is full");
    }

    #[tokio::test]
    async fn pod_scheduling_writes_use_the_admitted_object() -> Result<()> {
        use crate::ui::client::Endpoint;
        use hyper::Method;

        let api = api();
        api.create_object("", "pods", Some("default"), deployment_pod("web"))?;
        let mut racing = api.create_object("", "pods", Some("default"), deployment_pod("racing"))?;
        let hook_api = api.clone();
        let hook = server(Duration::ZERO, Box::new(move |_, body| {
            let request = &body["request"];
            let ops = if request["subResource"] == "binding" {
                assert_eq!(request["kind"]["kind"], "Binding");
                json!([{"op": "add", "path": "/metadata/annotations/example.com~1admitted", "value": "yes"}])
            } else if request["name"] == "racing" {
                // An assignment can commit after the API has read the old Pod.
                if request["oldObject"]["spec"]["nodeName"].is_null() {
                    let key = ObjectKey::new("", "pods", "default", "racing");
                    let mut pod = hook_api.store().get(&key).unwrap();
                    let rv = super::super::store::resource_version(&pod);
                    pod["spec"]["nodeName"] = json!("selected");
                    hook_api.store().update(key, pod, rv).unwrap();
                }
                json!([])
            } else if request["operation"] == "UPDATE" {
                json!([{"op": "add", "path": "/spec/schedulerName", "value": "other"}])
            } else {
                json!([{"op": "add", "path": "/spec/nodeName", "value": "n"}])
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        let fields = json!({"rules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods", "pods/binding"]}]});
        webhook_config(&api, true, "scheduling", json!([url_hook("scheduling.example.com", &hook, "/", fields)]));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let client = Endpoint::parse_http(&format!("http://{}", listener.local_addr()?), None)?;
        tokio::spawn(super::super::serve_listener(api.clone(), listener));
        let pods = "/api/v1/namespaces/default/pods";
        let mut gated = deployment_pod("gated");
        gated["spec"]["schedulingGates"] = json!([{"name": "example.com/ready"}]);
        let error = client.json(Method::POST, pods, Some(&gated)).await.unwrap_err();
        assert!(error.to_string().contains("spec.nodeName"), "{error:#}");
        assert!(api.get_object("", "pods", "default", "gated").is_none());

        let binding = json!({"apiVersion": "v1", "kind": "Binding", "metadata": {"name": "web", "annotations": {"example.com/submitted": "yes"}},
            "target": {"kind": "Node", "name": "n"}});
        client.json(Method::POST, &format!("{pods}/web/binding"), Some(&binding)).await?;
        let stored = api.get_object("", "pods", "default", "web").unwrap();
        assert_eq!(stored["spec"]["nodeName"], "n");
        assert_eq!(stored["metadata"]["annotations"], json!({"example.com/submitted": "yes", "example.com/admitted": "yes"}));

        let patch = json!({"metadata": {"labels": {"changed": "yes"}}});
        let error = client.json_typed(Method::PATCH, &format!("{pods}/web"), "application/merge-patch+json", Some(&patch)).await.unwrap_err();
        assert!(error.to_string().contains("spec.schedulerName"), "{error:#}");
        assert_eq!(api.get_object("", "pods", "default", "web").unwrap(), stored);

        racing["metadata"].as_object_mut().unwrap().remove("resourceVersion");
        let error = client.json(Method::PUT, &format!("{pods}/racing"), Some(&racing)).await.unwrap_err();
        assert!(error.to_string().contains("spec.nodeName"), "{error:#}");
        assert_eq!(api.get_object("", "pods", "default", "racing").unwrap()["spec"]["nodeName"], "selected");
        Ok(())
    }

    fn deployment_pod(name: &str) -> Value {
        json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "namespace": "default", "labels": {"app": "a"}},
               "spec": {"containers": [{"name": "c", "image": "busybox"}]}})
    }

    // A multi-threaded runtime, as the server runs: webhooks are awaited
    // with block_in_place.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_servers_own_writes_go_through_webhooks() {
        let api = api();
        api.adopt();
        let s = server(
            Duration::ZERO,
            Box::new(|path: &str, body: &Value| {
                if path.starts_with("/inject") {
                    let op = json!([{"op": "add", "path": "/spec/containers/-", "value": {"name": "sidecar", "image": "proxy"}}]);
                    return review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(op)}));
                }
                let name = body.pointer("/request/name").and_then(Value::as_str).unwrap_or_default();
                if name == "forbidden" {
                    return review(body, json!({"allowed": false, "status": {"message": "no", "code": 403}}));
                }
                review(body, json!({"allowed": true}))
            }),
        )
        .await;
        webhook_config(&api, true, "inject", json!([url_hook("inject.example.com", &s, "/inject", json!({}))]));
        webhook_config(&api, false, "check", json!([url_hook("check.example.com", &s, "/check", json!({"rules": [{"operations": ["*"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]}]}))]));

        // Run the way the controllers do: synchronously, in a task.
        let created = {
            let api = api.clone();
            tokio::spawn(async move { api.create_object("", "pods", Some("default"), deployment_pod("web-1")) }).await.unwrap().unwrap()
        };
        let containers: Vec<&str> = created["spec"]["containers"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(containers, ["c", "sidecar"]);
        // Defaulted like the user's pods after mutation.
        assert_eq!(created["spec"]["containers"][1]["imagePullPolicy"], "Always");
        let seen = s.seen.lock().unwrap().clone();
        let req = &seen.iter().find(|(p, _)| p.starts_with("/inject")).unwrap().1["request"];
        assert_eq!(req["operation"], "CREATE");
        assert_eq!(req["userInfo"]["username"], "system:kube-controller-manager");

        let denied = {
            let api = api.clone();
            tokio::spawn(async move { api.create_object("", "pods", Some("default"), deployment_pod("forbidden")) }).await.unwrap()
        };
        let e = denied.unwrap_err();
        assert_eq!(e.code, StatusCode::FORBIDDEN);
        assert!(e.message.contains("admission webhook \"check.example.com\" denied the request: no"), "{}", e.message);
        assert!(api.get_object("", "pods", "default", "forbidden").is_none());

        // Updates and deletes too.
        let before = s.seen.lock().unwrap().len();
        let api2 = api.clone();
        tokio::spawn(async move {
            let mut pod = api2.get_object("", "pods", "default", "web-1").unwrap();
            pod["metadata"]["labels"]["v"] = json!("2");
            api2.update_object("", "pods", pod).unwrap();
            api2.delete_named("", "pods", "default", "web-1").unwrap();
        })
        .await
        .unwrap();
        let seen = s.seen.lock().unwrap().clone();
        let ops: Vec<&str> = seen[before..].iter().filter(|(p, _)| p.starts_with("/check")).map(|(_, b)| b["request"]["operation"].as_str().unwrap()).collect();
        assert_eq!(ops, ["UPDATE", "DELETE"]);
    }

    #[test]
    fn the_servers_own_writes_meet_validating_policies() {
        let api = api();
        policy(&api, "no-a", json!({"matchConstraints": pod_constraints(), "validations": [{"expression": "object.metadata.labels.app != 'a'", "message": "app a is reserved"}]}));
        binding(&api, "no-a", json!({"policyName": "no-a", "validationActions": ["Deny"]}));
        let e = api.create_object("", "pods", Some("default"), deployment_pod("web-1")).unwrap_err();
        assert!(e.message.contains("app a is reserved"), "{}", e.message);
        let mut ok = deployment_pod("web-2");
        ok["metadata"]["labels"]["app"] = json!("b");
        api.create_object("", "pods", Some("default"), ok).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn match_label_keys_expand_after_the_mutating_webhook() {
        let api = api();
        api.adopt();
        let patch = b64_patch(json!([{"op": "add", "path": "/metadata/labels/cohort", "value": "first"}]));
        let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": patch})))).await;
        webhook_config(&api, true, "label", json!([url_hook("label.example.com", &s, "/", json!({}))]));
        policy(&api, "snap", json!({"matchConstraints": pod_constraints(), "validations": [{
            "expression": "object.spec.affinity.podAffinity.requiredDuringSchedulingIgnoredDuringExecution[0].labelSelector.matchExpressions[0].key == 'cohort' && object.spec.affinity.podAffinity.requiredDuringSchedulingIgnoredDuringExecution[0].labelSelector.matchExpressions[0].values[0] == 'first'",
        }]}));
        binding(&api, "snap", json!({"policyName": "snap", "validationActions": ["Deny"]}));
        let created = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "snap", "labels": {"app": "web"}},
            "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": {"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                "topologyKey": "zone",
                "labelSelector": {"matchLabels": {"app": "web"}},
                "matchLabelKeys": ["cohort"],
            }]}}},
        })).unwrap();
        assert_eq!(created["metadata"]["labels"]["cohort"], "first");
        assert_eq!(
            created["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0]["labelSelector"]["matchExpressions"],
            json!([{"key": "cohort", "operator": "In", "values": ["first"]}])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shared_microvm_grants_apply_after_mutating_admission() {
        let api = api();
        api.adopt();
        let owner = api.create_object("", "namespaces", None, json!({"metadata": {"name": "shared-owner"}})).unwrap();
        let class = api.create_object("node.k8s.io", "runtimeclasses", None, json!({
            "handler": "microvm-shared", "metadata": {"name": "shared", "annotations": {
                "litek8s.dev/microvm-shared-namespace-uid": owner["metadata"]["uid"],
                "litek8s.dev/microvm-shared-cpu": "2", "litek8s.dev/microvm-shared-memory": "1Gi",
                "litek8s.dev/microvm-shared-idle-seconds": "0",
            }},
        })).unwrap();
        let s = server(Duration::ZERO, Box::new(|_, body| {
            let resource = body["request"]["resource"]["resource"].as_str();
            let ops = if resource == Some("runtimeclasses") {
                let name = body["request"]["object"]["metadata"]["name"].as_str();
                if name == Some("shared") {
                    json!([{"op": "replace", "path": "/metadata/annotations/litek8s.dev~1microvm-shared-memory", "value": "512Mi"}])
                } else {
                    json!([{"op": "replace", "path": "/metadata/uid", "value": "forged"}])
                }
            } else {
                let mut ops = vec![json!({"op": "add", "path": "/spec/runtimeClassName", "value": "shared"})];
                if body["request"]["object"]["metadata"]["name"] == "wrong-namespace" {
                    ops.push(json!({"op": "replace", "path": "/metadata/namespace", "value": "default"}));
                }
                json!(ops)
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        webhook_config(&api, true, "shared-class", json!([url_hook("shared.example.com", &s, "/", json!({
            "rules": [
                {"operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]},
                {"operations": ["CREATE", "UPDATE"], "apiGroups": ["node.k8s.io"], "apiVersions": ["v1"], "resources": ["runtimeclasses"]},
            ],
        }))]));

        let requested = json!({"metadata": {"name": "app"}, "spec": {"containers": [{"name": "app", "image": "pause"}]}});
        let denied = api.create_object("", "pods", Some("default"), requested.clone()).unwrap_err();
        assert_eq!(denied.code, StatusCode::FORBIDDEN);
        assert!(denied.message.contains("Namespace UID"), "{denied}");
        let admitted = api.create_object("", "pods", Some("shared-owner"), requested).unwrap();
        assert_eq!(admitted["spec"]["runtimeClassName"], "shared");
        assert_eq!(admitted["metadata"]["annotations"]["litek8s.dev/microvm-shared-class-uid"], class["metadata"]["uid"]);
        let denied = api.create_object("", "pods", Some("shared-owner"), json!({
            "metadata": {"name": "wrong-namespace"}, "spec": {"containers": [{"name": "app", "image": "pause"}]},
        })).unwrap_err();
        assert_eq!(denied.code, StatusCode::FORBIDDEN);
        assert!(denied.message.contains("Namespace UID"), "{denied}");

        let denied = api.update_object("node.k8s.io", "runtimeclasses", class.clone()).unwrap_err();
        assert!(denied.message.contains("microvm-shared-memory"), "{denied}");
        let mut replacement = class;
        replacement["metadata"]["name"] = json!("another-group");
        let denied = api.create_object("node.k8s.io", "runtimeclasses", None, replacement).unwrap_err();
        assert!(denied.message.contains("metadata.uid"), "{denied}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn effective_pod_affinity_is_checked_after_mutating_webhooks() {
        let api = api();
        api.adopt();
        let mutation_store = api.store_arc();
        let s = server(Duration::ZERO, Box::new(move |_: &str, body: &Value| {
            let name = body.pointer("/request/object/metadata/name").and_then(Value::as_str).unwrap_or("");
            let operation = body.pointer("/request/operation").and_then(Value::as_str).unwrap_or("");
            let weight = |value: Value| json!([{
                "op": "replace",
                "path": "/spec/affinity/podAffinity/preferredDuringSchedulingIgnoredDuringExecution/0/weight",
                "value": value,
            }]);
            let ops = match (operation, name) {
                ("CREATE", "huge" | "huge-internal") => weight(json!(101)),
                ("CREATE", "fraction" | "fraction-internal") => weight(json!(50.0)),
                ("CREATE", "corrected" | "corrected-apply" | "corrected-internal") => weight(json!(100)),
                ("CREATE", "missing-topology") => json!([{
                    "op": "remove",
                    "path": "/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/topologyKey",
                }]),
                ("CREATE", "malformed-term-list") => json!([{
                    "op": "replace",
                    "path": "/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution",
                    "value": {"topologyKey": "zone"},
                }]),
                ("CREATE", "null-selector") => json!([{
                    "op": "replace",
                    "path": "/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/labelSelector",
                    "value": {"matchExpressions": [{"key": "app", "operator": "In", "values": [null]}]},
                }]),
                ("UPDATE", "uid-status") => json!([{
                    "op": "replace",
                    "path": "/metadata/uid",
                    "value": "forged-uid",
                }]),
                ("UPDATE", "raced-status") => {
                    let key = ObjectKey::new("", "pods", "default", name);
                    let mut current = mutation_store.get(&key).unwrap();
                    if current["spec"]["containers"][0]["image"] != "changed" {
                        current["spec"]["containers"][0]["image"] = json!("changed");
                        mutation_store.update(key, current, None).unwrap();
                    }
                    json!([])
                }
                ("UPDATE", "kept" | "kept-internal") => json!([{
                    "op": "replace",
                    "path": "/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/topologyKey",
                    "value": "rack",
                }]),
                _ => return review(body, json!({"allowed": true})),
            };
            review(body, json!({"allowed": true, "patchType": "JSONPatch", "patch": b64_patch(ops)}))
        })).await;
        webhook_config(&api, true, "rewrite", json!([url_hook("rewrite.example.com", &s, "/", json!({
            "rules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods", "pods/status"]}],
        }))]));

        let preferred = |name: &str| json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": name, "namespace": "default"},
            "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": {"podAffinity": {
                "preferredDuringSchedulingIgnoredDuringExecution": [{"weight": 1, "podAffinityTerm": {"topologyKey": "zone", "labelSelector": {"matchLabels": {"app": "web"}}}}],
            }}},
        });
        let required = |name: &str| json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": name, "namespace": "default", "labels": {"cohort": "first"}},
            "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": {"podAffinity": {
                "requiredDuringSchedulingIgnoredDuringExecution": [{
                    "topologyKey": "zone",
                    "labelSelector": {"matchExpressions": [{"key": "track", "operator": "In", "values": ["yes"]}]},
                    "matchLabelKeys": ["cohort"],
                }],
            }}},
        });
        let send = |method: hyper::Method, path: &str, query: &str, content_type: &str, body: Value| {
            let api = api.clone();
            let path = path.to_string();
            let query = query.to_string();
            let content_type = content_type.to_string();
            async move {
                let req = crate::kube::server::Req::for_test(method, &query, &content_type, &serde_json::to_vec(&body).unwrap());
                crate::kube::server::route(&api, &path, &req, None).await
            }
        };
        let http_err = send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", preferred("huge")).await.unwrap_err();
        assert!(http_err.message.contains("Invalid value: 101: must be in the range 1-100"), "{}", http_err.message);
        let internal_err = api.create_object("", "pods", Some("default"), preferred("huge-internal")).unwrap_err();
        assert!(internal_err.message.contains("Invalid value: 101: must be in the range 1-100"), "{}", internal_err.message);
        let http_fraction = send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", preferred("fraction")).await.unwrap_err();
        assert!(http_fraction.message.contains("Invalid value: 50.0: must be in the range 1-100"), "{}", http_fraction.message);
        let internal_fraction = api.create_object("", "pods", Some("default"), preferred("fraction-internal")).unwrap_err();
        assert!(internal_fraction.message.contains("50.0"), "{}", internal_fraction.message);
        let invalid_weight = |name| {
            let mut pod = preferred(name);
            pod["spec"]["affinity"]["podAffinity"]["preferredDuringSchedulingIgnoredDuringExecution"][0]["weight"] = json!(101);
            pod
        };
        assert_eq!(
            send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", invalid_weight("corrected")).await.unwrap().status(),
            StatusCode::CREATED
        );
        assert_eq!(
            send(hyper::Method::PATCH, "/api/v1/namespaces/default/pods/corrected-apply", "fieldManager=kubectl", "application/apply-patch+yaml", invalid_weight("corrected-apply")).await.unwrap().status(),
            StatusCode::CREATED
        );
        api.create_object("", "pods", Some("default"), invalid_weight("corrected-internal")).unwrap();
        for name in ["corrected", "corrected-apply", "corrected-internal"] {
            let stored = api.get_object("", "pods", "default", name).unwrap();
            assert_eq!(stored.pointer("/spec/affinity/podAffinity/preferredDuringSchedulingIgnoredDuringExecution/0/weight"), Some(&json!(100)));
        }
        let missing = send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", required("missing-topology")).await.unwrap_err();
        assert!(missing.message.contains("topologyKey: Required value"), "{}", missing.message);
        let malformed = send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", required("malformed-term-list")).await.unwrap_err();
        assert!(malformed.message.contains("requiredDuringSchedulingIgnoredDuringExecution: Invalid value: must be an array"), "{}", malformed.message);
        let nullable = api.create_object("", "pods", Some("default"), required("null-selector")).unwrap();
        let selector = nullable.pointer("/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/labelSelector").unwrap();
        assert_eq!(selector.pointer("/matchExpressions/0/values"), Some(&json!([""])));
        assert!(crate::kube::selector::LabelSelector::from_object(Some(selector)).unwrap()
            .matches_labels(Some(&json!({"app": "", "cohort": "first"}))));
        let nullable_label = |name| {
            let mut pod = required(name);
            pod["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0]["labelSelector"] =
                json!({"matchLabels": {"app": null}});
            pod
        };
        assert_eq!(
            send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", nullable_label("null-post")).await.unwrap().status(),
            StatusCode::CREATED
        );
        assert_eq!(
            send(hyper::Method::PATCH, "/api/v1/namespaces/default/pods/null-apply", "fieldManager=kubectl", "application/apply-patch+yaml", nullable_label("null-apply")).await.unwrap().status(),
            StatusCode::CREATED
        );
        let legacy = nullable_label("null-legacy");
        api.store().create(ObjectKey::new("", "pods", "default", "null-legacy"), legacy).unwrap();
        assert_eq!(
            send(hyper::Method::PATCH, "/api/v1/namespaces/default/pods/null-legacy", "", "application/merge-patch+json", json!({"metadata": {"labels": {"extra": "label"}}})).await.unwrap().status(),
            StatusCode::OK
        );
        for name in ["null-post", "null-apply", "null-legacy"] {
            let stored = api.get_object("", "pods", "default", name).unwrap();
            assert_eq!(stored.pointer("/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/labelSelector/matchLabels/app"), Some(&json!("")));
        }

        let stable = required("stable");
        assert_eq!(
            send(hyper::Method::PATCH, "/api/v1/namespaces/default/pods/stable", "fieldManager=kubectl", "application/apply-patch+yaml", stable.clone()).await.unwrap().status(),
            StatusCode::CREATED
        );
        let selector = api.get_object("", "pods", "default", "stable").unwrap()["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0]["labelSelector"]["matchExpressions"].clone();
        assert_eq!(selector, json!([
            {"key": "track", "operator": "In", "values": ["yes"]},
            {"key": "cohort", "operator": "In", "values": ["first"]},
        ]));
        let mut relabeled = stable;
        relabeled["metadata"].as_object_mut().unwrap().remove("labels");
        assert_eq!(
            send(hyper::Method::PATCH, "/api/v1/namespaces/default/pods/stable", "fieldManager=kubectl", "application/apply-patch+yaml", relabeled).await.unwrap().status(),
            StatusCode::OK
        );
        let stored = api.get_object("", "pods", "default", "stable").unwrap();
        assert_eq!(stored["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0]["labelSelector"]["matchExpressions"], selector);
        assert!(stored.pointer("/metadata/labels/cohort").is_none());

        assert_eq!(
            send(hyper::Method::POST, "/api/v1/namespaces/default/pods", "", "application/json", required("kept")).await.unwrap().status(),
            StatusCode::CREATED
        );
        let edited = send(
            hyper::Method::PATCH,
            "/api/v1/namespaces/default/pods/kept",
            "",
            "application/merge-patch+json",
            json!({"metadata": {"labels": {"team": "a"}}}),
        ).await.unwrap_err();
        assert!(edited.message.contains("pod updates may not change fields other than"), "{}", edited.message);
        assert_eq!(
            api.get_object("", "pods", "default", "kept").unwrap()["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0]["topologyKey"],
            "zone"
        );

        let created = api.create_object("", "pods", Some("default"), required("kept-internal")).unwrap();
        let mut labeled = created;
        labeled["metadata"]["labels"]["team"] = json!("b");
        let internal_edit = api.update_object("", "pods", labeled).unwrap_err();
        assert!(internal_edit.message.contains("pod updates may not change fields other than"), "{}", internal_edit.message);
        assert_eq!(
            api.get_object("", "pods", "default", "kept-internal").unwrap().pointer("/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/topologyKey"),
            Some(&json!("zone"))
        );

        assert_eq!(
            send(hyper::Method::PUT, "/api/v1/namespaces/default/pods/kept/status", "", "application/json", json!({"status": {"phase": "Running"}})).await.unwrap().status(),
            StatusCode::OK
        );
        let mut internal_status = api.get_object("", "pods", "default", "kept-internal").unwrap();
        internal_status["status"]["phase"] = json!("Running");
        api.update_status("", "pods", internal_status).unwrap();
        for name in ["kept", "kept-internal"] {
            let stored = api.get_object("", "pods", "default", name).unwrap();
            assert_eq!(stored["status"]["phase"], "Running");
            assert_eq!(
                stored.pointer("/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/0/topologyKey"),
                Some(&json!("zone"))
            );
        }
        let finalize = send(hyper::Method::PUT, "/api/v1/namespaces/default/pods/kept/finalize", "", "application/json", preferred("kept")).await.unwrap_err();
        assert_eq!(finalize.code, StatusCode::METHOD_NOT_ALLOWED);
        let unchanged = api.create_object("", "pods", Some("default"), required("uid-status")).unwrap();
        let uid_change = send(
            hyper::Method::PUT, "/api/v1/namespaces/default/pods/uid-status/status", "", "application/json",
            json!({"metadata": {"uid": unchanged["metadata"]["uid"]}, "status": {"phase": "Running"}}),
        ).await.unwrap_err();
        assert!(uid_change.message.contains("metadata.uid"));
        assert_eq!(api.get_object("", "pods", "default", "uid-status").unwrap(), unchanged);
        let created = api.create_object("", "pods", Some("default"), required("raced-status")).unwrap();
        let status_url = "/api/v1/namespaces/default/pods/raced-status/status";
        assert_eq!(
            send(hyper::Method::PUT, status_url, "", "application/json", json!({"status": {"phase": "Running"}})).await.unwrap().status(),
            StatusCode::OK
        );
        let raced = api.get_object("", "pods", "default", "raced-status").unwrap();
        assert_eq!(raced["spec"]["containers"][0]["image"], "changed");
        assert_eq!(raced["status"]["phase"], "Running");
        let stale = send(
            hyper::Method::PUT, status_url, "", "application/json",
            json!({"metadata": {"resourceVersion": created["metadata"]["resourceVersion"]}, "status": {"phase": "Failed"}}),
        ).await.unwrap_err();
        assert_eq!(stale.code, StatusCode::CONFLICT);

        for (name, weight) in [("legacy", json!(50.0)), ("legacy-range", json!(101))] {
            let mut pod = preferred(name);
            pod["spec"]["affinity"]["podAffinity"]["preferredDuringSchedulingIgnoredDuringExecution"][0]["weight"] = weight;
            pod["metadata"]["uid"] = json!(format!("{name}-uid"));
            api.store().create(ObjectKey::new("", "pods", "default", name), pod).unwrap();
        }
        assert_eq!(
            send(hyper::Method::PATCH, "/api/v1/namespaces/default/pods/legacy", "", "application/merge-patch+json", json!({"metadata": {"labels": {"team": "stored"}}})).await.unwrap().status(),
            StatusCode::OK
        );
        let legacy = api.get_object("", "pods", "default", "legacy").unwrap();
        assert_eq!(legacy["metadata"]["labels"]["team"], "stored");
        assert_eq!(legacy["spec"]["affinity"]["podAffinity"]["preferredDuringSchedulingIgnoredDuringExecution"][0]["weight"], json!(50.0));
        let mut legacy_range = api.get_object("", "pods", "default", "legacy-range").unwrap();
        legacy_range["metadata"]["labels"] = json!({"team": "stored"});
        api.update_object("", "pods", legacy_range).unwrap();
        assert_eq!(
            api.get_object("", "pods", "default", "legacy-range").unwrap()["spec"]["affinity"]["podAffinity"]["preferredDuringSchedulingIgnoredDuringExecution"][0]["weight"],
            json!(101)
        );
    }

    async fn http_status(addr: &str, method: &str, path: &str, content_type: &str, body: &str) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8(raw).unwrap();
        text.split(' ').nth(1).unwrap().parse().unwrap()
    }

    fn deployment_below_hpa_minimum() -> (Value, Value) {
        let deployment = json!({
            "metadata": {"name": "web"},
            "spec": {"replicas": 1, "selector": {"matchLabels": {"app": "web"}}, "template": {
                "metadata": {"labels": {"app": "web"}},
                "spec": {"containers": [{"name": "web", "image": "nginx"}]}
            }}
        });
        let hpa = json!({
            "metadata": {"name": "web"},
            "spec": {"scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "web"},
                "minReplicas": 3, "maxReplicas": 5}
        });
        (deployment, hpa)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hpa_scale_completion_fences_status_during_admission() -> anyhow::Result<()> {
        use crate::kube::controllers::hpa::{Controller, GROUP, PLURAL};
        use std::sync::atomic::{AtomicBool, Ordering};

        for change in ["edit target", "replace target", "replace hpa", "retarget hpa", "remap scale"] {
            let api = api();
            api.adopt();
            let (deployment, mut hpa) = deployment_below_hpa_minimum();
            if change == "remap scale" {
                api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
                    "metadata": {"name": "widgets.race.example.test"},
                    "spec": {"group": "race.example.test", "scope": "Namespaced",
                        "names": {"plural": "widgets", "kind": "Widget"},
                        "versions": [{"name": "v1", "served": true, "storage": true,
                            "schema": {"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}},
                            "subresources": {"scale": {"specReplicasPath": ".spec.count", "statusReplicasPath": ".status.replicas"}}}]}
                }))?;
                api.create_object("race.example.test", "widgets", Some("default"), json!({
                    "metadata": {"name": "web"}, "spec": {"count": 1, "other": 4}
                }))?;
                hpa["spec"]["scaleTargetRef"] = json!({"apiVersion": "race.example.test/v1", "kind": "Widget", "name": "web"});
            } else {
                api.create_object("apps", "deployments", Some("default"), deployment.clone())?;
            }
            api.create_object(GROUP, PLURAL, Some("default"), hpa.clone())?;
            let hooked = api.clone();
            let once = AtomicBool::new(true);
            let s = server(Duration::ZERO, Box::new(move |_, body| {
                if once.swap(false, Ordering::Relaxed) {
                    match change {
                        "edit target" => {
                            let mut target = hooked.get_object("apps", "deployments", "default", "web").unwrap();
                            target["metadata"]["annotations"]["test.example/updated"] = json!("true");
                            hooked.update_object("apps", "deployments", target).unwrap();
                        }
                        "replace target" => {
                            hooked.delete_named("apps", "deployments", "default", "web").unwrap();
                            hooked.create_object("apps", "deployments", Some("default"), deployment.clone()).unwrap();
                        }
                        "replace hpa" => {
                            hooked.delete_named(GROUP, PLURAL, "default", "web").unwrap();
                            hooked.create_object(GROUP, PLURAL, Some("default"), hpa.clone()).unwrap();
                        }
                        "retarget hpa" => {
                            let mut live = hooked.get_object(GROUP, PLURAL, "default", "web").unwrap();
                            live["spec"]["scaleTargetRef"]["name"] = json!("other");
                            hooked.update_object(GROUP, PLURAL, live).unwrap();
                        }
                        "remap scale" => {
                            let group = "apiextensions.k8s.io";
                            let plural = "customresourcedefinitions";
                            let mut crd = hooked.get_object(group, plural, "", "widgets.race.example.test").unwrap();
                            crd["spec"]["versions"][0]["subresources"]["scale"]["specReplicasPath"] = json!(".spec.other");
                            hooked.update_object(group, plural, crd).unwrap();
                        }
                        _ => unreachable!(),
                    }
                }
                review(body, json!({"allowed": true}))
            })).await;
            webhook_config(&api, false, "status", json!([url_hook("status.example.test", &s, "/status", json!({
                "rules": [{"operations": ["UPDATE"], "apiGroups": [GROUP], "apiVersions": ["*"], "resources": ["horizontalpodautoscalers/status"]}]
            }))]));

            let live = || api.get_object(GROUP, PLURAL, "default", "web").unwrap();
            let rescale_events = || api.store().list("", "events", Some("default")).0.into_iter()
                .filter(|event| event["reason"] == "SuccessfulRescale").count();
            let mut controller = Controller::default();
            assert_eq!(controller.reconcile(&api, "default", "web").await?, Some(Duration::from_millis(250)), "{change}");
            assert!(live()["status"]["lastScaleTime"].is_null(), "{change}");
            assert_eq!(rescale_events(), 0, "{change}");

            if change == "replace target" || change == "replace hpa" {
                // Keep the fresh HPA decision within bounds so it cannot
                // produce another scale while checking the rejected status.
                let mut target = api.get_object("apps", "deployments", "default", "web").unwrap();
                target["spec"]["replicas"] = json!(3);
                api.update_object("apps", "deployments", target)?;
            }
            controller.reconcile(&api, "default", "web").await?;
            if change == "edit target" {
                assert!(live()["status"]["lastScaleTime"].is_string());
                assert_eq!(live()["status"]["desiredReplicas"], 3);
                tokio::time::timeout(Duration::from_secs(2), async {
                    while rescale_events() == 0 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await?;
                assert_eq!(rescale_events(), 1);
            } else {
                assert!(live()["status"]["lastScaleTime"].is_null(), "{change}");
                assert_eq!(rescale_events(), 0, "{change}");
            }
            if change == "remap scale" {
                let target = api.get_object("race.example.test", "widgets", "default", "web").unwrap();
                assert_eq!(target["spec"], json!({"count": 3, "other": 4}));
                assert_eq!(live()["status"]["currentReplicas"], 4);
            }
        }
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hpa_scale_continues_while_rescale_event_admission_is_paused() -> anyhow::Result<()> {
        use crate::kube::controllers::hpa::{Controller, GROUP, PLURAL};
        use std::sync::atomic::{AtomicBool, Ordering};

        let api = api();
        api.adopt();
        let (deployment, hpa) = deployment_below_hpa_minimum();
        api.create_object("apps", "deployments", Some("default"), deployment)?;
        api.create_object(GROUP, PLURAL, Some("default"), hpa)?;
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let reject_once = AtomicBool::new(true);
        let s = gated_server_on("127.0.0.1:0", Duration::ZERO, Box::new(move |path, body| {
            if path.starts_with("/events?") && reject_once.swap(false, Ordering::Relaxed) {
                return review(body, json!({"allowed": false, "status": {"code": 403, "message": "retry this Event"}}));
            }
            review(body, json!({"allowed": true}))
        }), Some(("/pause", gate.clone()))).await.unwrap();
        let rules = json!({"rules": [{"operations": ["CREATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["events"]}]});
        webhook_config(&api, false, "events", json!([
            url_hook("pause.example.test", &s, "/pause", rules.clone()),
            url_hook("events.example.test", &s, "/events", rules),
        ]));

        let live = || api.get_object(GROUP, PLURAL, "default", "web").unwrap();
        let replicas = || api.get_object("apps", "deployments", "default", "web").unwrap()["spec"]["replicas"].clone();
        let attempts = || -> Vec<Value> {
            s.seen.lock().unwrap().iter().filter(|(path, body)| path.starts_with("/pause?")
                && body["request"]["object"]["reason"] == "SuccessfulRescale")
                .map(|(_, body)| body["request"]["object"]["metadata"]["name"].clone()).collect()
        };
        let rescale_events = || -> Vec<Value> {
            api.store().list("", "events", Some("default")).0.into_iter()
                .filter(|event| event["reason"] == "SuccessfulRescale").collect()
        };
        let mut controller = Controller::default();
        tokio::time::timeout(Duration::from_secs(2), controller.reconcile(&api, "default", "web")).await??;
        assert_eq!(replicas(), 3);
        assert_eq!(live()["status"]["desiredReplicas"], 3);
        tokio::time::timeout(Duration::from_secs(2), async {
            while attempts().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;

        let mut hpa = live();
        hpa["spec"]["minReplicas"] = json!(4);
        api.update_object(GROUP, PLURAL, hpa)?;
        tokio::time::timeout(Duration::from_secs(2), controller.reconcile(&api, "default", "web")).await??;
        assert_eq!(replicas(), 4);
        assert_eq!(live()["status"]["desiredReplicas"], 4);
        tokio::time::timeout(Duration::from_secs(2), async {
            while attempts().len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        assert!(rescale_events().is_empty());
        gate.add_permits(1);

        tokio::time::timeout(Duration::from_secs(2), async {
            while rescale_events().len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        let attempts = attempts();
        assert_eq!(attempts.len(), 3);
        assert_ne!(attempts[0], attempts[1]);
        assert!(attempts[..2].contains(&attempts[2]));
        let rescale = rescale_events();
        assert_eq!(rescale.len(), 2);
        assert!(rescale.iter().all(|event| event["involvedObject"]["uid"] == live()["metadata"]["uid"]));
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scale_commit_conflicts_when_the_mapping_changes_during_admission() {
        let api = api();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(crate::kube::serve_listener(api.clone(), listener));
        let scale = json!({"specReplicasPath": ".spec.count", "statusReplicasPath": ".status.replicas"});
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
            "metadata": {"name": "widgets.race.example.test"},
            "spec": {"group": "race.example.test", "scope": "Namespaced",
                "names": {"plural": "widgets", "kind": "Widget"},
                "versions": [{"name": "v1", "served": true, "storage": true,
                    "schema": {"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}},
                    "subresources": {"scale": scale}}]}
        })).unwrap();
        api.create_object("race.example.test", "widgets", Some("default"), json!({
            "apiVersion": "race.example.test/v1", "kind": "Widget", "metadata": {"name": "one"},
            "spec": {"count": 1, "pool": "keep"}
        })).unwrap();
        let hooked = api.clone();
        let s = server(Duration::ZERO, Box::new(move |_path, body| {
            let crd_key = ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.race.example.test");
            let mut crd = hooked.store().get(&crd_key).unwrap();
            crd["spec"]["versions"][0]["subresources"]["scale"]["specReplicasPath"] = json!(".spec.other");
            let crd_rv = crd["metadata"]["resourceVersion"].as_str().unwrap().parse().unwrap();
            hooked.store().update(crd_key, crd, Some(crd_rv)).unwrap();
            let obj_key = ObjectKey::new("race.example.test", "widgets", "default", "one");
            let mut object = hooked.store().get(&obj_key).unwrap();
            object["spec"]["pool"] = json!("edited");
            let obj_rv = object["metadata"]["resourceVersion"].as_str().unwrap().parse().unwrap();
            hooked.store().update(obj_key, object, Some(obj_rv)).unwrap();
            review(body, json!({"allowed": true}))
        })).await;
        webhook_config(&api, false, "scale", json!([url_hook("scale.example.test", &s, "/scale", json!({
            "rules": [{"operations": ["UPDATE"], "apiGroups": ["race.example.test"], "apiVersions": ["*"], "resources": ["widgets/scale"]}]
        }))]));
        let status = http_status(&addr, "PATCH", "/apis/race.example.test/v1/namespaces/default/widgets/one/scale", "application/merge-patch+json", r#"{"spec":{"replicas":9}}"#).await;
        assert_eq!(status, 409);
        let object = api.get_object("race.example.test", "widgets", "default", "one").unwrap();
        assert_eq!(object["spec"]["count"], 1);
        assert_eq!(object["spec"]["pool"], "edited");
        assert!(object["spec"].get("other").is_none_or(Value::is_null), "{object}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slow_scale_conversion_does_not_block_other_controllers() {
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.set_hpa_controller(crate::integrations::HpaController::Builtin);
        let api = Arc::new(state);
        let s = server(Duration::from_secs(3), Box::new(|_path, body| {
            let desired = body.pointer("/request/desiredAPIVersion").cloned().unwrap_or(json!("blocks.example.test/v2"));
            let mut objects = body.pointer("/request/objects").cloned().unwrap_or(json!([]));
            if let Some(list) = objects.as_array_mut() {
                for object in list.iter_mut() {
                    object["apiVersion"] = desired.clone();
                }
            }
            (200, json!({"response": {"uid": body.pointer("/request/uid").cloned().unwrap_or(json!("")), "result": {"status": "Success"}, "convertedObjects": objects}}))
        })).await;
        let version = |name: &str, storage: bool| json!({
            "name": name, "served": true, "storage": storage,
            "schema": {"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}},
            "subresources": {"scale": {"specReplicasPath": ".spec.replicas", "statusReplicasPath": ".status.replicas", "labelSelectorPath": ".status.selector"}}
        });
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
            "metadata": {"name": "workers.blocks.example.test"},
            "spec": {"group": "blocks.example.test", "scope": "Namespaced",
                "names": {"plural": "workers", "kind": "Worker"},
                "conversion": {"strategy": "Webhook", "webhook": {"conversionReviewVersions": ["v1"], "clientConfig": {"url": format!("https://localhost:{}/convert", s.port), "caBundle": s.ca}}},
                "versions": [version("v1", true), version("v2", false)]}
        })).unwrap();
        api.create_object("blocks.example.test", "workers", Some("default"), json!({
            "apiVersion": "blocks.example.test/v1", "kind": "Worker", "metadata": {"name": "one"}, "spec": {"replicas": 2}
        })).unwrap();
        // The preferred version is v2. Keep the stored object at v1, the storage
        // version, so the scale read has to convert.
        let key = ObjectKey::new("blocks.example.test", "workers", "default", "one");
        let mut stored = api.store().get(&key).unwrap();
        stored["apiVersion"] = json!("blocks.example.test/v1");
        let rv = stored["metadata"]["resourceVersion"].as_str().unwrap().parse().unwrap();
        api.store().update(key, stored, Some(rv)).unwrap();
        api.create_object("autoscaling", "horizontalpodautoscalers", Some("default"), json!({
            "apiVersion": "autoscaling/v2", "kind": "HorizontalPodAutoscaler", "metadata": {"name": "one", "namespace": "default"},
            "spec": {"scaleTargetRef": {"apiVersion": "blocks.example.test/v1", "kind": "Worker", "name": "one"}, "minReplicas": 1, "maxReplicas": 3}
        })).unwrap();
        tokio::spawn(crate::kube::controllers::run(api.clone()));
        let started = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if !s.seen.lock().unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await;
        assert!(started.is_ok(), "the scale read never called conversion");
        assert_eq!(s.seen.lock().unwrap()[0].1["request"]["desiredAPIVersion"], "blocks.example.test/v2");
        api.create_object("apps", "deployments", Some("default"), json!({
            "apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web", "namespace": "default"},
            "spec": {"replicas": 1, "selector": {"matchLabels": {"app": "web"}},
                "template": {"metadata": {"labels": {"app": "web"}}, "spec": {"containers": [{"name": "app", "image": "nginx"}]}}}
        })).unwrap();
        let reconciled = tokio::time::timeout(Duration::from_millis(800), async {
            loop {
                if !api.store().keys_of_resource("apps", "replicasets").is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await;
        assert!(reconciled.is_ok(), "a deployment reconcile waited on scale conversion");
    }

    #[test]
    fn stored_policy_evaluates_normalized_semver() {
        let api = api();
        let pods = api.resource("", "pods").unwrap();
        policy(&api, "p", json!({"validations": [{"expression": "!isSemver('v1', true)", "message": "normalized"}]}));
        binding(&api, "b", json!({"policyName": "p"}));
        assert_eq!(
            denial(&api, &attrs(&pods, "CREATE"), &pod()).unwrap().2,
            "ValidatingAdmissionPolicy 'p' with binding 'b' denied request: normalized"
        );
    }
}
