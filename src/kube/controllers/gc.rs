//! Garbage collection through ownerReferences (background propagation).
//!
//! When an object is deleted, every object that listed it as an owner loses
//! that reference; one left with no live owner is deleted in turn, which
//! cascades down (Deployment → ReplicaSet → Pod).

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use serde_json::Value;

use super::{Kind, Requeue, WorkKey, util};
use crate::kube::server::{ApiState, EventGcOwner};
use crate::kube::store::{ObjectKey, StoreError, resource_version};

/// The cluster scope and every namespace.
fn all_namespaces(api: &ApiState) -> HashSet<String> {
    let mut namespaces: HashSet<String> = api.store().keys_of_resource("", "namespaces").into_iter().map(|k| k.name).collect();
    namespaces.insert(String::new());
    namespaces
}

/// Keep only a compact sort key for each finished Pod. Live Jobs can
/// still derive completion counts and indexes from their Pods.
pub(super) fn terminated_pods(api: &ApiState) -> Requeue {
    let limit = api.terminated_pod_gc_threshold;
    if limit == 0 {
        return None;
    }
    let mut history = Vec::new();
    for pod in api.store().values("", "pods", None).0 {
        if !util::is_terminal(&pod) || util::is_deleting(&pod) {
            continue;
        }
        let (ns, name) = util::ns_name(&pod);
        if let Some((kind, owner)) = util::controller_of(&pod)
            && kind == "Job"
            && let Some(job) = api.get_object("batch", "jobs", &ns, &owner)
            && util::controlled_by(&pod, &util::uid(&job))
            && !super::job::finished(&job)
        {
            continue;
        }
        // API creation times are UTC with second precision. Follow
        // Kubernetes' eviction, creation time and name ordering.
        let evicted = util::phase(&pod) == "Failed" && pod["status"]["reason"] == "Evicted";
        let created = util::s(&pod, "/metadata/creationTimestamp").to_owned();
        history.push((!evicted, created, name, ns, resource_version(&pod)));
    }
    if history.len() <= limit {
        return None;
    }
    let excess = history.len() - limit;
    history.sort_unstable();

    // Bound writes per turn so a backlog cannot monopolize the manager.
    const BATCH: usize = 64;
    let mut retry = false;
    for (_, _, name, ns, rv) in history.into_iter().take(excess.min(BATCH)) {
        let Some(pod) = api.get_object("", "pods", &ns, &name) else { continue };
        if resource_version(&pod) != rv {
            retry = true;
            continue;
        }
        if let Err(error) = api.delete_current("", "pods", &pod)
            && !error.is_not_found()
        {
            retry = true;
            if !error.is_conflict() {
                eprintln!("controllers: collecting terminated Pod {ns}/{name}: {error}");
            }
        }
    }
    if retry {
        Some(Duration::from_secs(5))
    } else {
        (excess > BATCH).then_some(Duration::from_millis(250))
    }
}

/// Process a batch of deletions, keyed by the namespace they happened in.
pub(crate) fn collect(api: &ApiState, deleted: &BTreeMap<String, HashSet<String>>) -> Vec<WorkKey> {
    let all_deleted: HashSet<&str> = deleted.values().flatten().map(String::as_str).collect();
    // A cluster-scoped owner went away: dependents may live anywhere.
    let namespaces = if deleted.contains_key("") { all_namespaces(api) } else { deleted.keys().cloned().collect() };
    let mut retry = Vec::new();
    for (key, info) in api.store().owner_infos(&namespaces) {
        if info.owners.iter().any(|uid| all_deleted.contains(uid.as_str()))
            && reconcile_owner_refs(api, &key, |reference| {
                reference.get("uid").and_then(Value::as_str).is_some_and(|uid| !all_deleted.contains(uid))
            }).is_some()
        {
            retry.push(work_key(Kind::GarbageCollect, &key));
        }
    }
    retry
}

/// Startup and resync, in one pass over the objects' metadata: delete
/// objects whose owners no longer exist at all, and return the ones waiting
/// for deletion retries or foreground or orphan finalization.
pub(crate) fn resync_scan(api: &ApiState) -> Vec<WorkKey> {
    let infos = api.store().owner_infos(&all_namespaces(api));
    let live: HashSet<&str> = infos.iter().map(|(_, i)| i.uid.as_str()).collect();
    let mut pending = Vec::new();
    for (key, info) in &infos {
        if info.deleting && info.finalizers.iter().any(|f| f == FOREGROUND || f == ORPHAN) {
            pending.push(work_key(Kind::Foreground, key));
        }
        if !info.owners.is_empty() && info.owners.iter().all(|u| !live.contains(u.as_str()))
            && reconcile_owner_refs(api, key, |reference| owner_object(api, &key.namespace, reference).is_some()).is_some()
        {
            pending.push(work_key(Kind::GarbageCollect, key));
        }
    }
    pending
}

/// A status write can advance a dependent while a background delete is being
/// committed. Retry using its current references, including any new owner.
pub(crate) fn retry_dependent(api: &ApiState, ns: &str, encoded: &str) -> Requeue {
    reconcile_owner_refs(api, &object_key(ns, encoded), |reference| owner_object(api, ns, reference).is_some())
}

fn reconcile_owner_refs(api: &ApiState, key: &ObjectKey, keep: impl Fn(&Value) -> bool) -> Requeue {
    let mut obj = api.store().get(key)?;
    let refs = obj.pointer("/metadata/ownerReferences")?.as_array()?;
    let retained: Vec<_> = refs.iter().filter(|reference| keep(reference)).cloned().collect();
    if retained.len() == refs.len() {
        return None;
    }
    let conflict = if retained.is_empty() {
        api.delete_current(&key.group, &key.resource, &obj).is_err_and(|error| error.is_conflict())
    } else {
        let rv = resource_version(&obj);
        obj["metadata"]["ownerReferences"] = Value::Array(retained);
        matches!(api.store().update(key.clone(), obj, rv), Err(StoreError::Conflict))
    };
    conflict.then_some(Duration::from_millis(50))
}

fn work_key(kind: Kind, key: &ObjectKey) -> WorkKey {
    WorkKey::new(kind, &key.namespace, &format!("{}|{}|{}", key.group, key.resource, key.name))
}

fn object_key(ns: &str, encoded: &str) -> ObjectKey {
    let mut parts = encoded.splitn(3, '|');
    let (group, resource, name) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    ObjectKey::new(group, resource, ns, name)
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
    let key = object_key(ns, encoded);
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
    owner_object(api, ns, r).is_some_and(|owner| !util::is_deleting(&owner))
}

fn owner_object(api: &ApiState, ns: &str, r: &Value) -> Option<Value> {
    let uid = r.get("uid")?.as_str()?;
    let api_version = r.get("apiVersion").and_then(Value::as_str).unwrap_or_default();
    let group = api_version.rsplit_once('/').map(|(g, _)| g).unwrap_or("");
    let kind = r.get("kind").and_then(Value::as_str).unwrap_or_default();
    let rt = api.resource_for_kind(group, kind)?;
    let ons = if rt.namespaced { ns } else { "" };
    let name = r.get("name").and_then(Value::as_str).unwrap_or_default();
    api.get_logical_object(&ObjectKey::new(&rt.group, &rt.plural, ons, name))
        .filter(|owner| owner.pointer("/metadata/uid").and_then(Value::as_str) == Some(uid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::{Mutation, MutationKind, Replicator};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Weak};

    #[tokio::test]
    async fn terminated_pod_gc_recovers_a_backlog_on_resync() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.terminated_pod_gc_threshold = 100;
        let api = Arc::new(api);
        for n in 0..1000 {
            let name = format!("pod-{n:04}");
            let ns = if n % 2 == 0 { "default" } else { "other" };
            api.store().create(ObjectKey::new("", "pods", ns, &name), json!({
                "apiVersion":"v1", "kind":"Pod",
                "metadata":{"name":name,"namespace":ns,"uid":name,"creationTimestamp":"2026-01-01T00:00:00Z"},
                "spec":{"schedulerName":"custom"}, "status":{"phase":"Failed"}
            })).unwrap();
        }
        let mut manager = super::super::Manager::new(api.clone());
        manager.resync();
        for _ in 0..20 {
            manager.process().await;
            if api.store().keys_of_resource("", "pods").len() == 100 {
                break;
            }
            for key in manager.pending.keys().cloned().collect::<Vec<_>>() {
                manager.after(Duration::ZERO, key);
            }
        }
        let kept = api.store().keys_of_resource("", "pods");
        assert_eq!(kept.len(), 100);
        assert!(kept.iter().all(|key| key.name.as_str() >= "pod-0900"));
        Ok(())
    }

    #[tokio::test]
    async fn terminated_pod_gc_is_opt_in_and_respects_job_accounting_and_finalizers() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let key = |name| ObjectKey::new("", "pods", "default", name);
        let job = api.store().create(ObjectKey::new("batch", "jobs", "default", "batch"), json!({
            "apiVersion":"batch/v1","kind":"Job","metadata":{"namespace":"default","name":"batch","uid":"j"}
        })).unwrap();
        for (name, phase, day) in [
            ("active", "Running", 1), ("batch", "Succeeded", 1), ("a", "Succeeded", 2),
            ("b", "Failed", 2), ("old", "Succeeded", 1), ("evicted", "Failed", 3),
        ] {
            let mut pod = json!({
                "apiVersion":"v1","kind":"Pod",
                "metadata":{"name":name,"namespace":"default","uid":name,
                            "creationTimestamp":format!("2026-01-0{day}T00:00:00Z")},
                "status":{"phase":phase}
            });
            match name {
                "evicted" => pod["status"]["reason"] = json!("Evicted"),
                "batch" => pod["metadata"]["ownerReferences"] = json!([util::owner_ref(&job)]),
                "old" => pod["metadata"]["finalizers"] = json!(["example.com/cleanup"]),
                _ => {}
            }
            api.store().create(key(name), pod).unwrap();
        }
        assert_eq!(terminated_pods(&api), None);
        assert_eq!(api.store().keys_of_resource("", "pods").len(), 6);

        api.terminated_pod_gc_threshold = 3;
        assert_eq!(terminated_pods(&api), None);
        assert!(api.store().get(&key("evicted")).is_none());
        assert!(!util::is_deleting(&api.store().get(&key("old")).unwrap()));

        api.terminated_pod_gc_threshold = 1;
        assert_eq!(terminated_pods(&api), None);
        assert!(util::is_deleting(&api.store().get(&key("old")).unwrap()));
        assert!(api.store().get(&key("a")).is_none());
        // A Pod waiting on its finalizer must not push out another survivor.
        assert_eq!(terminated_pods(&api), None);
        for name in ["active", "batch", "b"] {
            assert!(!util::is_deleting(&api.store().get(&key(name)).unwrap()));
        }
        Ok(())
    }

    #[tokio::test]
    async fn terminated_pod_gc_coalesces_completions_without_resetting_the_timer() -> anyhow::Result<()> {
        use crate::kube::store::{EventType, WatchEvent};
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.terminated_pod_gc_threshold = 10;
        let mut manager = super::super::Manager::new(Arc::new(api));
        let work = WorkKey::new(Kind::TerminatedPods, "", "");
        let mut event = WatchEvent {
            rv: 1, event: EventType::Modified,
            key: ObjectKey::new("", "pods", "default", "pod"),
            object: json!({"status":{"phase":"Running"}}),
        };
        manager.observe(&event);
        assert!(!manager.pending.contains_key(&work));
        event.object["status"]["phase"] = json!("Succeeded");
        manager.observe(&event);
        let first = manager.pending[&work];
        event.key.name = "another".into();
        event.object["status"]["phase"] = json!("Failed");
        manager.observe(&event);
        assert_eq!(manager.pending[&work], first);
        Ok(())
    }

    #[tokio::test]
    async fn background_gc_retries_a_pod_status_conflict() -> anyhow::Result<()> {
        struct AdvancePodStatus {
            api: Weak<ApiState>,
            pod: ObjectKey,
            advanced: AtomicBool,
            new_owner: Option<Value>,
        }
        impl Replicator for AdvancePodStatus {
            fn replicate(&self, mutation: Mutation) -> Result<Value, StoreError> {
                let api = self.api.upgrade().unwrap();
                let store = api.store();
                if mutation.key == self.pod && !self.advanced.swap(true, Ordering::SeqCst) {
                    let mut pod = store.get(&self.pod).unwrap();
                    let expected = resource_version(&pod);
                    pod["status"]["phase"] = json!("Running");
                    if let Some(owner) = &self.new_owner {
                        pod["metadata"]["ownerReferences"].as_array_mut().unwrap().push(owner.clone());
                    }
                    let status = Mutation::new(MutationKind::Update, self.pod.clone(), Some(pod), expected)?;
                    store.apply(&status)?;
                }
                store.apply(&mutation)
            }
        }

        for add_owner in [false, true] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let pod = ObjectKey::new("", "pods", "default", "dependent");
            let new_owner = if add_owner {
                let owner = api.create_object("", "configmaps", Some("default"), json!({"metadata":{"name":"live"}}))?;
                Some(util::owner_ref(&owner))
            } else {
                None
            };
            api.store().create(pod.clone(), json!({
                "apiVersion":"v1", "kind":"Pod",
                "metadata":{"name":"dependent", "namespace":"default", "uid":"dependent-uid", "ownerReferences":[
                    {"apiVersion":"v1", "kind":"Pod", "name":"owner", "uid":"deleted-owner", "blockOwnerDeletion":true}
                ]},
                "spec":{"nodeName":"worker", "terminationGracePeriodSeconds":0,
                    "containers":[{"name":"web", "image":"nginx"}]},
                "status":{"phase":"Pending"}
            })).unwrap();
            let writer = Arc::new(AdvancePodStatus {
                api: Arc::downgrade(&api), pod: pod.clone(), advanced: AtomicBool::new(false), new_owner: new_owner.clone(),
            });
            api.store().set_replicator(writer.clone());
            let mut manager = super::super::Manager::new(api.clone());
            manager.deleted.insert("default".into(), HashSet::from(["deleted-owner".into()]));
            manager.process().await;
            assert!(writer.advanced.load(Ordering::SeqCst));
            if let Some(owner) = new_owner {
                let remaining = api.store().get(&pod).expect("newly owned Pod survives GC");
                assert_eq!(remaining["status"]["phase"], "Running");
                assert_eq!(remaining["metadata"]["ownerReferences"], json!([owner]));
            } else {
                assert!(api.store().get(&pod).is_none(), "GC lost the deletion after a status update");
            }
        }
        Ok(())
    }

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
