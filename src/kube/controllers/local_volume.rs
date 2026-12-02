//! Binding and reclaim of bundled node-local volumes. A Delete PV remains
//! in the store until the owning node confirms removal of its runtime volume.

use std::time::Duration;

use serde_json::{Value, json};

use super::csi::{CLAIM_PROTECTION, VOLUME_PROTECTION, protect};
use super::util::{self, s};
use crate::kube::quantity;
use crate::kube::server::{ApiError, ApiState};

pub(crate) const PROVISIONER: &str = "litek8s.dev/local-path";
pub(crate) const NAMESPACE_PROTECTION: &str = "storage.litek8s.dev/local-volume-namespace-cleanup";
pub(crate) const RECLAIM_FINALIZER: &str = "storage.litek8s.dev/local-volume-reclaim";

fn provisioner(pv: &Value) -> &str {
    s(pv, "/metadata/annotations/pv.kubernetes.io~1provisioned-by")
}

pub(super) fn is_local(pv: &Value) -> bool {
    (pv.pointer("/spec/local").is_some_and(Value::is_object)
        || pv.pointer("/spec/hostPath").is_some_and(Value::is_object))
        && pv.pointer("/spec/csi").is_none_or(Value::is_null)
        && matches!(provisioner(pv), "" | PROVISIONER)
}

/// Older bundled volumes, including manually re-created moves, can lack
/// the provisioner annotation. Their generated path identifies the source.
pub(crate) fn managed_node(pv: &Value) -> Option<&str> {
    let path = s(pv, "/spec/local/path");
    if path.is_empty()
        || !is_local(pv)
        || path.strip_prefix("/var/lib/litek8s/volumes/") != Some(s(pv, "/metadata/name"))
    {
        return None;
    }
    let terms = pv
        .pointer("/spec/nodeAffinity/required/nodeSelectorTerms")?
        .as_array()?;
    let [term] = terms.as_slice() else {
        return None;
    };
    let [expression] = term.get("matchExpressions")?.as_array()?.as_slice() else {
        return None;
    };
    if s(expression, "/key") != "kubernetes.io/hostname"
        || s(expression, "/operator") != "In"
        || term
            .get("matchFields")
            .and_then(Value::as_array)
            .is_some_and(|fields| !fields.is_empty())
    {
        return None;
    }
    let [node] = expression.get("values")?.as_array()?.as_slice() else {
        return None;
    };
    node.as_str().filter(|node| !node.is_empty())
}

pub(crate) fn has_finalizer(obj: &Value, finalizer: &str) -> bool {
    obj.pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .is_some_and(|entries| entries.iter().any(|entry| entry == finalizer))
}

pub(crate) fn default_finalizers(pv: &mut Value) {
    if managed_node(pv).is_none() {
        return;
    }
    let entries = pv["metadata"]
        .as_object_mut()
        .unwrap()
        .entry("finalizers")
        .or_insert_with(|| json!([]));
    if entries.is_null() {
        *entries = json!([]);
    }
    if let Some(entries) = entries.as_array_mut() {
        for finalizer in [VOLUME_PROTECTION, RECLAIM_FINALIZER] {
            if !entries.iter().any(|entry| entry == finalizer) {
                entries.push(json!(finalizer));
            }
        }
    }
}

fn reclaim_policy(pv: &Value) -> &str {
    s(pv, "/spec/persistentVolumeReclaimPolicy")
}

pub(crate) fn reclaim_requested(pv: &Value, node: &str) -> bool {
    managed_node(pv) == Some(node)
        && reclaim_policy(pv) == "Delete"
        && util::is_deleting(pv)
        && !has_finalizer(pv, VOLUME_PROTECTION)
        && has_finalizer(pv, RECLAIM_FINALIZER)
}

pub(crate) fn complete_reclaim(
    api: &ApiState,
    node: &str,
    name: &str,
    uid: &str,
) -> Result<(), ApiError> {
    if let Some(pv) = api
        .get_object("", "persistentvolumes", "", name)
        .filter(|pv| s(pv, "/metadata/uid") == uid && reclaim_requested(pv, node))
    {
        protect(api, "persistentvolumes", pv, RECLAIM_FINALIZER, false)?;
    }
    Ok(())
}

fn claim_matches(pv: &Value, claim: &Value) -> bool {
    let reference = &pv["spec"]["claimRef"];
    reference.is_null()
        || (s(reference, "/namespace") == s(claim, "/metadata/namespace")
            && s(reference, "/name") == s(claim, "/metadata/name")
            && (s(reference, "/uid").is_empty()
                || s(reference, "/uid") == s(claim, "/metadata/uid")))
}

pub(super) fn provisioned_for(pv: &Value, claim: &Value) -> bool {
    managed_node(pv).is_some()
        && !util::is_deleting(pv)
        && !s(pv, "/spec/claimRef/uid").is_empty()
        && claim_matches(pv, claim)
}

fn fits_claim(pv: &Value, claim: &Value) -> bool {
    let want = claim
        .pointer("/spec/resources/requests/storage")
        .and_then(quantity::milli_of);
    let capacity = pv
        .pointer("/spec/capacity/storage")
        .and_then(quantity::milli_of);
    let modes = pv.pointer("/spec/accessModes").and_then(Value::as_array);
    s(pv, "/spec/storageClassName") == s(claim, "/spec/storageClassName")
        && want.is_some_and(|want| capacity.is_some_and(|capacity| capacity >= want))
        && claim
            .pointer("/spec/accessModes")
            .and_then(Value::as_array)
            .is_some_and(|want| {
                modes.is_some_and(|modes| want.iter().all(|mode| modes.contains(mode)))
            })
}

/// Finish either an explicit prebind or an interrupted local provisioning.
/// Commit the PV reservation first, so another claim cannot use those files.
pub(super) fn bind(api: &ApiState, claim: &Value, mut pv: Value) -> Result<(), ApiError> {
    let pv_name = util::name(&pv);
    let requested = s(claim, "/spec/volumeName");
    if util::is_deleting(claim)
        || util::is_deleting(&pv)
        || (!requested.is_empty() && requested != pv_name)
        || !is_local(&pv)
        || !claim_matches(&pv, claim)
        || s(&pv, "/spec/volumeMode") == "Block"
        || s(claim, "/spec/volumeMode") == "Block"
        // An explicit request for a free PV must satisfy the claim. An
        // existing matching reservation is completed as in syncUnboundClaim.
        || (pv["spec"]["claimRef"].is_null() && !fits_claim(&pv, claim))
    {
        return Ok(());
    }
    let (ns, name) = util::ns_name(claim);
    let uid = util::uid(claim);
    if s(&pv, "/spec/claimRef/uid") != uid {
        pv["spec"]["claimRef"] = json!({
            "apiVersion": "v1", "kind": "PersistentVolumeClaim",
            "namespace": ns, "name": name, "uid": uid,
        });
        pv = api.update_object("", "persistentvolumes", pv)?;
    }
    let pv = volume_phase(api, pv, "Bound")?;

    let mut bound = claim.clone();
    bound["spec"]["volumeName"] = json!(pv_name);
    let annotations = bound["metadata"]
        .as_object_mut()
        .unwrap()
        .entry("annotations")
        .or_insert_with(|| json!({}));
    annotations["pv.kubernetes.io/bind-completed"] = json!("yes");
    if requested.is_empty() {
        annotations["pv.kubernetes.io/bound-by-controller"] = json!("yes");
    }
    if let Some(node) = managed_node(&pv) {
        annotations["volume.kubernetes.io/selected-node"] = json!(node);
        annotations["volume.kubernetes.io/storage-provisioner"] = json!(PROVISIONER);
    }
    if &bound != claim {
        bound = api.update_object("", "persistentvolumeclaims", bound)?;
    }
    if managed_node(&pv).is_some() {
        bound = protect(api, "persistentvolumeclaims", bound, CLAIM_PROTECTION, true)?;
    }
    util::write_status(
        api,
        "",
        "persistentvolumeclaims",
        &bound,
        json!({
            "phase": "Bound", "accessModes": pv["spec"]["accessModes"], "capacity": pv["spec"]["capacity"],
        }),
    )
}

pub(super) fn reconcile_claim(
    api: &ApiState,
    ns: &str,
    name: &str,
) -> Result<super::Requeue, ApiError> {
    let Some(claim) = api.get_object("", "persistentvolumeclaims", ns, name) else {
        return Ok(None);
    };
    let Some(pv) = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"))
    else {
        // The claim can outlive a force-removed volume. Let its deletion finish.
        if util::is_deleting(&claim) && is_managed_claim(&claim) {
            protect(
                api,
                "persistentvolumeclaims",
                claim,
                CLAIM_PROTECTION,
                false,
            )?;
        }
        return Ok(None);
    };
    if util::is_deleting(&claim) {
        if managed_node(&pv).is_some() && !claim_in_use(api, ns, name) {
            protect(
                api,
                "persistentvolumeclaims",
                claim,
                CLAIM_PROTECTION,
                false,
            )?;
        }
    } else if s(&claim, "/status/phase") != "Bound" {
        bind(api, &claim, pv)?;
    } else if managed_node(&pv).is_some() && claim_matches(&pv, &claim) {
        protect(api, "persistentvolumeclaims", claim, CLAIM_PROTECTION, true)?;
    }
    Ok(None)
}

pub(crate) fn is_managed_claim(claim: &Value) -> bool {
    s(
        claim,
        "/metadata/annotations/volume.kubernetes.io~1storage-provisioner",
    ) == PROVISIONER
}

fn claim_in_use(api: &ApiState, ns: &str, name: &str) -> bool {
    api.store().list("", "pods", Some(ns)).0.iter().any(|pod| {
        !s(pod, "/spec/nodeName").is_empty()
            && !util::is_terminal(pod)
            && super::csi::claims(pod).any(|claim| claim == name)
    })
}

fn volume_phase(api: &ApiState, mut pv: Value, phase: &str) -> Result<Value, ApiError> {
    if s(&pv, "/status/phase") == phase {
        return Ok(pv);
    }
    pv["status"] = json!({"phase": phase});
    api.update_status("", "persistentvolumes", pv)
}

pub(super) fn reconcile_volume(api: &ApiState, name: &str) -> Result<super::Requeue, ApiError> {
    let Some(mut pv) = api
        .get_object("", "persistentvolumes", "", name)
        .filter(is_local)
    else {
        return Ok(None);
    };
    let ns = s(&pv, "/spec/claimRef/namespace").to_owned();
    let claim_name = s(&pv, "/spec/claimRef/name").to_owned();
    let uid = s(&pv, "/spec/claimRef/uid").to_owned();
    let current_claim = api.get_object("", "persistentvolumeclaims", &ns, &claim_name);
    let claim = current_claim
        .as_ref()
        .filter(|claim| claim_matches(&pv, claim));
    if !util::is_deleting(&pv) {
        // Adopt already-bound volumes and persist the deletion intent before
        // removing their API object. Do not change their name or affinity.
        if managed_node(&pv).is_some() {
            pv = protect(api, "persistentvolumes", pv, RECLAIM_FINALIZER, true)?;
            pv = protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, true)?;
        }
        if let Some(claim) = claim {
            let requested = s(claim, "/spec/volumeName");
            if requested == name
                || (requested.is_empty() && !uid.is_empty() && managed_node(&pv).is_some())
            {
                if s(claim, "/status/phase") != "Bound" {
                    bind(api, claim, pv)?;
                }
                return Ok(None);
            }
            if requested.is_empty() && uid.is_empty() {
                return Ok(None);
            }
        }
        if uid.is_empty()
            || (claim.is_some() && (managed_node(&pv).is_none() || reclaim_policy(&pv) != "Delete"))
        {
            return Ok(None);
        }
        if managed_node(&pv).is_some()
            && current_claim.is_none()
            && claim_in_use(api, &ns, &claim_name)
        {
            return Ok(Some(Duration::from_secs(5)));
        }
        if s(&pv, "/status/phase") != "Failed" {
            pv = volume_phase(api, pv, "Released")?;
        }
        if managed_node(&pv).is_some() && reclaim_policy(&pv) == "Delete" {
            api.delete_current("", "persistentvolumes", &pv)?;
        }
        return Ok(None);
    }

    // Explicit deletion is held while the original claim is bound. A
    // reservation with an empty UID does not represent a bound claim.
    if !uid.is_empty()
        && claim
            .as_ref()
            .is_some_and(|claim| s(claim, "/spec/volumeName") == name)
    {
        return Ok(None);
    }
    if managed_node(&pv).is_none() || reclaim_policy(&pv) != "Delete" {
        pv = protect(api, "persistentvolumes", pv, RECLAIM_FINALIZER, false)?;
        protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, false)?;
        return Ok(None);
    }
    if !claim_name.is_empty() && current_claim.is_none() && claim_in_use(api, &ns, &claim_name) {
        return Ok(Some(Duration::from_secs(5)));
    }
    pv = protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, false)?;
    if let Some(node) = managed_node(&pv).filter(|node| reclaim_requested(&pv, node)) {
        api.hub.reclaim_volume(node, name, s(&pv, "/metadata/uid"));
        return Ok(Some(Duration::from_secs(5)));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(dir: Option<&std::path::Path>) -> ApiState {
        ApiState::open(dir, "127.0.0.1:0".into(), false).unwrap()
    }

    fn volume(api: &ApiState, name: &str, policy: &str) -> Value {
        api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": name},
                "spec": {
                    "capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"],
                    "persistentVolumeReclaimPolicy": policy, "storageClassName": "local-path",
                    "local": {"path": format!("/var/lib/litek8s/volumes/{name}")},
                    "claimRef": {"namespace": "default", "name": "data"},
                    "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                        {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]},
                    ]}]}},
                },
            }),
        )
        .unwrap()
    }

    fn claim(api: &ApiState, volume: &str, size: &str) -> Value {
        api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "data"},
                "spec": {
                    "volumeName": volume, "storageClassName": "local-path",
                    "accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": size}},
                },
            }),
        )
        .unwrap()
    }

    fn get_pv(api: &ApiState, name: &str) -> Value {
        api.get_object("", "persistentvolumes", "", name).unwrap()
    }

    fn get_claim(api: &ApiState) -> Value {
        api.get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap()
    }

    #[test]
    fn old_volume_is_protected_when_deleted_before_controller_adoption() {
        let api = open(None);
        let mut pv = volume(&api, "original", "Delete");
        pv["metadata"]["finalizers"] = Value::Null;
        api.update_object("", "persistentvolumes", pv).unwrap();

        api.delete_named("", "persistentvolumes", "", "original")
            .unwrap();
        let deleting = get_pv(&api, "original");
        assert!(util::is_deleting(&deleting));
        assert!(has_finalizer(&deleting, VOLUME_PROTECTION));
        assert!(has_finalizer(&deleting, RECLAIM_FINALIZER));
        reconcile_volume(&api, "original").unwrap();
        assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
    }

    #[test]
    fn prebinding_checks_requirements_and_leaves_unclaimed_reservations_intact() {
        let api = open(None);
        let mut reserved = volume(&api, "replacement", "Retain");
        reconcile_volume(&api, "replacement").unwrap();
        assert_eq!(get_pv(&api, "replacement"), reserved);

        let reference = reserved["spec"]
            .as_object_mut()
            .unwrap()
            .remove("claimRef")
            .unwrap();
        reserved = api
            .update_object("", "persistentvolumes", reserved)
            .unwrap();
        let claim = claim(&api, "replacement", "2Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        assert_eq!(s(&get_claim(&api), "/status/phase"), "Pending");
        assert_eq!(s(&get_pv(&api, "replacement"), "/spec/claimRef/uid"), "");

        // Kubernetes allows a matching administrative reservation to
        // override the requirements checked when choosing a free PV.
        reserved["spec"]["claimRef"] = reference;
        api.update_object("", "persistentvolumes", reserved)
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        assert_eq!(
            s(&get_pv(&api, "replacement"), "/spec/claimRef/uid"),
            util::uid(&claim)
        );
        assert_eq!(s(&get_claim(&api), "/status/phase"), "Bound");
        assert_eq!(s(&get_claim(&api), "/status/capacity/storage"), "1Gi");
    }

    #[test]
    fn retain_releases_the_old_uid_and_does_not_bind_a_same_name_claim() {
        let api = open(None);
        volume(&api, "original", "Retain");
        let original = claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        api.delete_named("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        claim(&api, "original", "1Gi");

        reconcile_volume(&api, "original").unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        let retained = get_pv(&api, "original");
        assert_eq!(s(&retained, "/status/phase"), "Released");
        assert_eq!(s(&retained, "/spec/claimRef/uid"), util::uid(&original));
        assert_eq!(s(&get_claim(&api), "/status/phase"), "Pending");
        reconcile_volume(&api, "original").unwrap();
        assert_eq!(get_pv(&api, "original"), retained);

        api.delete_named("", "persistentvolumes", "", "original")
            .unwrap();
        reconcile_volume(&api, "original").unwrap();
        assert!(
            api.get_object("", "persistentvolumes", "", "original")
                .is_none()
        );
    }

    #[test]
    fn delete_waits_for_pod_cleanup_and_persists_until_the_owning_node_confirms() {
        let dir = tempfile::tempdir().unwrap();
        let api = open(Some(dir.path()));
        let pv = volume(&api, "original", "Delete");
        claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {
                "nodeName": "worker",
                "containers": [{"name": "consumer", "image": "busybox"}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}],
            },
        })).unwrap();
        api.delete_named("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        assert!(util::is_deleting(&get_claim(&api)));
        assert!(!util::is_deleting(&get_pv(&api, "original")));

        api.delete_current("", "pods", &pod).unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        drop(api);

        let api = open(Some(dir.path()));
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "data")
                .is_none()
        );
        reconcile_volume(&api, "original").unwrap();
        let deleting = get_pv(&api, "original");
        assert!(util::is_deleting(&deleting));
        assert_eq!(s(&deleting, "/status/phase"), "Released");
        drop(api);

        let api = open(Some(dir.path()));
        let uid = util::uid(&pv);
        assert!(reconcile_volume(&api, "original").unwrap().is_some());
        complete_reclaim(&api, "other", "original", &uid).unwrap();
        complete_reclaim(&api, "worker", "original", "stale").unwrap();
        assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
        complete_reclaim(&api, "worker", "original", &uid).unwrap();
        assert!(
            api.get_object("", "persistentvolumes", "", "original")
                .is_none()
        );
    }
}
