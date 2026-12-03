//! Garbage collection through ownerReferences (background propagation).
//!
//! When an object is deleted, every object that listed it as an owner loses
//! that reference; one left with no live owner is deleted in turn, which
//! cascades down (Deployment → ReplicaSet → Pod).

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use super::util;
use crate::kube::server::ApiState;
use crate::kube::store::{ObjectKey, resource_version};

/// The cluster scope and every namespace.
fn all_namespaces(api: &ApiState) -> HashSet<String> {
    let mut namespaces: HashSet<String> = api.store().keys_of_resource("", "namespaces").into_iter().map(|k| k.name).collect();
    namespaces.insert(String::new());
    namespaces
}

/// Process a batch of deletions, keyed by the namespace they happened in.
pub(crate) fn collect(api: &ApiState, deleted: &BTreeMap<String, HashSet<String>>) {
    let all_deleted: HashSet<&str> = deleted.values().flatten().map(String::as_str).collect();
    // A cluster-scoped owner went away: dependents may live anywhere.
    let namespaces = if deleted.contains_key("") { all_namespaces(api) } else { deleted.keys().cloned().collect() };
    sweep(api, &namespaces, |uid| !all_deleted.contains(uid));
}

/// Startup and resync, in one pass over the objects' metadata: delete
/// objects whose owners no longer exist at all, and return the ones waiting
/// for foreground or orphan finalization (namespace, `group|resource|name`).
pub(crate) fn resync_scan(api: &ApiState) -> Vec<(String, String)> {
    let infos = api.store().owner_infos(&all_namespaces(api));
    let live: HashSet<&str> = infos.iter().map(|(_, i)| i.uid.as_str()).collect();
    let mut pending = Vec::new();
    for (key, info) in &infos {
        if info.deleting && info.finalizers.iter().any(|f| f == FOREGROUND || f == ORPHAN) {
            pending.push((key.namespace.clone(), format!("{}|{}|{}", key.group, key.resource, key.name)));
        }
        if !info.owners.is_empty() && info.owners.iter().all(|u| !live.contains(u.as_str())) {
            delete_key(api, key);
        }
    }
    pending
}

/// Look at every object in `namespaces` that has owners; `alive(uid)` says
/// whether an owner still counts. Only the objects it changes are read whole.
fn sweep(api: &ApiState, namespaces: &HashSet<String>, alive: impl Fn(&str) -> bool) {
    for (key, info) in api.store().owner_infos(namespaces) {
        if info.owners.is_empty() || info.owners.iter().all(|u| alive(u)) {
            continue;
        }
        if info.owners.iter().any(|u| alive(u)) {
            // Some owners remain: drop only the dangling references.
            let Some(mut obj) = api.store().get(&key) else { continue };
            if let Some(refs) = obj.pointer_mut("/metadata/ownerReferences").and_then(Value::as_array_mut) {
                refs.retain(|r| r.get("uid").and_then(Value::as_str).is_some_and(&alive));
            }
            let rv = resource_version(&obj);
            let _ = api.store().update(key, obj, rv);
            continue;
        }
        delete_key(api, &key);
    }
}

fn delete_key(api: &ApiState, key: &ObjectKey) {
    let _ = api.delete_named(&key.group, &key.resource, &key.namespace, &key.name);
}

const FOREGROUND: &str = "foregroundDeletion";
const ORPHAN: &str = "orphan";

/// Foreground deletion of the object `group|resource|name` in `ns`: delete
/// its dependents (dropping only our reference from those with another live
/// owner), then let it go by removing the `foregroundDeletion` finalizer once
/// no blocking dependent is left.
pub(crate) fn foreground(api: &ApiState, ns: &str, encoded: &str) -> Result<super::Requeue, crate::kube::server::ApiError> {
    let mut parts = encoded.splitn(3, '|');
    let (group, resource, name) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let Some(owner) = api.get_object(group, resource, ns, name) else { return Ok(None) };
    let finalizers: Vec<String> = owner
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .map(|f| f.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if !util::is_deleting(&owner) {
        return Ok(None);
    }
    let uid = util::uid(&owner);
    // Orphan: dependents (also ones created meanwhile) just lose the
    // reference, then the owner goes.
    if finalizers.iter().any(|f| f == ORPHAN) {
        let mut namespaces = vec![ns.to_string()];
        if ns.is_empty() {
            namespaces.extend(api.store().keys_of_resource("", "namespaces").into_iter().map(|k| k.name));
        }
        for dns in &namespaces {
            for (key, mut obj) in api.store().objects_in_namespace(dns) {
                let Some(refs) = obj.pointer_mut("/metadata/ownerReferences").and_then(Value::as_array_mut) else { continue };
                let before = refs.len();
                refs.retain(|r| r.get("uid").and_then(Value::as_str) != Some(uid.as_str()));
                if refs.len() != before {
                    let rv = resource_version(&obj);
                    let _ = api.store().update(key, obj, rv);
                }
            }
        }
        let mut done = owner.clone();
        if let Some(f) = done.pointer_mut("/metadata/finalizers").and_then(Value::as_array_mut) {
            f.retain(|x| x.as_str() != Some(ORPHAN));
        }
        return match api.update_object(group, resource, done) {
            Ok(_) => Ok(None),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e),
        };
    }
    if !finalizers.iter().any(|f| f == FOREGROUND) {
        return Ok(None);
    }
    let mut namespaces = vec![ns.to_string()];
    if ns.is_empty() {
        namespaces.extend(api.store().keys_of_resource("", "namespaces").into_iter().map(|k| k.name));
    }
    let mut blocking = 0;
    for dns in &namespaces {
        for (key, obj) in api.store().objects_in_namespace(dns) {
            let refs: Vec<Value> = obj.pointer("/metadata/ownerReferences").and_then(Value::as_array).cloned().unwrap_or_default();
            let Some(ours) = refs.iter().find(|r| r.get("uid").and_then(Value::as_str) == Some(uid.as_str())) else { continue };
            let blocks = ours.get("blockOwnerDeletion").and_then(Value::as_bool) == Some(true);
            let other_live = refs.iter().any(|r| {
                let other = r.get("uid").and_then(Value::as_str).unwrap_or_default();
                other != uid && owner_alive(api, dns, r)
            });
            if other_live {
                let mut obj = obj.clone();
                if let Some(refs) = obj.pointer_mut("/metadata/ownerReferences").and_then(Value::as_array_mut) {
                    refs.retain(|r| r.get("uid").and_then(Value::as_str) != Some(uid.as_str()));
                }
                let rv = resource_version(&obj);
                let _ = api.store().update(key, obj, rv);
                continue;
            }
            if blocks {
                blocking += 1;
            }
            if !util::is_deleting(&obj) {
                delete_key(api, &key);
            }
        }
    }
    if blocking > 0 {
        return Ok(Some(std::time::Duration::from_millis(500)));
    }
    let result = if crate::kube::events::other_group(group, resource).is_some() {
        api.remove_event_finalizer(group, &owner, FOREGROUND)
    } else {
        let mut done = owner;
        if let Some(f) = done.pointer_mut("/metadata/finalizers").and_then(Value::as_array_mut) {
            f.retain(|x| x.as_str() != Some(FOREGROUND));
        }
        api.update_object(group, resource, done)
    };
    match result {
        Ok(_) => Ok(None),
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether the owner an ownerReference names exists and is not being deleted.
fn owner_alive(api: &ApiState, ns: &str, r: &Value) -> bool {
    let api_version = r.get("apiVersion").and_then(Value::as_str).unwrap_or_default();
    let group = api_version.rsplit_once('/').map(|(g, _)| g).unwrap_or("");
    let kind = r.get("kind").and_then(Value::as_str).unwrap_or_default();
    let Some(rt) = api.resource_for_kind(group, kind) else { return false };
    let ons = if rt.namespaced { ns } else { "" };
    let name = r.get("name").and_then(Value::as_str).unwrap_or_default();
    api.get_object(&rt.group, &rt.plural, ons, name)
        .is_some_and(|o| util::uid(&o) == r.get("uid").and_then(Value::as_str).unwrap_or_default() && !util::is_deleting(&o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_foreground_reconcile_preserves_equal_revision_core_authority() -> anyhow::Result<()> {
        for core_has_foreground in [true, false] {
            let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
            let core = ObjectKey::new("", "events", "default", "held");
            let alternate = ObjectKey::new("events.k8s.io", "events", "default", "held");
            let rv = api.store().current_rv() + 1;
            let mut core_event = json!({
                "apiVersion":"v1", "kind":"Event", "message":"authoritative",
                "metadata":{"name":"held", "namespace":"default", "uid":"held-uid",
                    "labels":{"payload":"core"}, "finalizers":["example.dev/hold"],
                    "deletionTimestamp":"2026-01-01T00:00:00Z"}
            });
            if core_has_foreground {
                core_event["metadata"]["finalizers"].as_array_mut().unwrap().push(json!(FOREGROUND));
            }
            let alternate_event = json!({
                "apiVersion":"events.k8s.io/v1", "kind":"Event", "note":"stale",
                "metadata":{"name":"held", "namespace":"default", "uid":"held-uid",
                    "labels":{"payload":"alternate"}, "finalizers":[FOREGROUND],
                    "deletionTimestamp":"2026-01-01T00:00:00Z"}
            });
            api.store().apply_external(vec![
                (core.clone(), Some(core_event), rv),
                (alternate.clone(), Some(alternate_event), rv),
            ]);

            assert_eq!(foreground(&api, "default", "events.k8s.io|events|held")?, None);
            for (key, message) in [(&core, "message"), (&alternate, "note")] {
                let held = api.store().get(key).unwrap();
                assert_eq!(held[message], "authoritative");
                assert_eq!(held["metadata"]["labels"], json!({"payload":"core"}));
                assert_eq!(held["metadata"]["finalizers"], json!(["example.dev/hold"]));
                assert!(util::is_deleting(&held));
            }
        }
        Ok(())
    }
}
