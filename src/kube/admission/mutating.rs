//! CEL-backed mutating admission policies.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::*;
use crate::kube::{defaults as resource_defaults, managed, openapi, patch};

const GROUP: &str = "admissionregistration.k8s.io";
const POLICIES: &str = "mutatingadmissionpolicies";
const BINDINGS: &str = "mutatingadmissionpolicybindings";

fn configured(api: &ApiState) -> bool {
    !api.store().keys_of_resource(GROUP, BINDINGS).is_empty()
}

pub(in crate::kube) fn active(api: &ApiState, a: &Attributes<'_>) -> bool {
    eligible(a) && configured(api)
}

pub(in crate::kube) fn policy_kind(group: &str, kind: &str) -> bool {
    group == GROUP && matches!(kind, "MutatingAdmissionPolicy" | "MutatingAdmissionPolicyBinding")
}

pub(in crate::kube) fn defaults(kind: &str, obj: &mut Value) {
    let policy = kind == "MutatingAdmissionPolicy";
    let Some(spec) = obj.get_mut("spec").and_then(Value::as_object_mut) else {
        return;
    };
    if policy && spec.get("failurePolicy").is_none_or(Value::is_null) {
        spec.insert("failurePolicy".into(), json!("Fail"));
    }
    let field = if policy { "matchConstraints" } else { "matchResources" };
    if let Some(criteria) = spec.get_mut(field).and_then(Value::as_object_mut) {
        for (field, value) in [
            ("matchPolicy", json!("Equivalent")),
            ("namespaceSelector", json!({})),
            ("objectSelector", json!({})),
        ] {
            if criteria.get(field).is_none_or(Value::is_null) {
                criteria.insert(field.into(), value);
            }
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct InvocationKey(String, String, String, String);

struct Invocation {
    key: InvocationKey,
    policy: Value,
    param: Option<Value>,
    matched: ResourceType,
}

impl Invocation {
    fn error(&self, error: String) -> ApiError {
        policy_error(&self.key.0, &self.key.1, error, "Invalid")
    }
}

fn policy_error(policy: &str, binding: &str, error: String, reason: &'static str) -> ApiError {
    let message = if binding.is_empty() {
        format!("policy {policy:?} denied request: {error}")
    } else {
        format!("policy '{policy}' with binding '{binding}' denied request: {error}")
    };
    ApiError::new(StatusCode::FORBIDDEN, reason, message)
}

fn eligible(a: &Attributes<'_>) -> bool {
    matches!(a.operation, "CREATE" | "UPDATE" | "CONNECT")
        && !matches!(a.rt.group.as_str(), "authentication.k8s.io" | "authorization.k8s.io")
        && !(a.rt.group == GROUP
            && matches!(
                a.rt.plural.as_str(),
                POLICIES | BINDINGS | "validatingadmissionpolicies" | "validatingadmissionpolicybindings"
            ))
}

// All resource and selector matching for a pass sees the same object.
// Conditions and mutations are evaluated later, on the evolving object.
fn matched_resource(api: &ApiState, constraints: Option<&Value>, a: &Attributes<'_>, obj: &Value) -> Option<ResourceType> {
    let Some(c) = constraints else { return Some(a.rt.clone()) };
    if !selectors_match(api, c, a, obj) {
        return None;
    }
    let equivalents = || {
        let events = a.rt.plural == "events" && matches!(a.rt.group.as_str(), "" | "events.k8s.io");
        api.registry
            .groups()
            .into_iter()
            .filter(move |(group, _)| group == &a.rt.group || (events && matches!(group.as_str(), "" | "events.k8s.io")))
            .flat_map(|(group, versions)| {
                versions
                    .into_iter()
                    .filter_map(move |version| api.registry.find(&group, &version, &a.rt.plural))
            })
            .filter(|rt| !rt.aggregated && rt.kind == a.rt.kind && (a.sub != Some("scale") || rt.has_scale))
            .filter(|rt| rt.group != a.rt.group || rt.version != a.rt.version)
    };
    let find = |rules: &[Value]| {
        let named_match = |rule: &Value, a: &Attributes<'_>| {
            let names = strings(rule.get("resourceNames"));
            (names.is_empty() || names.contains(&a.name)) && rule_matches(rule, a)
        };
        if rules.iter().any(|rule| named_match(rule, a)) {
            return Some(a.rt.clone());
        }
        if util::s(c, "/matchPolicy") == "Exact" || rules.is_empty() {
            return None;
        }
        let alternatives: Vec<_> = equivalents().collect();
        for rule in rules {
            for rt in &alternatives {
                if named_match(rule, &Attributes { rt, ..*a }) {
                    return Some(rt.clone());
                }
            }
        }
        None
    };
    let rules = |field| c.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    if find(rules("excludeResourceRules")).is_some() {
        return None;
    }
    let included = rules("resourceRules");
    if included.is_empty() { Some(a.rt.clone()) } else { find(included) }
}

fn param_type(api: &ApiState, kind: &Value) -> Option<ResourceType> {
    let version = util::s(kind, "/apiVersion");
    let (group, version) = version.split_once('/').unwrap_or(("", version));
    let rt = api.resource_for_kind(group, util::s(kind, "/kind"))?;
    api.registry.find(group, version, &rt.plural).filter(|rt| !rt.aggregated)
}

pub(super) fn authorize(api: &ApiState, a: &Attributes<'_>, object: &Value) -> Result<(), ApiError> {
    use super::super::rbac;
    if !policy_kind(&a.rt.group, &a.rt.kind)
        || !matches!(a.operation, "CREATE" | "UPDATE")
        || api.authz.mode == rbac::Mode::AlwaysAllow
    {
        return Ok(());
    }
    let Some(user) = a.user.filter(|user| !user.is_master()) else {
        return Ok(());
    };
    let previous = |field| a.old.and_then(|obj| obj.pointer(field));
    let (policy, verb, namespace, name, field) = if a.rt.plural == POLICIES {
        let kind = object.pointer("/spec/paramKind").filter(|v| !v.is_null());
        if kind.is_none() || kind == previous("/spec/paramKind") {
            return Ok(());
        }
        (None, "get", "*", "*", "spec.paramKind")
    } else {
        let reference = object.pointer("/spec/paramRef").filter(|v| !v.is_null());
        let policy = util::s(object, "/spec/policyName");
        if reference.is_none()
            || (reference == previous("/spec/paramRef") && previous("/spec/policyName").and_then(Value::as_str) == Some(policy))
        {
            return Ok(());
        }
        let reference = reference.unwrap();
        let name = util::s(reference, "/name");
        let verb = if name.is_empty() { "list" } else { "get" };
        (
            api.get_object(GROUP, POLICIES, "", policy),
            verb,
            util::s(reference, "/namespace"),
            name,
            "spec.paramRef",
        )
    };
    let kind = if a.rt.plural == POLICIES {
        object.pointer("/spec/paramKind")
    } else {
        policy.as_ref().and_then(|p| p.pointer("/spec/paramKind"))
    };
    let version = kind.map(|kind| util::s(kind, "/apiVersion")).unwrap_or("*/*");
    let (group, version) = version.split_once('/').unwrap_or(("", version));
    let rt = kind.and_then(|kind| param_type(api, kind));
    let attributes = rbac::Attributes {
        api_version: version.into(),
        ..rbac::Attributes::resource(verb, group, rt.as_ref().map_or("*", |rt| &rt.plural), namespace, name)
    };
    if api.rbac.policy(api).authorize(user, &attributes).allowed {
        return Ok(());
    }
    let error = format!(
        "{field}: Forbidden: user {:?} must have {verb:?} permission on the referenced parameters",
        user.username
    );
    if api.authz.mode == rbac::Mode::RbacAudit {
        eprintln!("apiserver: RBAC-audit: DENY admission policy parameters: {error}");
        return Ok(());
    }
    Err(ApiError::invalid_fields(a.rt, a.name, &[error]))
}

async fn select_params(
    api: &ApiState,
    a: &Attributes<'_>,
    rt: Option<&ResourceType>,
    binding: &Value,
) -> Result<Vec<Option<Value>>, String> {
    let (Some(rt), Some(pref)) = (rt, binding.pointer("/spec/paramRef").filter(|v| !v.is_null())) else {
        return Ok(vec![None]);
    };
    let mut namespace = util::s(pref, "/namespace");
    if rt.namespaced && namespace.is_empty() {
        namespace = a.namespace;
        if namespace.is_empty() {
            return Err("cannot use namespaced paramRef in policy binding that matches cluster-scoped resources".into());
        }
    } else if !rt.namespaced && !namespace.is_empty() {
        return Err("paramRef.namespace must not be provided for a cluster-scoped `paramKind`".into());
    }
    let name = util::s(pref, "/name");
    let params = if name.is_empty() {
        let selector = LabelSelector::from_object(pref.get("selector")).ok_or("invalid paramRef selector")?;
        api.store()
            .list(&rt.group, &rt.plural, Some(namespace))
            .0
            .into_iter()
            .filter(|p| selector.matches(p))
            .collect()
    } else {
        api.get_object(&rt.group, &rt.plural, namespace, name)
            .into_iter()
            .collect::<Vec<_>>()
    };
    if params.is_empty() && util::s(pref, "/parameterNotFoundAction") != "Allow" {
        return Err("no params found for policy binding with `Deny` parameterNotFoundAction".into());
    }
    Ok(api
        .served_as(rt, params)
        .await
        .map_err(|e| e.message)?
        .into_iter()
        .map(Some)
        .collect())
}

async fn invocations(api: &ApiState, a: &Attributes<'_>, obj: &Value) -> (Vec<Invocation>, Vec<ApiError>) {
    let (mut bindings, _) = api.store().list(GROUP, BINDINGS, None);
    // The API informer doesn't guarantee ordering between policies or bindings.
    // Use a stable traversal of the stored objects.
    bindings.sort_by_cached_key(|b| (util::s(b, "/spec/policyName").to_owned(), util::name(b)));
    let mut invocations = Vec::new();
    let mut failures = Vec::new();
    let mut invalid_policies = BTreeSet::new();
    for binding in &bindings {
        let name = util::s(binding, "/spec/policyName");
        let Some(policy) = api.get_object(GROUP, POLICIES, "", name) else {
            continue;
        };
        let Some(matched) = matched_resource(api, policy.pointer("/spec/matchConstraints"), a, obj) else {
            continue;
        };
        let fail_open = util::s(&policy, "/spec/failurePolicy") == "Ignore";
        let kind = policy.pointer("/spec/paramKind").filter(|p| p.is_object());
        let rt = kind.and_then(|kind| param_type(api, kind));
        if let Some(kind) = kind.filter(|_| rt.is_none()) {
            if !fail_open && invalid_policies.insert(name) {
                let reason = format!(
                    "failed to configure policy: failed to find resource referenced by paramKind: {}/{}",
                    util::s(kind, "/apiVersion"),
                    util::s(kind, "/kind")
                );
                failures.push(policy_error(name, "", reason, "Forbidden"));
            }
            continue;
        }
        if matched_resource(api, binding.pointer("/spec/matchResources"), a, obj).is_none() {
            continue;
        }
        match select_params(api, a, rt.as_ref(), binding).await {
            Ok(params) => {
                for param in params {
                    let (param_ns, param_name) = param
                        .as_ref()
                        .map(|p| (util::s(p, "/metadata/namespace"), util::s(p, "/metadata/name")))
                        .unwrap_or_default();
                    invocations.push(Invocation {
                        key: InvocationKey(name.into(), util::name(binding), param_ns.into(), param_name.into()),
                        policy: policy.clone(),
                        param,
                        matched: matched.clone(),
                    });
                }
            }
            Err(error) if !fail_open => {
                failures.push(policy_error(
                    name,
                    &util::name(binding),
                    format!("failed to configure binding: {error}"),
                    "Forbidden",
                ));
            }
            Err(_) => {}
        }
    }
    (invocations, failures)
}

fn mutation_type(mutation: &Value) -> Option<(&'static str, cel::AdmissionResult)> {
    match util::s(mutation, "/patchType") {
        "JSONPatch" => Some(("jsonPatch", cel::AdmissionResult::JsonPatch)),
        "ApplyConfiguration" => Some(("applyConfiguration", cel::AdmissionResult::ApplyConfiguration)),
        _ => None,
    }
}

fn value_json(value: &cel::Val, path: Option<&str>) -> Result<Value, String> {
    use cel::Val;
    Ok(match value {
        Val::Object(name, fields) if name == "Object" || name.starts_with("Object.") => {
            if let Some(path) = path
                && name != path
            {
                return Err(format!(
                    "type mismatch: unexpected type name {name:?}, expected {path:?}, which matches field name path from root Object type"
                ));
            }
            let mut obj = Map::new();
            for (field, value) in fields {
                obj.insert(field.clone(), value_json(value, Some(&format!("{name}.{field}")))?);
            }
            Value::Object(obj)
        }
        Val::Map(m) => {
            let mut obj = Map::new();
            for (field, value) in m {
                obj.insert(field.clone(), value_json(value, path)?);
            }
            Value::Object(obj)
        }
        Val::List(items) => Value::Array(items.iter().map(|v| value_json(v, path)).collect::<Result<_, _>>()?),
        Val::Null => Value::Null,
        Val::Bool(v) => json!(v),
        Val::Int(v) => json!(v),
        Val::Uint(v) => json!(v),
        Val::Double(v) if v.is_finite() => json!(v),
        Val::Double(_) | Val::Duration(_) | Val::Timestamp(_) => json!(value.to_string()),
        Val::Bytes(v) => json!(base64::engine::general_purpose::STANDARD.encode(v)),
        Val::Str(v) => json!(v),
        _ => return Err(format!("value of type {} could not marshal to JSON", value.type_name())),
    })
}

fn json_operations(value: &cel::Val) -> Result<Value, String> {
    let cel::Val::List(items) = value else {
        return Err("JSONPatch expression must evaluate to an array".into());
    };
    let mut ops = Vec::with_capacity(items.len());
    for item in items {
        let cel::Val::Object(name, fields) = item else {
            return Err("expected JSONPatch in the patch list".into());
        };
        if name != "JSONPatch" {
            return Err("expected JSONPatch in the patch list".into());
        }
        let mut op = Map::new();
        for field in ["op", "path", "from"] {
            if let Some(value) = fields.get(field) {
                let cel::Val::Str(value) = value else {
                    return Err(format!("JSONPatch.{field} must be a string"));
                };
                if field != "from" || !value.is_empty() {
                    op.insert(field.into(), json!(value));
                }
            } else if field != "from" {
                op.insert(field.into(), json!(""));
            }
        }
        if let Some(value) = fields.get("value") {
            op.insert("value".into(), value_json(value, None)?);
        }
        ops.push(Value::Object(op));
    }
    Ok(Value::Array(ops))
}

enum MutationError {
    Policy(String),
    Request(ApiError),
}

impl From<String> for MutationError {
    fn from(value: String) -> Self {
        Self::Policy(value)
    }
}

fn apply_mutation(
    api: &ApiState,
    a: &Attributes<'_>,
    obj: &Value,
    value: &cel::Val,
    result: cel::AdmissionResult,
) -> Result<Value, MutationError> {
    let schema = api.crd_schema(a.rt);
    let (group, version, kind) = if a.sub == Some("scale") {
        ("autoscaling", "v1", "Scale")
    } else if a.rt.plural == "pods" && a.sub == Some("binding") {
        ("", "v1", "Binding")
    } else if a.operation == "CONNECT" {
        ("", "v1", util::s(obj, "/kind"))
    } else {
        (a.rt.group.as_str(), a.rt.version.as_str(), a.rt.kind.as_str())
    };
    // Applying a CRD's own schema need not initialize the built-in index.
    let builtin = std::cell::LazyCell::new(|| openapi::builtin_schema(group, version, kind));
    let ty = if let Some(schema) = schema.as_deref().filter(|_| a.sub != Some("scale")) {
        managed::Ty::CrdRoot(schema)
    } else {
        builtin.map(managed::Ty::openapi).unwrap_or(managed::Ty::Deduced)
    };
    let request_error = |error: String| {
        MutationError::Request(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "InternalError",
            format!("Internal error occurred: {error}"),
        ))
    };
    let mut patched = if matches!(result, cel::AdmissionResult::ApplyConfiguration) {
        let cel::Val::Object(name, _) = value else {
            return Err("unsupported return type from ApplyConfiguration expression".to_owned().into());
        };
        if name != "Object" {
            return Err(format!("unsupported return type from ApplyConfiguration expression: {name}").into());
        }
        let mut config = value_json(value, Some("Object"))?;
        if a.operation == "CONNECT" && builtin.is_none() {
            return Err(format!("error applying patch: no corresponding type for {kind}").into());
        }
        config["apiVersion"] = obj["apiVersion"].clone();
        config["kind"] = obj["kind"].clone();
        if let managed::Ty::CrdRoot(schema) = ty {
            let unknown = super::super::fields::unknown_by_schema(&config, schema);
            if !unknown.is_empty() {
                let message = unknown
                    .into_iter()
                    .map(|field| format!(".{field}: field not declared in schema"))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!("error applying patch: failed to convert patch object to typed object: {message}").into());
            }
        }
        super::super::quantity_json::normalize_resource(a.rt, a.sub, &mut config);
        managed::merge_admission(obj, &config, ty).map_err(|e| format!("error applying patch: {e}"))?
    } else {
        let ops = json_operations(value)?;
        let encoded = serde_json::to_vec(&ops).map_err(|e| e.to_string())?;
        let patch = JsonPatch::decode(&encoded, a.rt, a.sub).map_err(|e| e.to_string())?;
        let mut patched = obj.clone();
        match patch.apply(&mut patched) {
            Ok(()) => {}
            Err(error) if error.is::<patch::TestFailed>() => return Ok(obj.clone()),
            Err(error) => return Err(format!("JSON Patch: {error}").into()),
        }
        if !patched.is_object() || patched.get("kind") != obj.get("kind") || patched.get("apiVersion") != obj.get("apiVersion") {
            return Err(request_error(
                "JSON Patch must produce an object of the requested kind and version".into(),
            ));
        }
        if builtin.is_some() {
            managed::validate_admission_json(obj, &patched, ty).map_err(request_error)?;
        }
        patched
    };
    if a.operation == "CONNECT" {
        for (field, value) in patched.as_object().into_iter().flatten() {
            let valid = match field.as_str() {
                "stdin" | "stdout" | "stderr" | "tty" => value.is_boolean(),
                "apiVersion" | "kind" | "container" => value.is_string(),
                "command" if kind == "PodExecOptions" => value.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
                _ => false,
            };
            if !valid && !value.is_null() {
                return Err(request_error(format!("invalid {kind} field {field:?}")));
            }
        }
    } else if a.rt.plural == "pods" && a.sub == Some("binding") {
        super::super::server::normalize_binding(&mut patched).map_err(|e| request_error(e.message))?;
    } else if a.sub.is_none() {
        if let Some(schema) = schema {
            super::super::fields::apply_defaults(&mut patched, &schema);
        } else if a.rt.group.is_empty() && a.rt.plural == "pods" {
            resource_defaults::pod_template(&mut patched, "");
        } else if a.rt.group.is_empty() && a.rt.plural == "services" {
            ApiState::default_service_fields(a.rt, &mut patched).map_err(MutationError::Request)?;
        } else if matches!(a.rt.group.as_str(), "apps" | "batch" | "autoscaling")
            || (a.rt.group.is_empty() && matches!(a.rt.plural.as_str(), "secrets" | "replicationcontrollers"))
        {
            api.default_by_kind(a.rt, &mut patched, a.old).map_err(MutationError::Request)?;
        }
    }
    Ok(patched)
}

fn request_env<'a>(
    api: &'a ApiState,
    a: &Attributes<'_>,
    matched: &Attributes<'_>,
    obj: &Value,
    invocation: &Invocation,
    has_params: bool,
) -> cel::Env<'a> {
    let mut env = cel_env(api, a, obj);
    if let Some(cel::Val::Map(request)) = env.vars.get_mut("request") {
        if (a.sub == Some("binding") || a.operation == "CONNECT")
            && let Some(kind) = obj.get("kind").and_then(Value::as_str)
        {
            let kind = cel::Val::from_json(&json!({"group": "", "version": "v1", "kind": kind}));
            request.insert("kind".into(), kind.clone());
            request.insert("requestKind".into(), kind);
        } else {
            request.insert("kind".into(), cel::Val::from_json(&matched.request_kind()));
        }
        request.insert(
            "resource".into(),
            cel::Val::from_json(&json!({
                "group": matched.rt.group, "version": matched.rt.version, "resource": matched.rt.plural
            })),
        );
    }
    env.vars
        .insert("oldObject".into(), matched.old.map(cel::Val::from_json).unwrap_or(cel::Val::Null));
    if has_params {
        env.vars.insert(
            "params".into(),
            invocation.param.as_ref().map(cel::Val::from_json).unwrap_or(cel::Val::Null),
        );
    }
    env
}

pub(super) async fn run(
    api: &ApiState,
    a: &Attributes<'_>,
    obj: &mut Value,
    state: &mut Reinvocation<InvocationKey>,
    reinvoking: bool,
) -> Result<(bool, bool), ApiError> {
    if !eligible(a) || (reinvoking && state.pending.is_empty()) {
        return Ok((false, false));
    }
    let (invocations, mut failures) = invocations(api, a, obj).await;
    let mut changed = false;
    let mut applied = false;
    let ns = a.rt.namespaced.then(|| api.get_object("", "namespaces", "", a.namespace)).flatten();
    for invocation in invocations {
        if reinvoking && !state.pending.contains(&invocation.key) {
            continue;
        }
        let equivalent = invocation.matched.api_version() != a.rt.api_version() && a.sub != Some("scale");
        let mut candidate = if equivalent {
            api.convert_for_admission(&invocation.matched, obj.clone()).await?
        } else {
            obj.clone()
        };
        let old = if equivalent {
            match a.old {
                Some(old) => Some(api.convert_for_admission(&invocation.matched, old.clone()).await?),
                None => None,
            }
        } else {
            None
        };
        let matched = Attributes {
            rt: &invocation.matched,
            old: if equivalent { old.as_ref() } else { a.old },
            ..*a
        };
        let policy = &invocation.policy;
        let patched = {
            let fail_open = util::s(policy, "/spec/failurePolicy") == "Ignore";
            let has_params = policy.pointer("/spec/paramKind").is_some_and(Value::is_object);
            let mut env = request_env(api, a, &matched, &candidate, &invocation, has_params);
            match match_conditions(policy.pointer("/spec/matchConditions"), has_params, &mut env) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    if !fail_open {
                        failures.push(invocation.error(error));
                    }
                    continue;
                }
            }
            env.vars.insert("namespaceObject".into(), namespace_cel_value(ns.as_ref()));
            let declared = policy_variables(policy, has_params, &mut env);
            let declarations = cel::AdmissionEnv {
                params: has_params,
                variables: Some(&declared),
            };
            let mut patched = false;
            for mutation in policy.pointer("/spec/mutations").and_then(Value::as_array).into_iter().flatten() {
                let Some((patch_field, result)) = mutation_type(mutation) else {
                    continue;
                };
                let expression = util::s(mutation, &format!("/{patch_field}/expression"));
                let mut remaining = cel::eval::RUNTIME_BUDGET;
                env.vars.insert("object".into(), cel::Val::from_json(&candidate));
                env.reset_variables();
                let outcome = eval_stored(expression, result, declarations, &mut env, &mut remaining)
                    .map_err(MutationError::Policy)
                    .and_then(|value| apply_mutation(api, &matched, &candidate, &value, result));
                match outcome {
                    Ok(next) => {
                        applied = true;
                        patched |= candidate != next;
                        candidate = next;
                    }
                    Err(MutationError::Policy(error)) if !fail_open => {
                        failures.push(invocation.error(error));
                    }
                    Err(MutationError::Policy(_)) => {}
                    Err(MutationError::Request(error)) => return Err(error),
                }
            }
            patched
        };
        if patched {
            let output = if equivalent {
                api.convert_for_admission(a.rt, candidate).await?
            } else {
                candidate
            };
            if *obj != output {
                *obj = output;
                changed = true;
                state.require_reinvocation();
            }
        }
        if util::s(policy, "/spec/reinvocationPolicy") == "IfNeeded" {
            state.previously_invoked.insert(invocation.key);
        }
    }
    // The upstream dispatcher marks its versioned object dirty after
    // each successful patch, including a patch with no net change.
    if applied {
        state.require_reinvocation();
    }
    let causes = failures.iter().map(|e| json!({"message": e.message})).collect::<Vec<_>>();
    if let Some(first) = failures.into_iter().next() {
        return Err(first.with_details(json!({"name": a.name, "group": a.rt.group, "kind": a.rt.plural, "causes": causes})));
    }
    Ok((changed, applied))
}

pub(in crate::kube) fn validate(kind: &str, obj: &Value, old: Option<&Value>, errors: &mut Vec<String>) {
    use cel::lib::{is_dns1035_label, is_dns1123_subdomain, is_qualified_name};
    let spec = obj.get("spec").unwrap_or(&Value::Null);
    if kind == "MutatingAdmissionPolicyBinding" {
        let policy = util::s(spec, "/policyName");
        if policy.is_empty() {
            errors.push("spec.policyName: Required value".into());
        } else {
            errors.extend(
                is_dns1123_subdomain(policy)
                    .into_iter()
                    .map(|message| format!("spec.policyName: Invalid value: {policy:?}: {message}")),
            );
        }
        if let Some(criteria) = spec.get("matchResources").filter(|v| !v.is_null()) {
            validate_criteria(criteria, "spec.matchResources", false, errors);
        }
        if let Some(param) = spec.get("paramRef").filter(|v| !v.is_null()) {
            let name = util::s(param, "/name");
            let selector = param.get("selector").filter(|v| !v.is_null());
            match (name.is_empty(), selector) {
                (true, None) => errors.push("spec.paramRef: Required value: one of name or selector must be specified".into()),
                (false, Some(_)) => errors.push("spec.paramRef: Forbidden: name and selector are mutually exclusive".into()),
                _ => {}
            }
            if !name.is_empty() && !valid_path_segment(name) {
                errors.push(format!("spec.paramRef.name: Invalid value: {name:?}: must be a valid path segment"));
            }
            if let Some(selector) = selector {
                validate_selector(selector, "spec.paramRef.selector", errors);
            }
            validate_enum(param, "parameterNotFoundAction", "spec.paramRef", &["Allow", "Deny"], errors);
        }
        return;
    }

    validate_enum(spec, "failurePolicy", "spec", &["Fail", "Ignore"], errors);
    validate_enum(spec, "reinvocationPolicy", "spec", &["Never", "IfNeeded"], errors);
    if let Some(criteria) = spec.get("matchConstraints").filter(|v| !v.is_null()) {
        validate_criteria(criteria, "spec.matchConstraints", true, errors);
    } else {
        errors.push("spec.matchConstraints: Required value".into());
    }

    let params = spec.get("paramKind").filter(|v| !v.is_null());
    if let Some(kind) = params {
        let api_version = util::s(kind, "/apiVersion");
        let (group, version) = api_version.split_once('/').unwrap_or(("", api_version));
        if api_version.is_empty() {
            errors.push("spec.paramKind.apiVersion: Required value".into());
        } else if (!group.is_empty() && !is_dns1123_subdomain(group).is_empty()) || !is_dns1035_label(version).is_empty() {
            errors.push(format!(
                "spec.paramKind.apiVersion: Invalid value: {api_version:?}: invalid group/version"
            ));
        }
        let name = util::s(kind, "/kind");
        if name.is_empty() {
            errors.push("spec.paramKind.kind: Required value".into());
        } else if !is_dns1035_label(&name.to_ascii_lowercase()).is_empty() {
            errors.push(format!("spec.paramKind.kind: Invalid value: {name:?}: must be a kind name"));
        }
    }

    let list = |field| spec.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let conditions = list("matchConditions");
    if conditions.len() > 64 {
        errors.push("spec.matchConditions: Too many: must have at most 64 items".into());
    }
    let old = old.and_then(|o| o.get("spec")).unwrap_or(&Value::Null);
    let check_expression = |item: &Value, result, path: &str, declarations: cel::AdmissionEnv<'_>, errors: &mut Vec<String>| {
        let expression = util::s(item, "/expression");
        if expression.trim().is_empty() {
            errors.push(format!("{path}: Required value"));
            return cel::check::Ty::Dyn;
        }
        // The stable mutating policy API is compiled with the pinned
        // upstream environment, which includes the normalized SemVer library.
        match compile_stored(expression.trim(), result, declarations) {
            Ok((_, ty)) => ty,
            Err(error) => {
                errors.push(format!("{path}: Invalid value: {expression:?}: compilation failed: {error}"));
                cel::check::Ty::Dyn
            }
        }
    };
    let mut names = BTreeSet::new();
    for (i, condition) in conditions.iter().enumerate() {
        let path = format!("spec.matchConditions[{i}]");
        let name = util::s(condition, "/name");
        if name.is_empty() {
            errors.push(format!("{path}.name: Required value"));
        } else if !is_qualified_name(name).is_empty() {
            errors.push(format!("{path}.name: Invalid value: {name:?}: must be a qualified name"));
        } else if !names.insert(name) {
            errors.push(format!("{path}.name: Duplicate value: {name:?}"));
        }
        if old.get("matchConditions") != spec.get("matchConditions") || old.get("paramKind") != params {
            check_expression(
                condition,
                cel::AdmissionResult::Bool,
                &format!("{path}.expression"),
                cel::AdmissionEnv {
                    params: params.is_some(),
                    variables: None,
                },
                errors,
            );
        }
    }

    let mut declared = BTreeMap::new();
    for (i, variable) in list("variables").iter().enumerate() {
        let path = format!("spec.variables[{i}]");
        let name = util::s(variable, "/name");
        if name.trim().is_empty() {
            errors.push(format!("{path}.name: Required value"));
        } else if !cel::parse::is_identifier(name) {
            errors.push(format!("{path}.name: Invalid value: {name:?}: must be a valid CEL identifier"));
        }
        let ty = check_expression(
            variable,
            cel::AdmissionResult::Any,
            &format!("{path}.expression"),
            cel::AdmissionEnv {
                params: params.is_some(),
                variables: Some(&declared),
            },
            errors,
        );
        declared.insert(name.into(), ty);
    }

    let mutations = list("mutations");
    if mutations.is_empty() {
        errors.push("spec.mutations: Required value: mutations must contain at least one item".into());
    }
    for (i, mutation) in mutations.iter().enumerate() {
        let path = format!("spec.mutations[{i}]");
        let Some((field, result)) = mutation_type(mutation) else {
            validate_enum(mutation, "patchType", &path, &["ApplyConfiguration", "JSONPatch"], errors);
            continue;
        };
        let unused = if field == "jsonPatch" { "applyConfiguration" } else { "jsonPatch" };
        let patch_type = util::s(mutation, "/patchType");
        if mutation.get(unused).is_some_and(|v| !v.is_null()) {
            errors.push(format!(
                "{path}.{unused}: Invalid value: must not be specified when patchType is {patch_type}"
            ));
        }
        if let Some(patch) = mutation.get(field).filter(|v| !v.is_null()) {
            check_expression(
                patch,
                result,
                &format!("{path}.{field}.expression"),
                cel::AdmissionEnv {
                    params: params.is_some(),
                    variables: Some(&declared),
                },
                errors,
            );
        } else {
            errors.push(format!(
                "{path}.{field}: Required value: must be specified when patchType is {patch_type}"
            ));
        }
    }
}

fn valid_path_segment(value: &str) -> bool {
    !matches!(value, "." | "..") && !value.contains(['/', '%'])
}

fn validate_enum(obj: &Value, field: &str, path: &str, allowed: &[&str], errors: &mut Vec<String>) {
    let value = obj.get(field).and_then(Value::as_str).unwrap_or_default();
    if value.is_empty() {
        errors.push(format!("{path}.{field}: Required value"));
    } else if !allowed.contains(&value) {
        errors.push(format!(
            "{path}.{field}: Unsupported value: {value:?}: supported values: {}",
            allowed.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(", ")
        ));
    }
}

fn validate_criteria(obj: &Value, path: &str, required_rules: bool, errors: &mut Vec<String>) {
    validate_enum(obj, "matchPolicy", path, &["Exact", "Equivalent"], errors);
    for selector in ["namespaceSelector", "objectSelector"] {
        if let Some(value) = obj.get(selector) {
            validate_selector(value, &format!("{path}.{selector}"), errors);
        }
    }
    for field in ["resourceRules", "excludeResourceRules"] {
        let rules = obj.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        if field == "resourceRules" && required_rules && rules.is_empty() {
            errors.push(format!("{path}.{field}: Required value"));
        }
        for (i, rule) in rules.iter().enumerate() {
            let path = format!("{path}.{field}[{i}]");
            for key in ["operations", "apiGroups", "apiVersions", "resources"] {
                let values = strings(rule.get(key));
                if values.is_empty() {
                    errors.push(format!("{path}.{key}: Required value"));
                }
                if key != "resources" && values.len() > 1 && values.contains(&"*") {
                    errors.push(format!(
                        "{path}.{key}: Invalid value: if '*' is present, must not specify other values"
                    ));
                }
            }
            if strings(rule.get("apiVersions")).contains(&"") {
                errors.push(format!("{path}.apiVersions: Required value: each version must be specified"));
            }
            for op in strings(rule.get("operations")) {
                if !matches!(op, "*" | "CREATE" | "UPDATE" | "CONNECT") && (field == "resourceRules" || op != "DELETE") {
                    errors.push(format!("{path}.operations: Unsupported value: {op:?}"));
                }
            }
            if rule.get("scope").is_some_and(|v| !v.is_null()) {
                validate_enum(rule, "scope", &path, &["*", "Cluster", "Namespaced"], errors);
            }
            let mut names = BTreeSet::new();
            for name in strings(rule.get("resourceNames")) {
                if !valid_path_segment(name) {
                    errors.push(format!(
                        "{path}.resourceNames: Invalid value: {name:?}: must be a valid path segment"
                    ));
                } else if !names.insert(name) {
                    errors.push(format!("{path}.resourceNames: Duplicate value: {name:?}"));
                }
            }
            let resources = strings(rule.get("resources"));
            if resources.len() > 1 && resources.contains(&"*/*") {
                errors.push(format!(
                    "{path}.resources: Invalid value: if '*/*' is present, must not specify other resources"
                ));
            }
            for resource in resources.iter().copied() {
                let overlaps = match resource.split_once('/') {
                    None => resource != "*" && resources.contains(&"*"),
                    Some((r, sub)) if r != "*" && sub != "*" => {
                        resources.contains(&format!("{r}/*").as_str()) || resources.contains(&format!("*/{sub}").as_str())
                    }
                    _ => false,
                };
                if overlaps
                    || resource.is_empty()
                    || resource.starts_with('/')
                    || resource.ends_with('/')
                    || resource.matches('/').count() > 1
                {
                    errors.push(format!(
                        "{path}.resources: Invalid value: {resource:?}: invalid or overlapping resource rule"
                    ));
                }
            }
        }
    }
}

fn validate_selector(selector: &Value, path: &str, errors: &mut Vec<String>) {
    use cel::lib::{is_label_value, is_qualified_name};
    if !selector.is_object() {
        errors.push(format!("{path}: Invalid value: expected a label selector"));
        return;
    }
    for (name, value) in selector.get("matchLabels").and_then(Value::as_object).into_iter().flatten() {
        if !is_qualified_name(name).is_empty() || value.as_str().is_none_or(|value| !is_label_value(value).is_empty()) {
            errors.push(format!("{path}.matchLabels: Invalid value: invalid label {name:?}"));
        }
    }
    for (i, requirement) in selector
        .get("matchExpressions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let path = format!("{path}.matchExpressions[{i}]");
        let key = util::s(requirement, "/key");
        if !is_qualified_name(key).is_empty() {
            errors.push(format!("{path}.key: Invalid value: {key:?}: must be a qualified name"));
        }
        let values = strings(requirement.get("values"));
        let operator = util::s(requirement, "/operator");
        let valid = match operator {
            "In" | "NotIn" => !values.is_empty(),
            "Exists" | "DoesNotExist" => values.is_empty(),
            _ => {
                errors.push(format!("{path}.operator: Unsupported value: {operator:?}"));
                continue;
            }
        };
        if !valid || values.iter().any(|value| !is_label_value(value).is_empty()) {
            errors.push(format!("{path}.values: Invalid value for operator {operator:?}"));
        }
    }
}
