//! Kubernetes HTTP permissions that depend on a Node and its assignments.

use serde_json::{Value, json};

use super::{
    authn::{NODES, forbidden},
    controllers::util::{self, s},
    join,
    rbac::{Attributes, Decision, UserInfo},
    registry::ResourceType,
    server::{ApiError, ApiState},
    store::{ObjectKey, RevisionGuard},
};

const LEASE_NAMESPACE: &str = "kube-node-lease";

pub(super) fn node_name(user: &UserInfo) -> Option<&str> {
    let name = user.username.strip_prefix("system:node:")?;
    (!name.is_empty() && user.groups.iter().any(|group| group == NODES)).then_some(name)
}

pub(super) fn decide(api: &ApiState, user: &UserInfo, attrs: &Attributes) -> Option<Decision> {
    let node = node_name(user)?;
    if !attrs.resource_request || user.is_master() {
        return None;
    }
    let group = attrs.api_group.as_str();
    let resource = attrs.resource.as_str();
    let verb = attrs.verb.as_str();
    let sub = attrs.subresource.as_str();
    let exists = if user.node_password.is_some() {
        if !credential_current(api, user) {
            return Some(Decision { allowed: false, reason: "Node credential is no longer active".into() });
        }
        true
    } else {
        api.get_object("", "nodes", "", node).is_some_and(|node| !util::is_deleting(&node))
    };
    let owned_pod = || api.get_object("", "pods", &attrs.namespace, &attrs.name)
        .is_some_and(|pod| s(&pod, "/spec/nodeName") == node);
    let allowed = match (group, resource, sub, verb) {
        ("", "nodes", "" | "status", "get") => exists && attrs.name == node,
        ("", "nodes", "", "list" | "watch") => exists && attrs.name == node,
        ("", "nodes", "" | "status", "patch" | "update") => exists && attrs.name == node,
        ("", "pods", "" | "status", "get") => exists && owned_pod(),
        ("", "pods", "", "list" | "watch") => exists && attrs.pod_node.as_deref() == Some(node),
        ("", "pods", "status", "update" | "patch") => exists && owned_pod(),
        ("", "secrets" | "configmaps" | "serviceaccounts" | "persistentvolumeclaims" | "persistentvolumes", "", "get")
        | ("node.k8s.io", "runtimeclasses", "", "get") => {
            exists && super::agent::hub::referenced_object(api, node, resource, &attrs.namespace, &attrs.name)
        }
        ("coordination.k8s.io", "leases", "", "get" | "create" | "update" | "patch" | "delete") => {
            exists && attrs.namespace == LEASE_NAMESPACE && (verb == "create" || attrs.name == node)
        }
        ("authentication.k8s.io", "tokenreviews", "", "create")
        | ("authorization.k8s.io", "subjectaccessreviews" | "localsubjectaccessreviews", "", "create") => exists,
        ("", "serviceaccounts", "token", "create") => exists
            && super::agent::hub::referenced_object(api, node, resource, &attrs.namespace, &attrs.name),
        _ => false,
    };
    allowed.then(|| Decision { allowed: true, reason: "Node authorizer: assigned object".into() })
}

pub(super) fn credential_current(api: &ApiState, user: &UserInfo) -> bool {
    let Some((uid, rv)) = &user.node_password else { return true };
    let Some(name) = node_name(user) else { return false };
    let guard = RevisionGuard { key: join::worker_credential_key(name), rv: *rv };
    api.store().get_guarded(&ObjectKey::new("", "nodes", "", name), &guard)
        .is_some_and(|node| !util::is_deleting(&node) && s(&node, "/metadata/uid") == uid)
}

/// Keep a scoped watch tied to the Node incarnation and, for worker
/// passwords, the exact credential it authenticated with.
pub(super) struct WatchGuard {
    key: ObjectKey,
    uid: String,
    floor: u64,
    credential: Option<RevisionGuard>,
}

impl WatchGuard {
    pub(super) fn open(api: &ApiState, node: &str, proof: Option<&(String, u64)>) -> Result<Self, ApiError> {
        let key = ObjectKey::new("", "nodes", "", node);
        let inactive = || ApiError::new(hyper::StatusCode::FORBIDDEN, "Forbidden", "the Node is no longer active");
        let object = api.store().get(&key).filter(|node| !util::is_deleting(node)).ok_or_else(inactive)?;
        let uid = util::uid(&object);
        let credential = if let Some((authenticated, rev)) = proof {
            if *authenticated != uid {
                return Err(inactive());
            }
            Some(RevisionGuard { key: join::worker_credential_key(node), rv: *rev })
        } else {
            None
        };
        let floor = api.store().incarnation_floor(&key).ok_or_else(inactive)?;
        let floor = credential.as_ref().map_or(floor, |guard| guard.rv.max(floor));
        let guard = Self { key, uid, floor, credential };
        guard.valid(api).then_some(guard).ok_or_else(inactive)
    }

    pub(super) fn includes_revision(&self, revision: u64) -> bool {
        revision >= self.floor
    }

    pub(super) fn owns_pod(&self, pod: &Value) -> bool {
        s(pod, "/spec/nodeName") == self.key.name
    }

    pub(super) fn valid(&self, api: &ApiState) -> bool {
        let same_node = |node: &Value| !util::is_deleting(node) && s(node, "/metadata/uid") == self.uid;
        if let Some(guard) = &self.credential {
            return api.store().get_guarded(&self.key, guard).as_ref().is_some_and(same_node);
        }
        api.store().get(&self.key).as_ref().is_some_and(same_node)
    }
}

/// Collection creates have no name in request information. Check the lease
/// name after admission, including when server-side apply creates a lease.
pub(super) fn restrict_lease(
    user: Option<&UserInfo>, rt: &ResourceType, verb: &str, namespace: &str, name: &str,
) -> Result<(), ApiError> {
    if rt.group != "coordination.k8s.io" || rt.plural != "leases" {
        return Ok(());
    }
    if let Some(user) = user.filter(|user| !user.is_master())
        && let Some(node) = node_name(user)
        && (namespace != LEASE_NAMESPACE || name != node)
    {
        return Err(forbidden(user, &Attributes::resource(verb, &rt.group, &rt.plural, namespace, name)));
    }
    Ok(())
}

pub(super) fn restrict_update(
    user: Option<&UserInfo>,
    rt: &ResourceType,
    old: &Value,
    new: &mut Value,
    subresource: Option<&str>,
) -> Result<(), ApiError> {
    let Some(user) = user.filter(|user| !user.is_master()) else { return Ok(()) };
    let Some(node) = node_name(user) else { return Ok(()) };
    let name = util::name(old);
    let reject = || forbidden(user, &Attributes::resource("update", &rt.group, &rt.plural, s(old, "/metadata/namespace"), &name));
    match (rt.group.as_str(), rt.plural.as_str(), subresource) {
        ("", "nodes", Some("status")) if name == node => {
            if old.get("spec") != new.get("spec") || old["metadata"]["labels"] != new["metadata"]["labels"]
                || old["metadata"]["annotations"] != new["metadata"]["annotations"] {
                return Err(reject());
            }
        }
        ("", "nodes", None) if name == node => {
            if old.get("spec") != new.get("spec")
                || ["uid", "ownerReferences", "finalizers", "annotations"]
                    .iter().any(|field| old["metadata"][field] != new["metadata"][field])
            {
                return Err(reject());
            }
            for key in [old, &*new].into_iter().flat_map(|object| {
                object.pointer("/metadata/labels").and_then(Value::as_object).into_iter().flat_map(|labels| labels.keys())
            }) {
                if old["metadata"]["labels"][key] != new["metadata"]["labels"][key] && !matches!(key.as_str(),
                    "kubernetes.io/os" | "kubernetes.io/arch" | "beta.kubernetes.io/os" | "beta.kubernetes.io/arch")
                {
                    return Err(reject());
                }
            }
        }
        ("", "pods", Some("status")) if s(old, "/spec/nodeName") == node => {
            if old.get("spec") != new.get("spec")
                || ["uid", "labels", "annotations", "ownerReferences", "finalizers"]
                    .iter().any(|field| old["metadata"][field] != new["metadata"][field])
                || !new["status"].is_object()
            {
                return Err(reject());
            }
            let mut conditions: Vec<Value> = util::conditions_of(new).into_iter()
                .filter(|condition| !control_plane_condition(condition)).collect();
            conditions.extend(util::conditions_of(old).into_iter().filter(control_plane_condition));
            new["status"]["conditions"] = json!(conditions);
            if let Some(claims) = old.pointer("/status/resourceClaimStatuses") {
                new["status"]["resourceClaimStatuses"] = claims.clone();
            } else if let Some(status) = new["status"].as_object_mut() {
                status.remove("resourceClaimStatuses");
            }
        }
        ("", "nodes" | "pods", _) => return Err(reject()),
        _ => {}
    }
    Ok(())
}

fn control_plane_condition(condition: &Value) -> bool {
    matches!(s(condition, "/type"), "PodScheduled" | "DisruptionTarget")
}
