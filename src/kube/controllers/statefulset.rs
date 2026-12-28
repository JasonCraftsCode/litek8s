//! StatefulSet: pods with stable names `<set>-<ordinal>`, created in order
//! (OrderedReady) or all at once (Parallel), each with its own claims from
//! `volumeClaimTemplates`; rolling updates replace pods from the highest
//! ordinal down to the partition.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::Requeue;
use super::util::{self, i, s};
use crate::kube::selector::LabelSelector;
use crate::kube::server::{ApiError, ApiState};
use crate::kube::store::{CommitFence, ObjectKey, RevisionGuard, resource_version};

const REVISION_LABEL: &str = "controller-revision-hash";

pub(super) fn member_identity(name: &str) -> Option<(&str, i64)> {
    let (set, suffix) = name.rsplit_once('-')?;
    if set.is_empty() || suffix.starts_with('0') && suffix.len() > 1 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((set, suffix.parse().ok()?))
}

fn ordinal_of(set: &str, pod: &Value) -> Option<i64> {
    let (parent, ordinal) = member_identity(s(pod, "/metadata/name"))?;
    (parent == set).then_some(ordinal)
}

fn revision_of(pod: &Value) -> String {
    util::labels_of(pod)
        .get(REVISION_LABEL)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn reconcile(api: &ApiState, ns: &str, name: &str) -> Result<Requeue, ApiError> {
    let Some(sts) = api.get_object("apps", "statefulsets", ns, name) else {
        return Ok(None);
    };
    if util::is_deleting(&sts) {
        return Ok(None);
    }
    let replicas = i(&sts, "/spec/replicas").unwrap_or(1).max(0);
    let start = i(&sts, "/spec/ordinals/start").unwrap_or(0).max(0);
    let desired = start..start.saturating_add(replicas);
    let parallel = s(&sts, "/spec/podManagementPolicy") == "Parallel";
    let on_delete = s(&sts, "/spec/updateStrategy/type") == "OnDelete";
    let partition = start.saturating_add(i(&sts, "/spec/updateStrategy/rollingUpdate/partition").unwrap_or(0).max(0));
    let min_ready = i(&sts, "/spec/minReadySeconds").unwrap_or(0);
    let template = sts.pointer("/spec/template").cloned().unwrap_or_else(|| json!({}));
    let hash = util::hash_of(&template);
    let owned_pods = member_pods(api, &sts)?;
    let mut in_use: Vec<String> = owned_pods.iter().map(revision_of).collect();
    in_use.push(s(&sts, "/status/currentRevision").to_string());
    let update_revision = super::history::sync(api, &sts, &template, &hash, &in_use)?.name;
    let current_revision = match s(&sts, "/status/currentRevision") {
        "" => update_revision.clone(),
        r => r.to_string(),
    };
    // Pods below the partition are recreated from the current revision.
    let current_template = if current_revision == update_revision {
        template.clone()
    } else {
        super::history::template_of(api, ns, &current_revision).unwrap_or_else(|| template.clone())
    };

    let mut pods: BTreeMap<i64, Value> = BTreeMap::new();
    let mut strays = Vec::new();
    for pod in owned_pods {
        match ordinal_of(name, &pod) {
            Some(ord) => {
                pods.insert(ord, pod);
            }
            None => strays.push(pod),
        }
    }
    for pod in strays {
        let _ = api.delete_named("", "pods", ns, &util::name(&pod));
    }

    let healthy = |p: &Value| util::phase(p) == "Running" && util::is_ready(p) && !util::is_deleting(p);
    let mut requeue = None;
    // Transfer claims before removing any Pod. A policy change or a scale
    // reversal can also restore a live replica's normal ownership.
    if templates(&sts).next().is_some() {
        for (&ord, pod) in &pods {
            if !util::is_deleting(pod) {
                sync_claims(api, &sts, pod, ord, !desired.contains(&ord))?;
            }
        }
    }
    // OrderedReady: nothing moves while a pod is terminating.
    let terminating = pods.values().any(util::is_deleting);
    // Create missing and replace failed pods, in order.
    let mut blocked = !parallel && terminating;
    for ord in desired.clone() {
        match pods.get(&ord) {
            None => {
                if blocked {
                    break;
                }
                let (revision, tmpl) = if ord < partition { (&current_revision, &current_template) } else { (&update_revision, &template) };
                let pod = pod_for(&sts, tmpl, ord, revision);
                // A previous replica's PVC can still be in the GC queue.
                // PVC deletion does not enqueue the StatefulSet.
                if api.get_object("", "pods", ns, &util::name(&pod)).is_some()
                    || !sync_claims(api, &sts, &pod, ord, false)?
                {
                    requeue = Some(Duration::from_secs(1));
                    blocked = !parallel;
                    continue;
                }
                api.create_object_fenced("", "pods", Some(ns), pod, None, owner_fence(&sts, None))?;
                if !parallel {
                    blocked = true;
                }
            }
            Some(pod) if util::is_terminal(pod) && !util::is_deleting(pod) => {
                let _ = api.delete_named("", "pods", ns, &util::name(pod));
                if !parallel {
                    blocked = true;
                }
            }
            Some(pod) => {
                if !parallel && !healthy(pod) {
                    blocked = true;
                }
            }
        }
    }
    // Scale down from the highest ordinal; OrderedReady only while every
    // pod is healthy and none is terminating.
    let extra: Vec<i64> = pods.keys().copied().filter(|o| !desired.contains(o)).collect();
    let may_scale_down = parallel || (!terminating && pods.values().all(healthy));
    for ord in extra.iter().rev().filter(|_| may_scale_down) {
        let pod = &pods[ord];
        if !util::is_deleting(pod) {
            api.delete_current_guarded("", "pods", pod, owner_fence(&sts, None).guard)?;
        }
        if !parallel {
            break;
        }
    }
    // Rolling update: once everything is in place and healthy, replace the
    // highest outdated pod at or above the partition.
    let all_present = desired.clone().all(|o| pods.get(&o).is_some_and(healthy));
    if !on_delete && extra.is_empty() && all_present
        && let Some((_, pod)) = pods
            .range(partition.min(desired.end)..desired.end)
            .rev()
            .find(|(_, p)| revision_of(p) != update_revision)
    {
        api.delete_current_guarded("", "pods", pod, owner_fence(&sts, None).guard)?;
    }

    let live: Vec<&Value> = pods.values().filter(|p| util::is_active(p)).collect();
    let mut ready = 0;
    let mut available = 0;
    for pod in &live {
        if util::is_ready(pod) {
            ready += 1;
        }
        let (is_available, wait) = util::availability(pod, min_ready);
        if is_available {
            available += 1;
        }
        if let Some(wait) = wait {
            requeue = Some(requeue.map_or(wait, |r: Duration| r.min(wait)));
        }
    }
    let updated = live.iter().filter(|p| revision_of(p) == update_revision).count() as i64;
    let mut current = live.iter().filter(|p| revision_of(p) == current_revision).count() as i64;
    let mut current_revision = current_revision;
    if updated == replicas && ready == replicas {
        current_revision = update_revision.clone();
        current = updated;
    }
    let status = json!({
        "observedGeneration": i(&sts, "/metadata/generation").unwrap_or(1),
        "replicas": live.len(),
        "readyReplicas": ready,
        "availableReplicas": available,
        "currentReplicas": current,
        "updatedReplicas": updated,
        "currentRevision": current_revision,
        "updateRevision": update_revision,
        "collisionCount": 0,
    });
    util::write_status(api, "apps", "statefulsets", &sts, status)?;
    Ok(requeue)
}

fn claim_name(template: &Value, set: &str, ord: i64) -> String {
    format!("{}-{set}-{ord}", util::name(template))
}

// An ownership write must not race a newer policy or a replacement Pod.
fn owner_fence(sts: &Value, pod: Option<&Value>) -> CommitFence {
    let guard = |group, plural, obj: &Value| RevisionGuard {
        key: ObjectKey::new(group, plural, s(obj, "/metadata/namespace"), s(obj, "/metadata/name")),
        rv: resource_version(obj).expect("stored owner has a resource version"),
    };
    CommitFence {
        guard: Some(guard("apps", "statefulsets", sts)),
        guards: pod.map(|p| guard("", "pods", p)).into_iter().collect(),
        ..Default::default()
    }
}

fn templates(sts: &Value) -> impl Iterator<Item = &Value> {
    sts.pointer("/spec/volumeClaimTemplates").and_then(Value::as_array).into_iter().flatten()
}

fn uses_claim(pod: &Value, template: &Value, claim: &str) -> bool {
    pod.pointer("/spec/volumes").and_then(Value::as_array).into_iter().flatten().any(|v| {
        v["name"] == template["metadata"]["name"] && s(v, "/persistentVolumeClaim/claimName") == claim
    })
}

/// An orphan must belong to this set by identity and selector. Never claim
/// a similarly labelled Pod with unrelated storage just to scale it down.
fn member_pods(api: &ApiState, sts: &Value) -> Result<Vec<Value>, ApiError> {
    let (ns, name) = util::ns_name(sts);
    let uid = util::uid(sts);
    let selector = LabelSelector::from_object(sts.pointer("/spec/selector"));
    let mut members = Vec::new();
    for mut pod in api.store().list("", "pods", Some(&ns)).0 {
        let ordinal = ordinal_of(&name, &pod);
        if util::controlled_by(&pod, &uid) {
            // Relabeling can also remove the revision hash. Release the
            // replica before rollout or claim retention can act on it.
            if ordinal.is_some() && !util::is_deleting(&pod)
                && selector.as_ref().is_some_and(|sel| !sel.is_empty() && !sel.matches(&pod))
            {
                if let Some(refs) = pod["metadata"]["ownerReferences"].as_array_mut() {
                    refs.retain(|r| r["controller"] != true || r["uid"] != uid);
                }
                match api.update_object_fenced("", "pods", pod, owner_fence(sts, None)) {
                    Ok(_) => {}
                    Err(e) if e.is_not_found() => {}
                    Err(e) => return Err(e),
                }
                continue;
            }
            members.push(pod);
            continue;
        }
        let Some(ord) = ordinal else { continue };
        if !util::is_active(&pod) || util::controller_of(&pod).is_some()
            || !selector.as_ref().is_some_and(|sel| !sel.is_empty() && sel.matches(&pod))
            || !templates(sts).all(|t| uses_claim(&pod, t, &claim_name(t, &name, ord)))
        {
            continue;
        }
        let mut refs = pod["metadata"]["ownerReferences"].as_array().cloned().unwrap_or_default();
        if refs.iter().any(|r| r["kind"] == "StatefulSet" && r["name"] == name && r["uid"] != uid) {
            continue;
        }
        refs.retain(|r| r["uid"] != uid);
        refs.push(util::owner_ref(sts));
        pod["metadata"]["ownerReferences"] = Value::Array(refs);
        members.push(api.update_object_fenced("", "pods", pod, owner_fence(sts, None))?);
    }
    Ok(members)
}

/// A scaled-down Pod owns its claims only for whenScaled=Delete. In all
/// other cases whenDeleted decides whether the set owns them. GC removes
/// dependents after the owner actually disappears, respecting other owners.
fn sync_claims(api: &ApiState, sts: &Value, pod: &Value, ord: i64, scaled_down: bool) -> Result<bool, ApiError> {
    let (ns, set) = util::ns_name(sts);
    let creating = s(pod, "/metadata/uid").is_empty();
    let owner = if scaled_down && s(sts, "/spec/persistentVolumeClaimRetentionPolicy/whenScaled") == "Delete" {
        Some(pod)
    } else if s(sts, "/spec/persistentVolumeClaimRetentionPolicy/whenDeleted") == "Delete" {
        Some(sts)
    } else {
        None
    };
    for template in templates(sts) {
        let claim = claim_name(template, &set, ord);
        if !uses_claim(pod, template, &claim) {
            continue;
        }
        if let Some(mut pvc) = api.get_object("", "persistentvolumeclaims", &ns, &claim) {
            let refs = pvc["metadata"]["ownerReferences"].as_array().map(Vec::as_slice).unwrap_or_default();
            let matches = |r: &Value, obj: &Value| {
                r["kind"] == obj["kind"] && r["apiVersion"] == obj["apiVersion"] && r["name"] == obj["metadata"]["name"]
            };
            if util::is_deleting(&pvc) || refs.iter().any(|r| {
                [sts, pod].iter().any(|o| matches(r, o) && r["uid"] != o["metadata"]["uid"])
            }) {
                // An old UID is still responsible for this claim. Do not
                // rescue it from GC or mount it in the replacement Pod.
                if creating { return Ok(false); }
                continue;
            }
            let mut wanted: Vec<_> = refs.iter().filter(|r| !matches(r, sts) && !matches(r, pod)).cloned().collect();
            if let Some(owner) = owner && !wanted.iter().any(|r| r["controller"] == true) {
                wanted.push(util::owner_ref(owner));
            }
            if wanted != refs {
                pvc["metadata"]["ownerReferences"] = Value::Array(wanted);
                api.update_object_fenced("", "persistentvolumeclaims", pvc, owner_fence(sts, (!creating).then_some(pod)))?;
            }
            continue;
        }
        if !creating && (scaled_down || util::phase(pod) != "Pending") {
            continue;
        }
        let mut labels = template.pointer("/metadata/labels").cloned().unwrap_or_else(|| json!({}));
        if let Some(sel) = sts.pointer("/spec/selector/matchLabels").and_then(Value::as_object) {
            for (k, v) in sel {
                labels[k] = v.clone();
            }
        }
        let mut meta = json!({"name": claim, "labels": labels});
        if let Some(annotations) = template.pointer("/metadata/annotations") {
            meta["annotations"] = annotations.clone();
        }
        if let Some(owner) = owner {
            meta["ownerReferences"] = json!([util::owner_ref(owner)]);
        }
        let pvc = json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": meta,
            "spec": template.get("spec").cloned().unwrap_or_else(|| json!({})),
        });
        match api.create_object_fenced("", "persistentvolumeclaims", Some(&ns), pvc, None, owner_fence(sts, None)) {
            Ok(_) => {}
            Err(e) if e.is_already_exists() => return Ok(false),
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

fn pod_for(sts: &Value, template: &Value, ord: i64, revision: &str) -> Value {
    let (_, set) = util::ns_name(sts);
    let pod_name = format!("{set}-{ord}");
    let mut pod = util::pod_from_template(
        template,
        sts,
        &[
            ("statefulset.kubernetes.io/pod-name", pod_name.clone()),
            ("apps.kubernetes.io/pod-index", ord.to_string()),
            (REVISION_LABEL, revision.to_string()),
        ],
    );
    pod["metadata"]["name"] = json!(pod_name);
    pod["spec"]["hostname"] = json!(pod_name);
    let service = s(sts, "/spec/serviceName");
    if !service.is_empty() {
        pod["spec"]["subdomain"] = json!(service);
    }
    // Each claim template becomes a volume backed by this pod's own claim.
    let claims: Vec<(String, String)> = templates(sts)
        .map(|t| (util::name(t), claim_name(t, &set, ord)))
        .collect();
    if !claims.is_empty() {
        if !pod["spec"].get("volumes").is_some_and(Value::is_array) {
            pod["spec"]["volumes"] = json!([]);
        }
        let volumes = pod["spec"]["volumes"].as_array_mut().unwrap();
        volumes.retain(|v| !claims.iter().any(|(n, _)| v.get("name").and_then(Value::as_str) == Some(n)));
        for (volume, claim) in claims {
            volumes.push(json!({"name": volume, "persistentVolumeClaim": {"claimName": claim}}));
        }
    }
    pod
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api() -> ApiState {
        ApiState::open(None, "127.0.0.1:0".into(), false).unwrap()
    }

    fn sts(spec: Value) -> Value {
        let mut spec = spec;
        spec["selector"] = json!({"matchLabels": {"app": "web"}});
        spec["template"] = json!({"metadata": {"labels": {"app": "web"}}, "spec": {"containers": [{"name": "c", "image": "nginx:1"}]}});
        json!({"apiVersion": "apps/v1", "kind": "StatefulSet", "metadata": {"name": "web"}, "spec": spec})
    }

    fn pod_names(api: &ApiState) -> Vec<String> {
        api.store().list("", "pods", Some("default")).0.iter().filter(|p| !util::is_deleting(p)).map(util::name).collect()
    }

    fn pod(api: &ApiState, name: &str) -> Value {
        api.get_object("", "pods", "default", name).unwrap()
    }

    fn mark_ready(api: &ApiState, name: &str) {
        let p = pod(api, name);
        util::write_status(api, "", "pods", &p, json!({"phase": "Running", "conditions": [{"type": "Ready", "status": "True"}]})).unwrap();
    }

    fn set_spec(api: &ApiState, f: impl FnOnce(&mut Value)) {
        let mut s = api.get_object("apps", "statefulsets", "default", "web").unwrap();
        f(&mut s["spec"]);
        api.update_object("apps", "statefulsets", s).unwrap();
    }

    fn status(api: &ApiState) -> Value {
        api.get_object("apps", "statefulsets", "default", "web").unwrap()["status"].clone()
    }

    /// Reconcile, then make every pod Running and Ready, until nothing changes.
    fn settle(api: &ApiState) {
        for _ in 0..20 {
            let before = pod_names(api);
            reconcile(api, "default", "web").unwrap();
            for name in pod_names(api) {
                mark_ready(api, &name);
            }
            if pod_names(api) == before {
                reconcile(api, "default", "web").unwrap();
                if pod_names(api) == before {
                    return;
                }
            }
        }
        panic!("statefulset did not settle: {:?}", pod_names(api));
    }

    #[tokio::test]
    async fn orphaned_ordinal_requeues_only_its_statefulset_and_is_readopted() -> anyhow::Result<()> {
        use super::super::{Kind, Manager, WorkKey};
        use crate::kube::store::{EventType, WatchEvent};
        use std::sync::Arc;

        let api = Arc::new(api());
        let set = api.create_object("apps", "statefulsets", Some("default"), sts(json!({"replicas": 1})))?;
        settle(&api);
        let mut other = sts(json!({"replicas": 1}));
        other["metadata"]["name"] = json!("web-backup");
        api.create_object("apps", "statefulsets", Some("default"), other)?;

        let mut orphan = pod(&api, "web-0");
        let uid = util::uid(&orphan);
        orphan["metadata"].as_object_mut().unwrap().remove("ownerReferences");
        let orphan = api.update_object("", "pods", orphan)?;
        assert!(util::controller_of(&orphan).is_none());
        // No resync or other StatefulSet event to rescue an idle controller.
        let mut manager = Manager::new(api.clone());
        manager.observe(&WatchEvent {
            key: ObjectKey::new("", "pods", "default", "web-0"),
            event: EventType::Modified,
            rv: resource_version(&orphan).unwrap(),
            object: orphan,
        });
        let key = WorkKey::new(Kind::StatefulSet, "default", "web");
        assert!(manager.queue.contains(&key));
        assert!(!manager.queue.contains(&WorkKey::new(Kind::StatefulSet, "default", "web-backup")));
        manager.reconcile(&key).await;
        let adopted = pod(&api, "web-0");
        assert_eq!(util::uid(&adopted), uid);
        assert!(util::controlled_by(&adopted, &util::uid(&set)));
        Ok(())
    }

    #[test]
    fn relabeled_stateful_pod_is_released_and_readopted_with_its_original_claim() -> anyhow::Result<()> {
        let api = api();
        let set = api.create_object("apps", "statefulsets", Some("default"), sts(json!({
            "replicas": 1,
            "volumeClaimTemplates": [{"metadata": {"name": "data"}, "spec": {}}],
            "persistentVolumeClaimRetentionPolicy": {"whenScaled": "Delete"},
        })))?;
        settle(&api);
        let mut replica = pod(&api, "web-0");
        let uid = util::uid(&replica);
        let claim_uid = util::uid(&claim(&api, 0).unwrap());
        let bystander = json!({"apiVersion":"v1","kind":"ConfigMap","name":"other","uid":"other"});
        replica["metadata"]["ownerReferences"].as_array_mut().unwrap().push(bystander.clone());
        // Removing all labels also removes the revision hash. The controller
        // must release the replica before it considers rolling updates.
        let labels = replica["metadata"].as_object_mut().unwrap().remove("labels").unwrap();
        api.update_object("", "pods", replica)?;
        for _ in 0..2 {
            reconcile(&api, "default", "web")?;
            let released = api.get_object("", "pods", "default", "web-0").expect("release must not delete the Pod");
            assert_eq!(util::uid(&released), uid);
            assert!(!util::is_deleting(&released));
            assert_eq!(released["metadata"]["ownerReferences"], json!([bystander]));
            assert_eq!(status(&api)["replicas"], 0);
            assert_eq!(status(&api)["availableReplicas"], 0);
        }
        let mut orphan = pod(&api, "web-0");
        orphan["metadata"]["labels"] = labels;
        api.update_object("", "pods", orphan)?;
        reconcile(&api, "default", "web")?;
        let adopted = pod(&api, "web-0");
        assert_eq!(util::uid(&adopted), uid);
        assert!(util::controlled_by(&adopted, &util::uid(&set)));
        assert_eq!(adopted["metadata"]["ownerReferences"].as_array().unwrap().len(), 2);
        assert_eq!(util::uid(&claim(&api, 0).unwrap()), claim_uid);
        assert_eq!(status(&api)["availableReplicas"], 1);
        Ok(())
    }

    #[test]
    fn ordinals_come_from_the_set_name() {
        let named = |n: &str| json!({"metadata": {"name": n}});
        assert_eq!(ordinal_of("web", &named("web-3")), Some(3));
        assert_eq!(ordinal_of("web", &named("web-x")), None);
        assert_eq!(ordinal_of("web", &named("web-03")), None);
        assert_eq!(ordinal_of("web", &named("web--1")), None);
        assert_eq!(ordinal_of("web", &named("db-1")), None);
        assert_eq!(ordinal_of("web", &named("web-a-1")), None);
        assert_eq!(ordinal_of("web-a", &named("web-a-1")), Some(1));
    }

    #[test]
    fn ordered_ready_creates_one_pod_at_a_time() {
        let api = api();
        api.create_object("apps", "statefulsets", Some("default"), sts(json!({"replicas": 3, "serviceName": "web"}))).unwrap();
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0"]);
        // Not ready yet: web-1 waits.
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0"]);
        let p = pod(&api, "web-0");
        assert_eq!(s(&p, "/spec/hostname"), "web-0");
        assert_eq!(s(&p, "/spec/subdomain"), "web");
        assert_eq!(s(&p, "/metadata/labels/statefulset.kubernetes.io~1pod-name"), "web-0");
        assert_eq!(s(&p, "/metadata/labels/apps.kubernetes.io~1pod-index"), "0");
        assert!(!revision_of(&p).is_empty());

        mark_ready(&api, "web-0");
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0", "web-1"]);
        settle(&api);
        assert_eq!(pod_names(&api), ["web-0", "web-1", "web-2"]);
        let st = status(&api);
        assert_eq!(st["replicas"], 3);
        assert_eq!(st["readyReplicas"], 3);
        assert_eq!(st["updatedReplicas"], 3);
        assert_eq!(st["currentRevision"], st["updateRevision"]);
    }

    #[test]
    fn parallel_creates_every_pod_with_its_claims() {
        let api = api();
        let mut set = sts(json!({
            "replicas": 2,
            "podManagementPolicy": "Parallel",
            "persistentVolumeClaimRetentionPolicy": {"whenDeleted": "Delete"},
            "volumeClaimTemplates": [{"metadata": {"name": "data", "annotations": {"a": "b"}},
                "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}}],
        }));
        // A template volume of the same name is replaced by the claim.
        set["spec"]["template"]["spec"]["volumes"] = json!([{"name": "data", "emptyDir": {}}]);
        let created = api.create_object("apps", "statefulsets", Some("default"), set).unwrap();
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0", "web-1"]);
        for ord in 0..2 {
            let claim = format!("data-web-{ord}");
            let pvc = api.get_object("", "persistentvolumeclaims", "default", &claim).unwrap();
            assert_eq!(s(&pvc, "/metadata/labels/app"), "web");
            assert_eq!(s(&pvc, "/metadata/annotations/a"), "b");
            assert_eq!(s(&pvc, "/metadata/ownerReferences/0/uid"), util::uid(&created));
            let volumes = pod(&api, &format!("web-{ord}"))["spec"]["volumes"].clone();
            let data: Vec<&Value> = volumes.as_array().unwrap().iter().filter(|v| v["name"] == "data").collect();
            assert_eq!(data, [&json!({"name": "data", "persistentVolumeClaim": {"claimName": claim}})]);
        }
    }

    #[test]
    fn claims_outlive_the_set_by_default() {
        let api = api();
        let set = sts(json!({"replicas": 1, "volumeClaimTemplates": [{"metadata": {"name": "data"}, "spec": {}}]}));
        api.create_object("apps", "statefulsets", Some("default"), set).unwrap();
        reconcile(&api, "default", "web").unwrap();
        let pvc = api.get_object("", "persistentvolumeclaims", "default", "data-web-0").unwrap();
        assert!(pvc.pointer("/metadata/ownerReferences").is_none());
    }

    fn with_claims(api: &ApiState, policy: Value) -> Value {
        let set = sts(json!({
            "replicas": 3,
            "persistentVolumeClaimRetentionPolicy": policy,
            "volumeClaimTemplates": [{"metadata": {"name": "data"}, "spec": {}}]
        }));
        let created = api.create_object("apps", "statefulsets", Some("default"), set).unwrap();
        settle(api);
        created
    }

    fn claim(api: &ApiState, ord: i64) -> Option<Value> {
        api.get_object("", "persistentvolumeclaims", "default", &format!("data-web-{ord}"))
    }

    fn collect(api: &ApiState, owner: &Value) {
        let deleted = BTreeMap::from([("default".into(), [util::uid(owner)].into_iter().collect())]);
        assert!(super::super::gc::collect(api, &deleted).is_empty());
        // Run the actual storage protection controller after GC issues its
        // delete. A claim in use must remain protected.
        for pvc in api.store().list("", "persistentvolumeclaims", Some("default")).0 {
            if util::is_deleting(&pvc) {
                super::super::local_volume::reconcile_claim(api, "default", &util::name(&pvc)).unwrap();
            }
        }
    }

    #[test]
    fn claim_retention_distinguishes_scale_down_from_set_deletion() {
        for scaled in ["Delete", "Retain"] {
            for deleted in ["Delete", "Retain"] {
                let api = api();
                let set = with_claims(&api, json!({"whenScaled": scaled, "whenDeleted": deleted}));
                let removed = pod(&api, "web-2");
                set_spec(&api, |s| s["replicas"] = json!(2));
                reconcile(&api, "default", "web").unwrap();
                let pvc = claim(&api, 2).unwrap();
                assert!(!util::is_deleting(&pvc));
                assert_eq!(util::controlled_by(&pvc, &util::uid(&removed)), scaled == "Delete");
                assert_eq!(util::controlled_by(&pvc, &util::uid(&set)), scaled == "Retain" && deleted == "Delete");
                collect(&api, &removed);
                assert_eq!(claim(&api, 2).is_none(), scaled == "Delete");
                assert!(claim(&api, 1).is_some());
                api.delete_named("apps", "statefulsets", "default", "web").unwrap();
                collect(&api, &set);
                assert_eq!(claim(&api, 1).is_none(), deleted == "Delete");
                assert_eq!(claim(&api, 2).is_none(), scaled == "Delete" || deleted == "Delete");
            }
        }
    }

    #[test]
    fn adopted_pod_claim_waits_for_gc_on_rapid_scale_up() {
        let api = api();
        with_claims(&api, json!({"whenScaled": "Delete"}));
        let mut orphan = pod(&api, "web-2");
        orphan["metadata"]["ownerReferences"] = json!([]);
        let removed = api.update_object("", "pods", orphan).unwrap();
        let old = claim(&api, 2).unwrap();
        set_spec(&api, |s| s["replicas"] = json!(1));
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0", "web-1"]);
        assert!(util::controlled_by(&claim(&api, 2).unwrap(), &util::uid(&removed)));
        set_spec(&api, |s| s["replicas"] = json!(3));
        assert!(reconcile(&api, "default", "web").unwrap().is_some());
        assert_eq!(pod_names(&api), ["web-0", "web-1"]);
        assert!(util::controller_of(&claim(&api, 1).unwrap()).is_none());
        collect(&api, &removed);
        settle(&api);
        assert_ne!(util::uid(&claim(&api, 2).unwrap()), util::uid(&old));
        assert_ne!(util::uid(&pod(&api, "web-2")), util::uid(&removed));
    }

    #[test]
    fn policy_changes_preserve_external_and_stale_owners() {
        let api = api();
        let set = with_claims(&api, json!({}));
        let foreign = json!({"apiVersion": "v1", "kind": "ConfigMap", "name": "other", "uid": "other", "controller": true});
        let mut shared = foreign.clone();
        shared.as_object_mut().unwrap().remove("controller");
        let mut stale = util::owner_ref(&set);
        stale["uid"] = json!("old-set");
        for (ord, owner) in [(0, &stale), (1, &shared), (2, &foreign)] {
            let mut pvc = claim(&api, ord).unwrap();
            pvc["metadata"]["ownerReferences"] = json!([owner]);
            api.update_object("", "persistentvolumeclaims", pvc).unwrap();
        }
        set_spec(&api, |s| s["persistentVolumeClaimRetentionPolicy"] = json!({"whenDeleted": "Delete", "whenScaled": "Delete"}));
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(claim(&api, 0).unwrap()["metadata"]["ownerReferences"], json!([stale]));
        assert_eq!(claim(&api, 1).unwrap()["metadata"]["ownerReferences"], json!([shared, util::owner_ref(&set)]));
        let removed = pod(&api, "web-2");
        set_spec(&api, |s| s["replicas"] = json!(2));
        reconcile(&api, "default", "web").unwrap();
        collect(&api, &removed);
        assert_eq!(claim(&api, 2).unwrap()["metadata"]["ownerReferences"], json!([foreign]));
        set_spec(&api, |s| s["persistentVolumeClaimRetentionPolicy"] = json!({}));
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(claim(&api, 1).unwrap()["metadata"]["ownerReferences"], json!([shared]));
    }

    #[test]
    fn claim_transfer_rejects_outdated_scale_and_pod_revisions() {
        let api = api();
        with_claims(&api, json!({"whenScaled": "Delete"}));
        let pod = pod(&api, "web-2");
        let set = || api.get_object("apps", "statefulsets", "default", "web").unwrap();
        set_spec(&api, |s| s["replicas"] = json!(2));
        let old = set();
        set_spec(&api, |s| s["replicas"] = json!(3));
        assert!(sync_claims(&api, &old, &pod, 2, true).unwrap_err().is_conflict());
        assert!(api.delete_current_guarded("", "pods", &pod, owner_fence(&old, None).guard).unwrap_err().is_conflict());
        set_spec(&api, |s| s["replicas"] = json!(2));
        api.delete_named("", "pods", "default", "web-2").unwrap();
        assert!(sync_claims(&api, &set(), &pod, 2, true).unwrap_err().is_conflict());
        assert!(util::controller_of(&claim(&api, 2).unwrap()).is_none());
    }

    #[test]
    fn stale_scale_down_cannot_mark_an_assigned_pod_for_deletion() -> anyhow::Result<()> {
        for grace in [0, 30] {
            let api = api();
            let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}}))?;
            util::write_status(&api, "", "nodes", &node, json!({"conditions": [{"type": "Ready", "status": "True"}]}))?;
            let mut set = sts(json!({"replicas": 1, "ordinals": {"start": 3}}));
            set["spec"]["template"]["spec"]["nodeName"] = json!("worker");
            set["spec"]["template"]["spec"]["terminationGracePeriodSeconds"] = json!(grace);
            api.create_object("apps", "statefulsets", Some("default"), set)?;
            settle(&api);
            let current = pod(&api, "web-3");
            set_spec(&api, |s| s["replicas"] = json!(0));
            let stale = api.get_object("apps", "statefulsets", "default", "web").unwrap();
            set_spec(&api, |s| s["replicas"] = json!(1));
            let deletion = api.delete_current_guarded("", "pods", &current, owner_fence(&stale, None).guard);
            assert!(deletion.unwrap_err().is_conflict());
            assert_eq!(pod(&api, "web-3"), current);
        }
        Ok(())
    }

    #[test]
    fn scales_down_from_the_highest_ordinal() {
        let api = api();
        api.create_object("apps", "statefulsets", Some("default"), sts(json!({"replicas": 3}))).unwrap();
        settle(&api);
        set_spec(&api, |s| s["replicas"] = json!(1));
        reconcile(&api, "default", "web").unwrap();
        // OrderedReady: one at a time, the highest first.
        assert_eq!(pod_names(&api), ["web-0", "web-1"]);
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0"]);
        // Status counts the pods the reconcile started with.
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(status(&api)["replicas"], 1);
    }

    #[test]
    fn replaces_failed_pods_and_removes_strays() {
        let api = api();
        let created = api.create_object("apps", "statefulsets", Some("default"), sts(json!({"replicas": 1}))).unwrap();
        settle(&api);
        let uid_before = util::uid(&pod(&api, "web-0"));
        let p = pod(&api, "web-0");
        util::write_status(&api, "", "pods", &p, json!({"phase": "Failed"})).unwrap();
        let stray = json!({"apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": "web-extra", "ownerReferences": [util::owner_ref(&created)]},
            "spec": {"containers": [{"name": "c", "image": "x"}]}});
        api.create_object("", "pods", Some("default"), stray).unwrap();
        reconcile(&api, "default", "web").unwrap();
        assert!(api.get_object("", "pods", "default", "web-extra").is_none());
        reconcile(&api, "default", "web").unwrap();
        assert_eq!(pod_names(&api), ["web-0"]);
        assert_ne!(util::uid(&pod(&api, "web-0")), uid_before);
    }

    #[test]
    fn rolling_update_stops_at_the_partition() {
        let api = api();
        api.create_object("apps", "statefulsets", Some("default"), sts(json!({"replicas": 3}))).unwrap();
        settle(&api);
        let old_revision = revision_of(&pod(&api, "web-0"));
        set_spec(&api, |s| {
            s["template"]["spec"]["containers"][0]["image"] = json!("nginx:2");
            s["updateStrategy"] = json!({"type": "RollingUpdate", "rollingUpdate": {"partition": 1}});
        });
        settle(&api);
        let image = |n: &str| s(&pod(&api, n), "/spec/containers/0/image").to_string();
        assert_eq!([image("web-0"), image("web-1"), image("web-2")], ["nginx:1", "nginx:2", "nginx:2"]);
        assert_eq!(revision_of(&pod(&api, "web-0")), old_revision);
        let st = status(&api);
        assert_eq!(st["currentRevision"], old_revision);
        assert_ne!(st["updateRevision"], old_revision);
        assert_eq!(st["updatedReplicas"], 2);
        assert_eq!(st["currentReplicas"], 1);

        // web-0, recreated below the partition, gets the old template back.
        api.delete_named("", "pods", "default", "web-0").unwrap();
        settle(&api);
        assert_eq!(image("web-0"), "nginx:1");

        // Partition 0 finishes the rollout.
        set_spec(&api, |s| s["updateStrategy"]["rollingUpdate"]["partition"] = json!(0));
        settle(&api);
        assert_eq!(image("web-0"), "nginx:2");
        let st = status(&api);
        assert_eq!(st["currentRevision"], st["updateRevision"]);
        assert_eq!(st["currentReplicas"], 3);
    }

    #[test]
    fn on_delete_leaves_old_pods_alone() {
        let api = api();
        api.create_object("apps", "statefulsets", Some("default"), sts(json!({"replicas": 2, "updateStrategy": {"type": "OnDelete"}}))).unwrap();
        settle(&api);
        set_spec(&api, |s| s["template"]["spec"]["containers"][0]["image"] = json!("nginx:2"));
        settle(&api);
        assert_eq!(s(&pod(&api, "web-1"), "/spec/containers/0/image"), "nginx:1");
        assert_eq!(status(&api)["updatedReplicas"], 0);
    }
}
