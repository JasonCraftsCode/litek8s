//! An opt-in, closed set of workload capabilities. Existing untrusted
//! namespaces retain their original network and authorization semantics.
//! An isolated workload is identified by the cluster and Namespace UIDs,
//! independently of the names clients use in API paths.
use hyper::StatusCode;
use serde_json::{Value, json};

use super::{
    admission,
    controllers::util::{self, s},
    podsecurity,
    rbac::{self, Attributes, Decision, Mode, UserInfo},
    server::{ApiError, ApiState},
    store::ObjectKey,
};

pub(super) const ISOLATED: &str = "isolated";
pub(super) const NODE_READY: &str = "litek8s.dev/namespace-isolation-ready";
const UID: &str = "litek8s.dev/namespace-uid";
const OWNER: &str = "litek8s.dev/isolated-owner";
const IMAGES: &str = "litek8s.dev/allowed-images";
const INPUT: &str = "litek8s.dev/workload-input";

pub(super) fn isolated(ns: &Value) -> bool {
    ns["metadata"]["labels"][podsecurity::ISOLATION] == ISOLATED
}

pub(super) fn owned(obj: &Value) -> bool {
    obj["metadata"]["annotations"][OWNER].is_string()
}

pub(super) fn same_owner(a: &Value, b: &Value) -> bool {
    owned(a) && a["metadata"]["annotations"][OWNER] == b["metadata"]["annotations"][OWNER]
}

fn forbidden(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("namespace isolation: {}", message.into()))
}

fn administrator(user: &UserInfo) -> bool {
    user.is_master() || user.groups.iter().any(|group| group == super::tls::ADMIN_GROUP)
}

fn account(user: &UserInfo) -> Option<(&str, &str)> {
    user.username.strip_prefix("system:serviceaccount:")?.split_once(':')
}

fn workload(group: &str, resource: &str) -> bool {
    matches!((group, resource),
        ("", "pods" | "replicationcontrollers")
        | ("apps", "deployments" | "replicasets" | "daemonsets" | "statefulsets")
        | ("batch", "jobs" | "cronjobs"))
}

/// A RoleBinding in the destination is required even if an older
/// ClusterRoleBinding grants all service accounts unrestricted access.
pub(super) fn decide(api: &ApiState, user: &UserInfo, a: &Attributes) -> Option<Decision> {
    if administrator(user) || !api.store().isolated(None) {
        return None;
    }
    let denied = || Some(Decision { allowed: false, reason: "namespace isolation policy".into() });
    let group = a.api_group.as_str();
    let resource = a.resource.as_str();
    // Namespace writes are cluster-scoped. Even a general namespace
    // editor must not be able to authorize new images or change policy.
    if group.is_empty() && resource == "namespaces" && !matches!(a.verb.as_str(), "get" | "list" | "watch")
        && (a.verb == "deletecollection" || api.store().isolated(Some(&a.name)))
    {
        return denied();
    }
    let target = !a.namespace.is_empty() && api.store().isolated(Some(&a.namespace));
    let source = account(user).filter(|(ns, _)| api.store().isolated(Some(ns)));
    let Some((ns, sa)) = source else {
        // A collection response cannot be filtered without changing list
        // pagination, history and watch semantics. Require a namespace.
        let all = a.namespace.is_empty() && matches!(a.verb.as_str(), "list" | "watch" | "deletecollection")
            && api.registry.find_plural(group, resource).is_some_and(|rt| rt.namespaced);
        return if target || all { denied() } else { None };
    };
    if !a.resource_request {
        return if a.verb == "get" && matches!(a.path.split('/').nth(1), Some("api" | "apis" | "openapi")) {
            None
        } else {
            denied()
        };
    }
    if group == "authorization.k8s.io" && resource == "selfsubjectaccessreviews" && a.verb == "create" {
        return None;
    }
    if a.namespace != ns || !a.subresource.is_empty() || user.uid.is_empty()
        || !api.get_object("", "serviceaccounts", ns, sa)
            .is_some_and(|obj| !util::is_deleting(&obj) && s(&obj, "/metadata/uid") == user.uid)
        || !api.get_object("", "namespaces", "", ns).is_some_and(|obj| !util::is_deleting(&obj))
    {
        return denied();
    }
    let readable = group.is_empty() && matches!(resource, "services" | "configmaps" | "secrets" | "serviceaccounts" | "resourcequotas");
    if !(workload(group, resource) || readable && matches!(a.verb.as_str(), "get" | "list" | "watch"))
        || !matches!(a.verb.as_str(), "get" | "list" | "watch" | "create" | "update" | "patch" | "delete")
    {
        return denied();
    }
    Some(api.rbac.policy(api).authorize_local(user, a))
}

/// Capture the authorized identity rather than just the namespace name.
/// Check live RBAC, including revocation during initial delivery and replay.
pub(super) struct Collection {
    user: UserInfo,
    attrs: Attributes,
    namespace: Option<(String, u64)>,
}

impl Collection {
    pub(super) fn open(api: &ApiState, user: Option<&UserInfo>, attrs: Attributes) -> Result<Option<Self>, ApiError> {
        let Some(user) = user.filter(|u| !u.is_master() && super::node_authz::node_name(u).is_none()) else {
            return Ok(None);
        };
        let namespace = if api.store().isolated(Some(&attrs.namespace)) {
            let key = ObjectKey::new("", "namespaces", "", &attrs.namespace);
            let Some(ns) = api.store().get(&key) else { return Err(forbidden("namespace disappeared")) };
            let floor = api.store().incarnation_floor(&key).ok_or_else(|| forbidden("namespace disappeared"))?;
            Some((util::uid(&ns), floor))
        } else {
            None
        };
        Ok(Some(Self { user: user.clone(), attrs, namespace }))
    }

    pub(super) fn includes_revision(&self, rv: u64) -> bool {
        self.namespace.as_ref().is_none_or(|(_, floor)| rv >= *floor)
    }

    pub(super) fn valid(&self, api: &ApiState) -> bool {
        if let Some((uid, _)) = &self.namespace {
            if !api.get_object("", "namespaces", "", &self.attrs.namespace)
                .is_some_and(|ns| isolated(&ns) && util::uid(&ns) == *uid)
            {
                return false;
            }
        } else if !api.store().isolated(None) {
            return true;
        }
        super::authn::authorization_decision(api, &self.user, &self.attrs).allowed
    }
}

fn identity(api: &ApiState, namespace: &Value) -> Result<String, ApiError> {
    let cluster = api.get_object("", "namespaces", "", "kube-system")
        .filter(|n| !util::is_deleting(n)).map(|n| util::uid(&n)).unwrap_or_default();
    let uid = util::uid(namespace);
    if uid.is_empty() || cluster.is_empty() {
        return Err(forbidden("missing cluster or namespace UID"));
    }
    Ok(format!("{cluster}/{uid}"))
}

/// The negotiation happens on the authenticated agent connection. Even
/// a caller with Node PATCH cannot make an older agent eligible over HTTP.
pub(super) fn protect_node(rt: &super::registry::ResourceType, old: Option<&Value>, obj: &Value) -> Result<(), ApiError> {
    if !rt.group.is_empty() || rt.plural != "nodes" {
        return Ok(());
    }
    let changed = |key: &str| {
        obj["metadata"]["annotations"][key] != old.unwrap_or(&Value::Null)["metadata"]["annotations"][key]
    };
    if changed(super::microvm_shared::NODE_GROUPS) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "shared microVM reservations are reported by the node agent"));
    }
    if changed(NODE_READY) || changed(podsecurity::NODE_GUARD) {
        return Err(forbidden("workload guard capabilities are reported by the node agent"));
    }
    Ok(())
}

fn check_profile(api: &ApiState) -> Result<(), ApiError> {
    if api.authz.mode != Mode::Rbac || api.network_dual_stack()
        || api.node_integrations.network_profile() != super::agent::DEFAULT_NETWORK_PROFILE
        || !api.node_integrations.service_dataplane.is_builtin() || !api.integrations().pod_routes_owner.is_bundled()
    {
        return Err(forbidden("requires enforcing RBAC and the bundled IPv4 network, policy and Service providers"));
    }
    Ok(())
}

/// Check the recovered namespace identities before enabling controllers
/// or accepting agent traffic, including after an HA snapshot catch-up.
pub(super) fn verify_restore(api: &ApiState) -> anyhow::Result<()> {
    if !api.store().isolated(None) {
        return Ok(());
    }
    check_profile(api).map_err(|error| anyhow::anyhow!(error.message))?;
    let mut owners = std::collections::HashMap::new();
    for ns in api.store().list("", "namespaces", None).0.iter().filter(|ns| isolated(ns)) {
        let owner = identity(api, ns).map_err(|error| anyhow::anyhow!(error.message))?;
        anyhow::ensure!(ns["metadata"]["annotations"][OWNER] == owner && ns["metadata"]["labels"][UID] == util::uid(ns),
            "namespace isolation: restored ownership mismatch for {}", util::name(ns));
        owners.insert(util::name(ns), owner);
    }
    // Walk the compact snapshot once across all isolated namespaces. A
    // stale credential, input or grant must never become visible by name.
    for (key, _, bytes) in api.store().export().0 {
        let Some(owner) = owners.get(&key.namespace) else { continue };
        if derived(&key.group, &key.resource) {
            continue;
        }
        let obj: Value = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(obj["metadata"]["annotations"][OWNER].as_str() == Some(owner.as_str()),
            "namespace isolation: restored ownership mismatch for {}/{}/{}", key.namespace, key.resource, key.name);
    }
    Ok(())
}

// These projections have no independent grant or input authority.
fn derived(group: &str, plural: &str) -> bool {
    matches!((group, plural), ("", "events" | "endpoints") | ("events.k8s.io", "events")
        | ("discovery.k8s.io", "endpointslices") | ("apps", "controllerrevisions"))
}

pub(super) fn can_dispatch(api: &ApiState, pod: &Value, supported: bool) -> bool {
    let ns = s(pod, "/metadata/namespace");
    if !owned(pod) && !api.store().isolated(Some(ns)) {
        return true;
    }
    supported && check_profile(api).is_ok() && podsecurity::requires_guard(pod)
        && api.get_object("", "namespaces", "", ns).is_some_and(|namespace| {
            isolated(&namespace) && same_owner(&namespace, pod)
                && identity(api, &namespace).is_ok_and(|owner| namespace["metadata"]["annotations"][OWNER] == owner)
        })
}

pub(super) fn approved_input(pod: &Value, input: Option<&Value>) -> bool {
    !owned(pod) || input.is_some_and(|obj| same_owner(pod, obj)
        && !util::is_deleting(obj) && obj["metadata"]["annotations"][INPUT] == "true")
}

fn check_controls(api: &ApiState) -> Result<(), ApiError> {
    check_profile(api)?;
    let nodes = api.store().list("", "nodes", None).0;
    if nodes.is_empty() {
        return Err(forbidden("no nodes report namespace isolation controls"));
    }
    for node in nodes {
        if !podsecurity::node_has_guard(&node) || node["metadata"]["annotations"][NODE_READY] != "true"
            || util::is_deleting(&node)
        {
            return Err(forbidden(format!("node {} lacks the required workload guard and connection revocation", util::name(&node))));
        }
    }
    Ok(())
}

fn enroll(api: &ApiState, a: &admission::Attributes<'_>, obj: &mut Value) -> Result<(), ApiError> {
    if !isolated(obj) && !a.old.is_some_and(isolated) {
        if !obj["metadata"]["labels"][UID].is_null() {
            return Err(forbidden("namespace UID label is server owned"));
        }
        return Ok(());
    }
    if a.old.is_some() && a.user.is_some_and(|u| !administrator(u)) {
        return Err(forbidden("only a cluster administrator may change an isolated namespace"));
    }
    if !isolated(obj) || a.old.is_some_and(|old| !isolated(old)) {
        return Err(forbidden("isolation is fixed at namespace creation. Drain and migrate into a fresh namespace"));
    }
    if a.old.is_none() {
        if !a.user.is_some_and(administrator) || matches!(a.name, "default" | "kube-system" | "kube-public" | "kube-node-lease") {
            return Err(forbidden("only a cluster administrator may enroll a new application namespace"));
        }
        check_controls(api)?;
        super::server::add_warning("isolated namespace: default deny, local RoleBindings only, no non-operator all-namespace collections. Workloads require a quota and approved images".into());
    }
    if obj.pointer("/metadata/annotations").is_some_and(|v| !v.is_object() && !v.is_null()) {
        return Err(ApiError::bad_request("metadata.annotations must be an object"));
    }
    let owner = identity(api, obj)?;
    if let Some(old) = a.old && old["metadata"]["annotations"][OWNER] != owner {
        return Err(forbidden("cluster or namespace UID mismatch"));
    }
    obj["metadata"]["labels"][UID] = json!(util::uid(obj));
    obj["metadata"]["annotations"][OWNER] = json!(owner);
    Ok(())
}

fn quota(api: &ApiState, ns: &str, group: &str, plural: &str) -> Result<(), ApiError> {
    let count = if group.is_empty() { format!("count/{plural}") } else { format!("count/{plural}.{group}") };
    let quotas = api.store().list("", "resourcequotas", Some(ns)).0;
    let covers = |key: &str| quotas.iter().any(|q| {
        !util::is_deleting(q)
            && q["spec"]["scopes"].as_array().is_none_or(Vec::is_empty)
            && q["spec"]["scopeSelector"]["matchExpressions"].as_array().is_none_or(Vec::is_empty)
            && super::quantity::milli_of(&q["spec"]["hard"][key]).is_some_and(|n| n > 0)
    });
    if !(covers("pods") || covers("count/pods")) || !(covers("requests.cpu") || covers("cpu"))
        || !(covers("requests.memory") || covers("memory")) || !covers("limits.cpu") || !covers("limits.memory")
        || plural != "pods" && !covers(&count)
    {
        return Err(forbidden(format!("requires unscoped Pod, CPU and memory request/limit quotas and an object quota for {plural}")));
    }
    Ok(())
}

fn input(api: &ApiState, ns: &Value, resource: &str, name: &str) -> Result<(), ApiError> {
    if api.get_object("", resource, &util::name(ns), name).is_some_and(|obj| {
        !util::is_deleting(&obj) && same_owner(ns, &obj) && obj["metadata"]["annotations"][INPUT] == "true"
    }) {
        return Ok(());
    }
    Err(forbidden(format!("{resource}/{name} is not an approved local workload input")))
}

fn check_pod(api: &ApiState, ns: &Value, pod: &Value) -> Result<(), ApiError> {
    let spec = &pod["spec"];
    if ["serviceAccountName", "serviceAccount"].iter().any(|key| !matches!(spec[key].as_str(), None | Some("" | "default")))
        || spec["automountServiceAccountToken"] != false || spec["enableServiceLinks"] != false
        || !spec["runtimeClassName"].is_null() || !spec["resourceClaims"].is_null()
        || spec["imagePullSecrets"].as_array().is_some_and(|v| !v.is_empty())
        || spec["hostUsers"] == false || spec["os"]["name"] == "windows"
        || !matches!(spec["schedulerName"].as_str(), None | Some("" | "default-scheduler"))
        || spec["ephemeralContainers"].as_array().is_some_and(|v| !v.is_empty())
    {
        return Err(forbidden("requires the default tokenless ServiceAccount, bundled runtime and scheduler, no pull credentials, devices or ephemeral containers"));
    }
    if let Some(message) = podsecurity::enforcement(Some(ns), true).check(pod) {
        return Err(forbidden(message));
    }
    let approved = ns["metadata"]["annotations"][IMAGES].as_str().unwrap_or_default();
    for field in ["containers", "initContainers"] {
        for c in spec[field].as_array().into_iter().flatten() {
            let image = s(c, "/image");
            if image.is_empty() || !approved.split(',').any(|entry| entry.trim() == image) {
                return Err(forbidden("image is not authorized for pulls and cache reuse in this namespace"));
            }
            for kind in ["requests", "limits"] {
                let resources = &c["resources"][kind];
                if ["cpu", "memory"].iter().any(|key| !super::quantity::milli_of(&resources[*key]).is_some_and(|q| q > 0))
                    || resources.as_object().is_some_and(|m| m.keys().any(|key| !matches!(key.as_str(), "cpu" | "memory" | "ephemeral-storage")))
                {
                    return Err(forbidden("require positive CPU and memory requests and limits. Extended resources are unavailable"));
                }
            }
            for (plural, key, from) in [("secrets", "secretKeyRef", "secretRef"), ("configmaps", "configMapKeyRef", "configMapRef")] {
                for env in c["env"].as_array().into_iter().flatten() {
                    if let Some(reference) = env["valueFrom"].get(key) {
                        input(api, ns, plural, s(reference, "/name"))?;
                    }
                }
                for env in c["envFrom"].as_array().into_iter().flatten() {
                    if let Some(reference) = env.get(from) {
                        input(api, ns, plural, s(reference, "/name"))?;
                    }
                }
            }
        }
    }
    for volume in spec["volumes"].as_array().into_iter().flatten() {
        if !volume.as_object().is_some_and(|map| map.len() == 2 && map.contains_key("name")) {
            return Err(forbidden("volume must contain a single source"));
        }
        if let Some(secret) = volume.get("secret") {
            input(api, ns, "secrets", s(secret, "/secretName"))?;
        } else if let Some(config) = volume.get("configMap") {
            input(api, ns, "configmaps", s(config, "/name"))?;
        } else if !volume["emptyDir"].is_object() && !volume["downwardAPI"].is_object() {
            return Err(forbidden("only emptyDir, downwardAPI and approved local Secrets and ConfigMaps are supported"));
        }
    }
    Ok(())
}

/// Only explicit Pod peers are supported. A peer in another isolated
/// namespace is pinned to its server-managed UID, so name reuse cannot
/// revive a grant. DNS is the only virtual peer.
fn check_network(api: &ApiState, obj: &Value) -> Result<(), ApiError> {
    for (direction, peers) in [("ingress", "from"), ("egress", "to")] {
        for rule in obj["spec"][direction].as_array().into_iter().flatten() {
            let ports = rule["ports"].as_array().filter(|p| !p.is_empty())
                .ok_or_else(|| forbidden("network grants require explicit ports"))?;
            if ports.iter().any(|p| !p["port"].as_u64().is_some_and(|n| (1..=65535).contains(&n)) || p.get("endPort").is_some()) {
                return Err(forbidden("use individual numeric ports"));
            }
            for peer in rule[peers].as_array().filter(|list| !list.is_empty()).ok_or_else(|| forbidden("network grants require peers"))? {
                if peer.get("ipBlock").is_some() || !peer["podSelector"]["matchLabels"].as_object().is_some_and(|m| !m.is_empty()) {
                    return Err(forbidden("network grants require explicit Pod labels"));
                }
                let Some(selector) = peer.get("namespaceSelector") else { continue };
                let labels = &selector["matchLabels"];
                let name = labels["kubernetes.io/metadata.name"].as_str().unwrap_or_default();
                if name == "kube-system" && direction == "egress" && peer["podSelector"]["matchLabels"]["k8s-app"] == "kube-dns"
                    && ports.iter().all(|p| p["port"] == 53 && matches!(s(p, "/protocol"), "" | "UDP" | "TCP"))
                {
                    continue;
                }
                if !api.get_object("", "namespaces", "", name).is_some_and(|ns| {
                    isolated(&ns) && !util::is_deleting(&ns) && labels[UID] == util::uid(&ns)
                }) {
                    return Err(forbidden("cross-namespace peers require the live isolated namespace name and UID"));
                }
            }
        }
    }
    Ok(())
}

/// Invoked after mutating policies and webhooks on the common HTTP and
/// internal path. Status and deletion must still work while draining.
pub(super) fn admit(api: &ApiState, a: &admission::Attributes<'_>, obj: &mut Value) -> Result<(), ApiError> {
    let (group, plural) = (a.rt.group.as_str(), a.rt.plural.as_str());
    if group.is_empty() && plural == "namespaces" {
        return enroll(api, a, obj);
    }
    if !a.rt.namespaced || a.sub == Some("status") {
        return Ok(());
    }
    if !api.store().isolated(Some(a.namespace)) {
        if owned(obj) && !a.old.is_some_and(owned) {
            return Err(forbidden("ownership annotation is server owned"));
        }
        return Ok(());
    }
    let ns = api.get_object("", "namespaces", "", a.namespace).ok_or_else(|| forbidden("namespace disappeared"))?;
    if obj.pointer("/metadata/annotations").is_some_and(|v| !v.is_object() && !v.is_null()) {
        return Err(ApiError::bad_request("metadata.annotations must be an object"));
    }
    let owner = identity(api, &ns)?;
    if !isolated(&ns) || ns["metadata"]["annotations"][OWNER] != owner {
        return Err(forbidden("namespace ownership changed"));
    }
    if util::is_deleting(obj) && a.old.is_some_and(util::is_deleting) && a.old.is_some_and(|old| old["spec"] == obj["spec"]) {
        return Ok(());
    }
    if workload(group, plural) {
        check_controls(api)?;
        quota(api, a.namespace, group, plural)?;
        if util::is_deleting(&ns) || ns["metadata"]["annotations"]["litek8s.dev/pause-admission"] == "true" {
            return Err(forbidden("workload admission is paused"));
        }
        if plural == "pods" {
            if a.old.is_none() && !s(obj, "/spec/nodeName").is_empty() && !a.user.is_some_and(administrator) {
                return Err(forbidden("only an operator can assign a node directly"));
            }
            podsecurity::harden(obj, Some(&ns));
            check_pod(api, &ns, obj)?;
        } else {
            if obj["spec"]["volumeClaimTemplates"].as_array().is_some_and(|claims| !claims.is_empty()) {
                return Err(forbidden("persistent storage is unsupported"));
            }
            let path = if plural == "cronjobs" { "/spec/jobTemplate/spec/template" } else { "/spec/template" };
            let mut template = obj.pointer(path).cloned().ok_or_else(|| forbidden("missing Pod template"))?;
            if !s(&template, "/spec/nodeName").is_empty() {
                return Err(forbidden("controllers must use the scheduler"));
            }
            podsecurity::harden(&mut template, Some(&ns));
            podsecurity::default_resources(&mut template);
            check_pod(api, &ns, &template)?;
        }
    } else {
        match (group, plural) {
            ("networking.k8s.io", "networkpolicies") => check_network(api, obj)?,
            ("", "services") if matches!(s(obj, "/spec/type"), "" | "ClusterIP")
                && obj["spec"]["selector"].as_object().is_some_and(|m| !m.is_empty())
                && obj["spec"]["externalIPs"].as_array().is_none_or(Vec::is_empty) => {}
            ("", "secrets") if matches!(s(obj, "/type"), "" | "Opaque") => {}
            ("", "configmaps" | "serviceaccounts" | "resourcequotas" | "limitranges")
            | (rbac::GROUP, "roles" | "rolebindings") => {}
            _ if derived(group, plural) => return Ok(()),
            _ => return Err(forbidden(format!("{plural} is unsupported in isolated namespaces"))),
        }
    }
    if a.old.is_some_and(|old| !same_owner(old, &ns)) {
        return Err(forbidden("object belongs to a different cluster or namespace"));
    }
    obj["metadata"]["annotations"][OWNER] = json!(owner);
    Ok(())
}

pub(super) fn assignment(api: &ApiState, ns: &str, pod: &Value) -> Result<(), ApiError> {
    if !api.store().isolated(Some(ns)) {
        return Ok(());
    }
    let namespace = api.get_object("", "namespaces", "", ns).ok_or_else(|| forbidden("namespace disappeared"))?;
    if !same_owner(pod, &namespace) || namespace["metadata"]["annotations"][OWNER] != identity(api, &namespace)?
        || util::is_deleting(&namespace) || namespace["metadata"]["annotations"]["litek8s.dev/pause-admission"] == "true"
    {
        return Err(forbidden("workload placement is paused or namespace ownership changed"));
    }
    check_controls(api)?;
    quota(api, ns, "", "pods")?;
    check_pod(api, &namespace, pod)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn namespace(name: &str, uid: &str, cluster: &str) -> Value {
        json!({"metadata":{"name":name,"uid":uid,
            "labels":{(podsecurity::ISOLATION):ISOLATED,(UID):uid},
            "annotations":{(OWNER):format!("{cluster}/{uid}"),(IMAGES):"approved:v1"}}})
    }

    #[test]
    fn isolated_controller_writes_and_restore_keep_the_same_boundary() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.set_authorization_mode(Mode::Rbac);
        let cluster = util::uid(&api.get_object("", "namespaces", "", "kube-system").unwrap());
        let key = ObjectKey::new("", "namespaces", "", "app");
        let ns = namespace("app", "first", &cluster);
        api.store().create(key.clone(), ns.clone()).unwrap();
        api.store().create(ObjectKey::new("", "nodes", "", "worker"), json!({
            "metadata":{"name":"worker","annotations":{(podsecurity::NODE_GUARD):"true",(NODE_READY):"true"}}
        })).unwrap();
        api.create_object("", "resourcequotas", Some("app"), json!({"metadata":{"name":"budget"},"spec":{"hard":{
            "pods":"3","requests.cpu":"2","requests.memory":"1Gi","limits.cpu":"3","limits.memory":"2Gi","count/deployments.apps":"1"}}})).unwrap();
        let mut pod = json!({"metadata":{"name":"app"},"spec":{"containers":[{"name":"app","image":"approved:v1"}],
            "volumes":[{"name":"input","secret":{"secretName":"sentinel"}}]}});
        let create = |p: &Value| api.create_object("", "pods", Some("app"), p.clone());
        assert!(create(&pod).unwrap_err().message.contains("approved local"));
        api.create_object("", "secrets", Some("app"), json!({"metadata":{"name":"sentinel","annotations":{(INPUT):"true"}}})).unwrap();
        let stored = create(&pod).unwrap();
        assert!(same_owner(&stored, &ns) && podsecurity::requires_guard(&stored));
        pod["spec"]["containers"][0]["image"] = json!("private:cached");
        let deployment = json!({"metadata":{"name":"app"},"spec":{
            "selector":{"matchLabels":{"app":"app"}},"template":{"metadata":{"labels":{"app":"app"}},"spec":pod["spec"]}}});
        assert!(api.create_object("apps", "deployments", Some("app"), deployment).unwrap_err().message.contains("cache reuse"));
        let (objects, rv) = api.store().export();
        let restored = objects.into_iter().map(|(k, _, bytes)| (k, serde_json::from_slice(&bytes).unwrap())).collect();
        api.store().restore(restored, rv);
        assert!(api.store().isolated(Some("app")));
        verify_restore(&api).unwrap();
        assignment(&api, "app", &stored).unwrap();
        assert!(can_dispatch(&api, &stored, true));
        assert!(!can_dispatch(&api, &stored, false));
        api.set_authorization_mode(Mode::AlwaysAllow);
        assert!(verify_restore(&api).is_err() && !can_dispatch(&api, &stored, true));
        api.set_authorization_mode(Mode::Rbac);
        api.node_integrations.policy_provider = super::super::agent::PolicyProvider::External;
        assert!(verify_restore(&api).is_err() && !can_dispatch(&api, &stored, true));
        // Loss of a required control must release the previous nomination
        // before the next scheduling cycle can preempt another workload.
        let mut nominated = api.get_object("", "pods", "app", "app").unwrap();
        nominated["status"]["nominatedNodeName"] = json!("worker");
        api.update_status("", "pods", nominated).unwrap();
        use crate::kube::controllers::scheduler;
        assert!(matches!(scheduler::schedule(&api, "app", "app").unwrap(), scheduler::Outcome::Unschedulable));
        let pending = api.get_object("", "pods", "app", "app").unwrap();
        assert!(s(&pending, "/status/nominatedNodeName").is_empty());
        assert!(s(util::condition(&pending, "PodScheduled").unwrap(), "/message").contains("namespace isolation"));
        api.node_integrations.policy_provider = super::super::agent::PolicyProvider::Builtin;
        api.store().update(key.clone(), namespace("app", "second", &cluster), None).unwrap();
        assert!(verify_restore(&api).unwrap_err().to_string().contains("restored ownership mismatch for app/"));
        assert!(assignment(&api, "app", &stored).is_err());
        api.store().delete(&key, None).unwrap();
        assert!(!api.store().isolated(None));
    }

    #[test]
    fn isolated_namespace_policy_requires_admin_even_for_cluster_scoped_edits() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let key = ObjectKey::new("", "namespaces", "", "app");
        api.store().create(key, namespace("app", "uid", "cluster")).unwrap();
        let editor = UserInfo { username: "editor".into(), ..Default::default() };
        let admin = UserInfo { groups: vec![super::super::tls::ADMIN_GROUP.into()], ..editor.clone() };
        for verb in ["patch", "update", "delete", "deletecollection"] {
            let name = if verb == "deletecollection" { "" } else { "app" };
            let attrs = Attributes::resource(verb, "", "namespaces", "", name);
            assert!(!decide(&api, &editor, &attrs).unwrap().allowed);
            assert!(decide(&api, &admin, &attrs).is_none());
        }
        let ordinary = Attributes::resource("update", "", "namespaces", "", "ordinary");
        assert!(decide(&api, &editor, &ordinary).is_none());
    }

    #[test]
    fn isolated_network_grants_require_current_namespace_uids() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let left = namespace("left", "one", "cluster");
        let right = namespace("right", "two", "cluster");
        let key = ObjectKey::new("", "namespaces", "", "right");
        api.store().create(key.clone(), right.clone()).unwrap();
        let pod = |name: &str, ip: &str, owner: &str| json!({
            "metadata":{"name":"app","namespace":name,"labels":{"app":"same"},"annotations":{(OWNER):owner}},
            "status":{"podIP":ip,"phase":"Running"}});
        let pods = [pod("left", "10.42.0.3", "cluster/one"), pod("right", "10.42.1.4", "cluster/two")];
        let grant = json!({"metadata":{"namespace":"left","annotations":{(OWNER):"cluster/one"}},"spec":{
            "podSelector":{},"policyTypes":["Egress"],"egress":[{"ports":[{"port":8080}],"to":[{
                "namespaceSelector":{"matchLabels":{"kubernetes.io/metadata.name":"right",(UID):"two"}},
                "podSelector":{"matchLabels":{"app":"same"}}}]}]}});
        let rules = |other: Value, grants| super::super::netpol::Snapshot::new(grants, vec![left.clone(), other], &pods)
            .rules_for(&pods[0]).unwrap();
        let closed = rules(right.clone(), vec![]);
        assert!(closed.ingress.as_ref().unwrap().is_empty() && closed.egress.as_ref().unwrap().is_empty());
        assert!(closed.guard.as_ref().unwrap().recheck);
        check_network(&api, &grant).unwrap();
        let opened = rules(right.clone(), vec![grant.clone()]);
        assert_eq!(opened.egress.unwrap()[0].peers.as_ref().unwrap(), &["10.42.1.4/32"]);
        assert_eq!(rules(right, vec![]), closed);
        let new = namespace("right", "replacement", "cluster");
        api.store().update(key, new.clone(), None).unwrap();
        assert!(check_network(&api, &grant).is_err());
        assert_eq!(rules(new, vec![grant]), closed);
    }
}
