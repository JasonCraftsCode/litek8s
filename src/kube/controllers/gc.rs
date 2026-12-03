//! Garbage collection through ownerReferences (background propagation).
//!
//! When an object is deleted, every object that listed it as an owner loses
//! that reference; one left with no live owner is deleted in turn, which
//! cascades down (Deployment → ReplicaSet → Pod).

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use super::util;
use crate::kube::server::{ApiState, EventGcOwner};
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
    let key = ObjectKey::new(group, resource, ns, name);
    let observed = if let Some(peer) = crate::kube::events::peer(&key) {
        let Some(owner) = api.event_gc_owner(key.clone(), peer)? else { return Ok(None) };
        PropagationOwner::Event(Box::new(owner))
    } else {
        let Some(owner) = api.store().get(&key) else { return Ok(None) };
        PropagationOwner::Ordinary(owner)
    };
    let owner = match &observed {
        PropagationOwner::Event(event) => &event.object,
        PropagationOwner::Ordinary(object) => object,
    };
    let finalizers: Vec<String> = owner
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .map(|f| f.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if !util::is_deleting(owner) {
        return Ok(None);
    }
    let uid = util::uid(owner);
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
                    if api.store().update(key, obj, rv).is_err() {
                        // Retry before the finalizer is cleared and background
                        // GC can delete a dependent that still has this reference.
                        return Ok(Some(std::time::Duration::from_millis(500)));
                    }
                }
            }
        }
        return finish_propagation(api, &key, observed, ORPHAN);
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
    finish_propagation(api, &key, observed, FOREGROUND)
}

enum PropagationOwner {
    Ordinary(Value),
    Event(Box<EventGcOwner>),
}

fn finish_propagation(
    api: &ApiState, key: &ObjectKey, owner: PropagationOwner, finalizer: &str,
) -> Result<super::Requeue, crate::kube::server::ApiError> {
    let result = match owner {
        PropagationOwner::Event(event) => api.remove_event_finalizer(*event, finalizer),
        PropagationOwner::Ordinary(mut done) => {
            if let Some(f) = done.pointer_mut("/metadata/finalizers").and_then(Value::as_array_mut) {
                f.retain(|x| x.as_str() != Some(finalizer));
            }
            api.update_object(&key.group, &key.resource, done)
        }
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
    api.get_logical_object(&ObjectKey::new(&rt.group, &rt.plural, ons, name))
        .is_some_and(|o| util::uid(&o) == r.get("uid").and_then(Value::as_str).unwrap_or_default() && !util::is_deleting(&o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dependent(api: &ApiState, name: &str, version: &str, uid: &str) -> ObjectKey {
        let key = ObjectKey::new("", "configmaps", "default", name);
        api.store().create(key.clone(), json!({
            "apiVersion":"v1", "kind":"ConfigMap",
            "metadata":{"name":name, "namespace":"default", "ownerReferences":[
                {"apiVersion":version, "kind":"Event", "name":"held", "uid":uid, "blockOwnerDeletion":true}
            ]}
        })).unwrap();
        key
    }

    #[test]
    fn event_foreground_reconcile_uses_equal_revision_core_policy() -> anyhow::Result<()> {
        for (core_policy, core_deleting) in [
            (Some(FOREGROUND), true), (Some(ORPHAN), true), (Some(ORPHAN), false), (None, true),
        ] {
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
            if let Some(policy) = core_policy {
                core_event["metadata"]["finalizers"].as_array_mut().unwrap().push(json!(policy));
            }
            if !core_deleting {
                core_event["metadata"].as_object_mut().unwrap().remove("deletionTimestamp");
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
            let child = dependent(&api, "child", "events.k8s.io/v1", "held-uid");
            let queued = "events.k8s.io|events|held";
            if core_policy == Some(FOREGROUND) {
                assert!(foreground(&api, "default", queued)?.is_some());
                assert!(api.store().get(&child).is_none());
            }
            assert_eq!(foreground(&api, "default", queued)?, None);
            if core_policy == Some(ORPHAN) {
                let child = api.store().get(&child).expect("orphaned dependent survives");
                assert_eq!(child["metadata"]["ownerReferences"], json!([]));
                assert!(!util::is_deleting(&child));
            } else if core_policy.is_none() {
                let child = api.store().get(&child).expect("stale foreground policy leaves the dependent intact");
                assert_eq!(child["metadata"]["ownerReferences"][0]["uid"], "held-uid");
                api.reconcile_event_delete("default", "held")?;
            }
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

    #[test]
    fn event_gc_keeps_colliding_owner_identities_separate() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "held");
        let alternate = ObjectKey::new("events.k8s.io", "events", "default", "held");
        let rv = api.store().current_rv() + 1;
        let event = |version, uid, policy| json!({
            "apiVersion":version, "kind":"Event",
            "metadata":{"name":"held", "namespace":"default", "uid":uid,
                "finalizers":[policy], "deletionTimestamp":"2026-01-01T00:00:00Z"}
        });
        api.store().apply_external(vec![
            (core.clone(), Some(event("v1", "core-uid", ORPHAN)), rv),
            (alternate.clone(), Some(event("events.k8s.io/v1", "alternate-uid", FOREGROUND)), rv),
        ]);
        let core_child = dependent(&api, "core-child", "v1", "core-uid");
        let alternate_child = dependent(&api, "alternate-child", "events.k8s.io/v1", "alternate-uid");

        assert!(foreground(&api, "default", "events.k8s.io|events|held")?.is_some());
        assert!(api.store().get(&alternate_child).is_none());
        assert_eq!(foreground(&api, "default", "events.k8s.io|events|held")?, None);
        assert!(api.store().get(&alternate).is_none());
        assert_eq!(foreground(&api, "default", "events.k8s.io|events|held")?, None);
        assert_eq!(api.store().get(&core).unwrap()["metadata"]["finalizers"], json!([ORPHAN]));
        assert_eq!(api.store().get(&core_child).unwrap()["metadata"]["ownerReferences"][0]["uid"], "core-uid");

        assert_eq!(foreground(&api, "default", "|events|held")?, None);
        assert!(api.store().get(&core).is_none());
        assert_eq!(api.store().get(&core_child).unwrap()["metadata"]["ownerReferences"], json!([]));
        Ok(())
    }
}
