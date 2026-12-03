//! Bind filesystem CSI PVs and coordinate external provisioners and
//! attachers. The sidecars own operations on the storage system.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::util::{self, s};
use crate::kube::quantity;
use crate::kube::server::{ApiError, ApiState};

pub(crate) const GROUP: &str = "storage.k8s.io";
pub(crate) const SELECTED_NODE: &str = "volume.kubernetes.io/selected-node";
const PROVISIONER: &str = "volume.kubernetes.io/storage-provisioner";
const CLAIM_PROTECTION: &str = "kubernetes.io/pvc-protection";
const VOLUME_PROTECTION: &str = "kubernetes.io/pv-protection";
pub(crate) const POD_PROTECTION: &str = "storage.litek8s.dev/csi-pod-cleanup";
pub(crate) const NAMESPACE_PROTECTION: &str = "storage.litek8s.dev/csi-namespace-cleanup";
const EXCLUSIVE_CONSUMER: &str = "storage.litek8s.dev/csi-exclusive-consumer";

pub(crate) fn verify_disabled(store: &crate::kube::store::Store) -> anyhow::Result<()> {
    let protected = |object: &Value, finalizer: &str| {
        object
            .pointer("/metadata/finalizers")
            .and_then(Value::as_array)
            .is_some_and(|entries| entries.iter().any(|entry| entry == finalizer))
    };
    let live = store
        .list("", "persistentvolumes", None)
        .0
        .iter()
        .any(|pv| !driver(pv).is_empty() && protected(pv, VOLUME_PROTECTION))
        || store
            .list("", "persistentvolumeclaims", None)
            .0
            .iter()
            .any(|claim| {
                protected(claim, CLAIM_PROTECTION)
                    && !matches!(
                        s(
                            claim,
                            "/metadata/annotations/volume.kubernetes.io~1storage-provisioner"
                        ),
                        "" | super::misc::LOCAL_PROVISIONER
                    )
            })
        || store
            .list("", "namespaces", None)
            .0
            .iter()
            .any(|namespace| protected(namespace, NAMESPACE_PROTECTION));
    anyhow::ensure!(
        !live,
        "the cluster still has CSI claims or finalizers; finish CSI cleanup before disabling it"
    );
    Ok(())
}

pub(crate) fn protected_children(
    api: &ApiState,
    namespace: &str,
) -> Vec<crate::kube::store::ObjectKey> {
    api.store()
        .objects_in_namespace(namespace)
        .into_iter()
        .filter_map(|(key, object)| protected_child(&key, &object).then_some(key))
        .collect()
}

pub(crate) fn protected_child(key: &crate::kube::store::ObjectKey, object: &Value) -> bool {
    let finalizer = match (key.group.as_str(), key.resource.as_str()) {
        ("", "pods") => POD_PROTECTION,
        ("", "persistentvolumeclaims") => CLAIM_PROTECTION,
        _ => return false,
    };
    object
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .is_some_and(|entries| entries.iter().any(|entry| entry == finalizer))
}

pub(crate) fn reconcile_namespace(
    api: &ApiState,
    namespace: &str,
) -> Result<super::Requeue, ApiError> {
    if api
        .get_object("", "namespaces", "", namespace)
        .is_none_or(|ns| !util::is_deleting(&ns))
    {
        return Ok(None);
    }
    let mut children = protected_children(api, namespace);
    if children.is_empty() {
        return super::misc::reconcile_namespace(api, namespace);
    }
    let claims_to_delete: BTreeSet<_> = children
        .iter()
        .filter(|child| child.resource == "persistentvolumeclaims")
        .map(|child| child.name.clone())
        .collect();
    for pod in api.store().list("", "pods", Some(namespace)).0 {
        if claims(&pod).any(|name| claims_to_delete.contains(name)) {
            let key = crate::kube::store::ObjectKey::new("", "pods", namespace, &util::name(&pod));
            if !children.contains(&key) {
                children.push(key);
            }
        }
    }
    for key in children {
        if let Err(error) = api.delete_named(&key.group, &key.resource, namespace, &key.name)
            && !error.is_not_found()
        {
            return Err(error);
        }
    }
    Ok(Some(std::time::Duration::from_secs(2)))
}

pub(crate) fn claims(pod: &Value) -> impl Iterator<Item = &str> {
    pod.pointer("/spec/volumes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            v.pointer("/persistentVolumeClaim/claimName")
                .and_then(Value::as_str)
        })
}

pub(crate) fn pod_protected(pod: &Value) -> bool {
    pod.pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .is_some_and(|finalizers| finalizers.iter().any(|entry| entry == POD_PROTECTION))
}

pub(crate) fn uses_volume(pod: &Value, claim: &str) -> bool {
    (util::is_active(pod) || pod_protected(pod)) && assigned_consumer(pod, claim)
}

fn assigned_consumer(pod: &Value, claim: &str) -> bool {
    !s(pod, "/spec/nodeName").is_empty() && claims(pod).any(|name| name == claim)
}

pub(crate) fn read_write_once_pod(volume: &Value) -> bool {
    volume
        .pointer("/spec/accessModes")
        .and_then(Value::as_array)
        .is_some_and(|modes| modes.iter().any(|mode| mode == "ReadWriteOncePod"))
}

pub(crate) fn exclusive_consumer(volume: &Value) -> &str {
    s(
        volume,
        "/metadata/annotations/storage.litek8s.dev~1csi-exclusive-consumer",
    )
}

pub(crate) fn driver(pv: &Value) -> &str {
    s(pv, "/spec/csi/driver")
}

pub(crate) fn has_csi_source(pv: &Value) -> bool {
    pv.pointer("/spec/csi").is_some_and(Value::is_object)
}

pub(crate) fn driver_on_node(api: &ApiState, node: &str, driver: &str) -> bool {
    api.get_object(GROUP, "csinodes", "", node)
        .and_then(|object| {
            object
                .pointer("/spec/drivers")
                .and_then(Value::as_array)
                .map(|drivers| drivers.iter().any(|entry| s(entry, "/name") == driver))
        })
        .unwrap_or(false)
}

pub(crate) fn attach_required(api: &ApiState, driver: &str) -> bool {
    api.get_object(GROUP, "csidrivers", "", driver)
        .is_none_or(|d| d.pointer("/spec/attachRequired").and_then(Value::as_bool) != Some(false))
}

pub(crate) fn attachment_name(pv: &str, driver: &str, node: &str) -> String {
    let hash = Sha256::digest(format!("{pv}\0{driver}\0{node}"));
    format!("csi-{}", hex::encode(hash))
}

pub(crate) fn selected_node(claim: &Value) -> &str {
    s(
        claim,
        "/metadata/annotations/volume.kubernetes.io~1selected-node",
    )
}

pub(crate) fn class(api: &ApiState, claim: &Value) -> Option<Value> {
    api.get_object(
        GROUP,
        "storageclasses",
        "",
        s(claim, "/spec/storageClassName"),
    )
}

pub(crate) fn external_class(class: &Value) -> bool {
    !matches!(
        s(class, "/provisioner"),
        "" | "kubernetes.io/no-provisioner" | super::misc::LOCAL_PROVISIONER
    )
}

pub(crate) fn choose_node(api: &ApiState, claim: &Value, node: &str) -> Result<(), ApiError> {
    if selected_node(claim).is_empty() {
        let mut claim = claim.clone();
        set_annotation(&mut claim, SELECTED_NODE, node);
        api.update_object("", "persistentvolumeclaims", claim)?;
    }
    Ok(())
}

fn set_annotation(obj: &mut Value, key: &str, value: &str) {
    let annotations = obj["metadata"]
        .as_object_mut()
        .unwrap()
        .entry("annotations")
        .or_insert_with(|| json!({}));
    annotations[key] = json!(value);
}

/// Return a matching pre-bound or available CSI PV. Pre-bound PVs take
/// precedence over free PVs, including those made by external-provisioner.
pub(crate) fn matching_volume(
    api: &ApiState,
    claim: &Value,
    node: Option<&Value>,
) -> Option<Value> {
    if s(claim, "/spec/volumeMode") == "Block" {
        return None;
    }
    let requested = s(claim, "/spec/volumeName");
    let (ns, name) = util::ns_name(claim);
    let uid = util::uid(claim);
    let want = claim
        .pointer("/spec/resources/requests/storage")
        .and_then(quantity::milli_of)
        .unwrap_or(0);
    let modes = claim.pointer("/spec/accessModes").and_then(Value::as_array);
    let selector =
        crate::kube::selector::LabelSelector::from_object(claim.pointer("/spec/selector"))
            .unwrap_or_default();
    api.store()
        .list("", "persistentvolumes", None)
        .0
        .into_iter()
        .filter_map(|pv| {
            if driver(&pv).is_empty()
                || util::is_deleting(&pv)
                || s(&pv, "/spec/volumeMode") == "Block"
                || (!requested.is_empty() && util::name(&pv) != requested)
                || s(&pv, "/spec/storageClassName") != s(claim, "/spec/storageClassName")
                || node.is_some_and(|n| !super::scheduler::volume_fits_node(&pv, n))
            {
                return None;
            }
            let claim_ref = pv.pointer("/spec/claimRef").filter(|r| r.is_object());
            let prebound = claim_ref.is_some_and(|r| {
                s(r, "/namespace") == ns
                    && s(r, "/name") == name
                    && (s(r, "/uid").is_empty() || s(r, "/uid") == uid)
            });
            if claim_ref.is_some() && !prebound {
                return None;
            }
            let capacity = pv
                .pointer("/spec/capacity/storage")
                .and_then(quantity::milli_of)
                .unwrap_or(0);
            let volume_modes = pv.pointer("/spec/accessModes").and_then(Value::as_array);
            if capacity < want
                || modes
                    .is_some_and(|m| volume_modes.is_none_or(|v| !m.iter().all(|x| v.contains(x))))
                || !selector.matches(&pv)
            {
                return None;
            }
            Some((!prebound, capacity, util::name(&pv), pv))
        })
        .min_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)))
        .map(|(_, _, _, pv)| pv)
}

pub(crate) fn bind(api: &ApiState, claim: &Value, mut pv: Value) -> Result<(), ApiError> {
    if s(claim, "/spec/volumeMode") == "Block" || s(&pv, "/spec/volumeMode") == "Block" {
        return Err(ApiError::bad_request(
            "CSI raw block volumes are unsupported",
        ));
    }
    let (ns, name) = util::ns_name(claim);
    let pv_name = util::name(&pv);
    let reference = json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "namespace": ns, "name": name, "uid": util::uid(claim)});
    if pv.pointer("/spec/claimRef") != Some(&reference) {
        pv["spec"]["claimRef"] = reference;
        pv = api.update_object("", "persistentvolumes", pv)?;
    }
    pv = protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, true)?;
    util::write_status(api, "", "persistentvolumes", &pv, json!({"phase": "Bound"}))?;

    let mut bound = claim.clone();
    bound["spec"]["volumeName"] = json!(pv_name);
    set_annotation(&mut bound, "pv.kubernetes.io/bind-completed", "yes");
    set_annotation(&mut bound, "pv.kubernetes.io/bound-by-controller", "yes");
    bound = update_if_changed(api, "persistentvolumeclaims", claim, bound)?;
    bound = protect(api, "persistentvolumeclaims", bound, CLAIM_PROTECTION, true)?;
    let mut status = bound.get("status").cloned().unwrap_or_else(|| json!({}));
    if status["phase"] != "Bound" {
        status["capacity"] = pv["spec"]["capacity"].clone();
    }
    status["phase"] = json!("Bound");
    status["accessModes"] = pv["spec"]["accessModes"].clone();
    util::write_status(api, "", "persistentvolumeclaims", &bound, status)
}

pub(crate) fn supports_node_expansion(volume: &Value) -> bool {
    s(volume, "/spec/volumeMode") != "Block"
        && volume.pointer("/spec/csi/readOnly") != Some(&Value::Bool(true))
        && volume.pointer("/spec/accessModes").and_then(Value::as_array).is_some_and(|modes| {
            !modes.is_empty()
                && modes.iter().all(|mode| matches!(mode.as_str(), Some("ReadWriteOnce" | "ReadWriteOncePod")))
        })
}

/// Enforce the StorageClass opt-in before the external resizer sees a larger
/// CSI claim request. A bound claim may be reduced above its recorded
/// capacity. A claim that is not bound cannot shrink.
pub(crate) fn validate_resize(
    api: &ApiState,
    old: &Value,
    new: &Value,
) -> Result<(), &'static str> {
    const REQUEST: &str = "/spec/resources/requests/storage";
    let old_raw = old.pointer(REQUEST);
    let new_raw = new.pointer(REQUEST);
    if old_raw == new_raw {
        return Ok(());
    }
    let old_class = class(api, old);
    let volume = api.get_object("", "persistentvolumes", "", s(old, "/spec/volumeName"));
    let is_csi = volume.as_ref().map_or_else(
        || old_class.as_ref().is_some_and(external_class),
        |pv| !driver(pv).is_empty(),
    );
    if !is_csi {
        return Ok(());
    }
    use std::cmp::Ordering;
    let requested = new_raw.filter(|size| quantity::cmp_exact(size, &json!("0")) == Some(Ordering::Greater))
        .ok_or("CSI claims require a positive storage request")?;
    let order = old_raw.map_or(Some(Ordering::Greater), |previous| quantity::cmp_exact(requested, previous))
        .ok_or("CSI storage request is invalid")?;
    if order == Ordering::Equal {
        return Ok(());
    }
    if s(old, "/status/phase") != "Bound" {
        return Err("only bound CSI claims can be expanded");
    }
    if !supports_node_expansion(new) || volume.as_ref().is_some_and(|pv| !supports_node_expansion(pv)) {
        return Err("CSI expansion requires a writable ReadWriteOnce or ReadWriteOncePod filesystem");
    }
    if order == Ordering::Greater {
        if s(old, "/spec/storageClassName") != s(new, "/spec/storageClassName")
            || !old_class.is_some_and(|class| class["allowVolumeExpansion"] == true)
        {
            return Err("the StorageClass must allow volume expansion");
        }
    } else if old.pointer("/status/capacity/storage").and_then(|size| quantity::cmp_exact(requested, size)) != Some(Ordering::Greater) {
        return Err("the storage request must be greater than the current capacity");
    }
    Ok(())
}

fn update_if_changed(
    api: &ApiState,
    resource: &str,
    old: &Value,
    new: Value,
) -> Result<Value, ApiError> {
    if old == &new {
        Ok(new)
    } else {
        api.update_object("", resource, new)
    }
}

fn protect(
    api: &ApiState,
    resource: &str,
    mut object: Value,
    name: &str,
    enabled: bool,
) -> Result<Value, ApiError> {
    let mut finalizers = object
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let had = finalizers.iter().any(|f| f == name);
    if had == enabled {
        return Ok(object);
    }
    finalizers.retain(|f| f != name);
    if enabled {
        finalizers.push(json!(name));
    }
    object["metadata"]["finalizers"] = json!(finalizers);
    api.update_object("", resource, object)
}

pub(crate) fn reconcile_claim(
    api: &ApiState,
    ns: &str,
    name: &str,
) -> Result<super::Requeue, ApiError> {
    let Some(mut claim) = api.get_object("", "persistentvolumeclaims", ns, name) else {
        return Ok(None);
    };
    let protected = claim
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .is_some_and(|finalizers| finalizers.iter().any(|f| f == CLAIM_PROTECTION));
    if util::is_deleting(&claim) {
        // The finalizer can be persisted before the provisioner annotation.
        // Keep it while an assigned Pod is still using the claim or stopping.
        if protected
            && !api.store().list("", "pods", Some(ns)).0.iter().any(|pod| {
                uses_volume(pod, name)
                    || (assigned_consumer(pod, name)
                        && util::i(pod, "/metadata/deletionGracePeriodSeconds")
                            .is_some_and(|grace| grace > 0))
            })
        {
            protect(
                api,
                "persistentvolumeclaims",
                claim,
                CLAIM_PROTECTION,
                false,
            )?;
        }
        return Ok(None);
    }

    let volume = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"));
    if volume
        .as_ref()
        .is_some_and(|pv| !has_csi_source(pv) && util::claim_bound_to_volume(&claim, pv))
    {
        return Ok(None);
    }
    let explicitly_csi = volume.as_ref().is_some_and(has_csi_source);
    let class = class(api, &claim).filter(external_class);
    if class.is_none()
        && !explicitly_csi
        && !protected
        && matching_volume(api, &claim, None).is_none()
    {
        return Ok(None);
    }
    claim = protect(api, "persistentvolumeclaims", claim, CLAIM_PROTECTION, true)?;
    if let Some(class) = class {
        let provisioner = s(&class, "/provisioner");
        let mut annotated = claim.clone();
        set_annotation(&mut annotated, PROVISIONER, provisioner);
        claim = update_if_changed(api, "persistentvolumeclaims", &claim, annotated)?;
        if s(&class, "/volumeBindingMode") == "WaitForFirstConsumer"
            && selected_node(&claim).is_empty()
            && !explicitly_csi
        {
            return Ok(None);
        }
    }
    let node = api.get_object("", "nodes", "", selected_node(&claim));
    if let Some(pv) = matching_volume(api, &claim, node.as_ref()) {
        bind(api, &claim, pv)?;
    }
    Ok(None)
}

pub(crate) fn reconcile_volume(api: &ApiState, name: &str) -> Result<super::Requeue, ApiError> {
    let Some(mut pv) = api.get_object("", "persistentvolumes", "", name) else {
        return Ok(None);
    };
    let driver = driver(&pv).to_string();
    if driver.is_empty() {
        return Ok(None);
    }
    let (ns, claim_name, uid) = (
        s(&pv, "/spec/claimRef/namespace").to_owned(),
        s(&pv, "/spec/claimRef/name").to_owned(),
        s(&pv, "/spec/claimRef/uid").to_owned(),
    );
    let claim = api
        .get_object("", "persistentvolumeclaims", &ns, &claim_name)
        .filter(|c| {
            let volume = s(c, "/spec/volumeName");
            (uid.is_empty() || util::uid(c) == uid) && (volume.is_empty() || volume == name)
        });
    // Binding reserves the PV before updating the PVC. A conflict updating
    // the claim leaves a live reservation for reconcile_claim to finish.
    let bound = claim
        .as_ref()
        .is_some_and(|claim| s(claim, "/spec/volumeName") == name);
    let pods = api.store().list("", "pods", Some(&ns)).0;
    let mut consumers: Vec<_> = pods
        .iter()
        .filter(|pod| (bound || pod_protected(pod)) && uses_volume(pod, &claim_name))
        .collect();
    if read_write_once_pod(&pv) || claim.as_ref().is_some_and(read_write_once_pod) {
        let saved = exclusive_consumer(&pv);
        let consumer = consumers
            .iter()
            .copied()
            .find(|pod| util::uid(pod) == saved)
            .or_else(|| {
                consumers.iter().copied().min_by_key(|pod| {
                    (
                        s(pod, "/metadata/creationTimestamp"),
                        s(pod, "/metadata/uid"),
                    )
                })
            });
        let owner = consumer.map(util::uid).unwrap_or_default();
        if saved != owner {
            // Publish checks this persisted reservation, including for Pods
            // whose nodeName was assigned outside the scheduler.
            set_annotation(&mut pv, EXCLUSIVE_CONSUMER, &owner);
            pv = api.update_object("", "persistentvolumes", pv)?;
        }
        consumers.retain(|pod| util::uid(pod) == owner);
    }
    let mut desired = BTreeSet::new();
    for pod in consumers {
        if bound && util::is_active(pod) {
            protect(api, "pods", pod.clone(), POD_PROTECTION, true)?;
        }
        desired.insert(s(pod, "/spec/nodeName"));
    }
    let mut current: BTreeMap<String, Value> = api
        .store()
        .list(GROUP, "volumeattachments", None)
        .0
        .into_iter()
        .filter(|a| {
            s(a, "/spec/source/persistentVolumeName") == name && s(a, "/spec/attacher") == driver
        })
        .map(|a| (s(&a, "/spec/nodeName").to_owned(), a))
        .collect();

    for (node, attachment) in &current {
        // A terminal or deleting Pod holds the attachment until its
        // agent confirms it released the published mounts.
        if !desired.contains(node.as_str()) && !util::is_deleting(attachment) {
            api.delete_named(GROUP, "volumeattachments", "", &util::name(attachment))?;
        }
    }

    if bound && attach_required(api, &driver) {
        let multi_node = pv
            .pointer("/spec/accessModes")
            .and_then(Value::as_array)
            .is_some_and(|m| {
                m.iter()
                    .any(|v| v == "ReadWriteMany" || v == "ReadOnlyMany")
            });
        for node in &desired {
            if !driver_on_node(api, node, &driver)
                || current.contains_key(*node)
                || (!multi_node && !current.is_empty())
            {
                continue;
            }
            let name_key = attachment_name(name, &driver, node);
            let attachment = api.create_object(GROUP, "volumeattachments", None, json!({
                "apiVersion": "storage.k8s.io/v1", "kind": "VolumeAttachment", "metadata": {"name": name_key},
                "spec": {"attacher": driver, "nodeName": node, "source": {"persistentVolumeName": name}},
            }))?;
            current.insert((*node).into(), attachment);
        }
    } else if claim.is_none() && !uid.is_empty() && desired.is_empty() && current.is_empty() {
        pv = protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, false)?;
        if s(&pv, "/status/phase") != "Released" {
            util::write_status(
                api,
                "",
                "persistentvolumes",
                &pv,
                json!({"phase": "Released"}),
            )?;
        }
        // Keep Delete reclaim behind the sidecar's finalizer. A static PV
        // may have no external provisioner and must be retained in that case.
        if s(&pv, "/spec/persistentVolumeReclaimPolicy") == "Delete"
            && !s(
                &pv,
                "/metadata/annotations/pv.kubernetes.io~1provisioned-by",
            )
            .is_empty()
            && pv
                .pointer("/metadata/finalizers")
                .and_then(Value::as_array)
                .is_some_and(|f| {
                    f.iter()
                        .any(|f| f == "external-provisioner.volume.kubernetes.io/finalizer")
                })
            && !util::is_deleting(&pv)
        {
            api.delete_named("", "persistentvolumes", "", name)?;
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csi_claim_reconcile_respects_a_bound_non_csi_source() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object(
            GROUP,
            "storageclasses",
            None,
            json!({
                "metadata": {"name": "external"},
                "provisioner": "test.csi",
                "volumeBindingMode": "WaitForFirstConsumer"
            }),
        )?;
        let claim = api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "local-data", "annotations": {"pv.kubernetes.io/bind-completed": "yes"}},
                "spec": {
                    "storageClassName": "external", "volumeName": "local-disk",
                    "accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}
                }
            }),
        )?;
        api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "local-disk"},
            "spec": {
                "storageClassName": "external", "local": {"path": "/volumes/data"},
                "claimRef": {"namespace": "default", "name": "local-data", "uid": util::uid(&claim)},
                "capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"]
            }
        }))?;
        let get_claim = || api.get_object("", "persistentvolumeclaims", "default", "local-data");
        reconcile_claim(&api, "default", "local-data")?;
        let mut pending = get_claim().unwrap();
        assert_ne!(s(&pending, "/status/phase"), "Bound");
        assert_eq!(
            s(
                &pending,
                "/metadata/annotations/volume.kubernetes.io~1storage-provisioner"
            ),
            "test.csi"
        );

        // A completed local binding no longer needs the CSI class. A claim
        // can retain protection even when its provisioner annotation is absent.
        pending["metadata"]["annotations"]
            .as_object_mut()
            .unwrap()
            .remove(PROVISIONER);
        let claim = api.update_object("", "persistentvolumeclaims", pending)?;
        util::write_status(
            &api,
            "",
            "persistentvolumeclaims",
            &claim,
            json!({"phase": "Bound"}),
        )?;
        let bound = get_claim().unwrap();
        reconcile_claim(&api, "default", "local-data")?;
        assert_eq!(get_claim(), Some(bound));

        api.delete_named("", "persistentvolumeclaims", "default", "local-data")?;
        assert!(get_claim().is_some());
        reconcile_claim(&api, "default", "local-data")?;
        assert!(get_claim().is_none());
        Ok(())
    }

    fn claim_and_volume(api: &ApiState, mode: &str) -> anyhow::Result<(Value, Value)> {
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data"},
            "spec": {"storageClassName": "", "accessModes": [mode], "resources": {"requests": {"storage": "1Gi"}}}
        }))?;
        let pv = api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {
                    "name": "disk",
                    "annotations": {"pv.kubernetes.io/provisioned-by": "test.csi"},
                    "finalizers": ["external-provisioner.volume.kubernetes.io/finalizer"]
                },
                "spec": {
                    "claimRef": {"name": "data", "namespace": "default", "uid": util::uid(&claim)},
                    "accessModes": [mode],
                    "capacity": {"storage": "1Gi"},
                    "persistentVolumeReclaimPolicy": "Delete",
                    "csi": {"driver": "test.csi", "volumeHandle": "volume"}
                }
            }),
        )?;
        Ok((claim, pv))
    }

    #[test]
    fn csi_expand_requires_bound_claim_and_storage_class_opt_in() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let mut class = api.create_object(
            GROUP,
            "storageclasses",
            None,
            json!({
                "metadata": {"name": "external"}, "provisioner": "test.csi",
            }),
        )?;
        let (mut claim, _) = claim_and_volume(&api, "ReadWriteOnce")?;
        claim["spec"]["storageClassName"] = json!("external");
        let mut new = claim.clone();
        new["spec"]["resources"]["requests"]["storage"] = json!("2Gi");
        assert!(validate_resize(&api, &claim, &new).is_err());
        claim["status"] = json!({"phase": "Bound", "capacity": {"storage": "1Gi"}});
        assert!(validate_resize(&api, &claim, &new).is_err());
        class["allowVolumeExpansion"] = json!(true);
        api.update_object(GROUP, "storageclasses", class)?;
        assert!(validate_resize(&api, &claim, &new).is_ok());
        new["status"] = claim["status"].clone();
        assert!(validate_resize(&api, &new, &claim).is_err());
        claim["spec"]["resources"]["requests"]["storage"] = json!("1536Mi");
        assert!(validate_resize(&api, &new, &claim).is_ok());
        Ok(())
    }

    #[test]
    fn csi_resize_admission_keeps_exact_sizes_and_bound_recovery() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let mut class = api.create_object(
            GROUP,
            "storageclasses",
            None,
            json!({"metadata": {"name": "external"}, "provisioner": "test.csi"}),
        )?;
        let (mut claim, _) = claim_and_volume(&api, "ReadWriteOnce")?;
        claim["spec"]["storageClassName"] = json!("external");
        let mut pending_smaller = claim.clone();
        pending_smaller["spec"]["resources"]["requests"]["storage"] = json!("512Mi");
        assert!(validate_resize(&api, &claim, &pending_smaller).is_err());
        let mut padded = claim.clone();
        padded["spec"]["resources"]["requests"]["storage"] = json!("1.0000000000000000000000000000000Gi");
        let mut padded_larger = padded.clone();
        padded_larger["spec"]["resources"]["requests"]["storage"] = json!("2.0000000000000000000000000000000Gi");
        assert_eq!(validate_resize(&api, &padded, &padded_larger), Err("only bound CSI claims can be expanded"));

        claim["status"] = json!({"phase": "Bound", "capacity": {"storage": "1Gi"}});
        let mut low = claim.clone();
        low["spec"]["resources"]["requests"]["storage"] = json!("9007199254740992");
        let mut high = low.clone();
        high["spec"]["resources"]["requests"]["storage"] = json!("9007199254740993");
        assert!(validate_resize(&api, &low, &high).is_err());
        class["allowVolumeExpansion"] = json!(true);
        api.update_object(GROUP, "storageclasses", class)?;
        assert!(validate_resize(&api, &low, &high).is_ok());
        assert!(validate_resize(&api, &high, &high).is_ok());

        let mut requested = claim.clone();
        requested["spec"]["resources"]["requests"]["storage"] = json!("2Gi");
        requested["status"] = json!({"phase": "Bound", "capacity": {"storage": "1Gi"}});
        let mut above = requested.clone();
        above["spec"]["resources"]["requests"]["storage"] = json!("1536Mi");
        let mut floor = requested.clone();
        floor["spec"]["resources"]["requests"]["storage"] = json!("1Gi");
        assert!(validate_resize(&api, &requested, &above).is_ok());
        assert!(validate_resize(&api, &requested, &floor).is_err());
        let mut pending = requested.clone();
        pending["status"] = json!({"phase": "Pending"});
        let mut pending_above = above.clone();
        pending_above["status"] = json!({"phase": "Pending"});
        assert!(validate_resize(&api, &pending, &pending_above).is_err());

        let mut shared = claim.clone();
        shared["spec"]["accessModes"] = json!(["ReadWriteMany"]);
        let mut bigger_shared = shared.clone();
        bigger_shared["spec"]["resources"]["requests"]["storage"] = json!("2Gi");
        assert_eq!(validate_resize(&api, &shared, &bigger_shared),
            Err("CSI expansion requires a writable ReadWriteOnce or ReadWriteOncePod filesystem"));
        assert!(validate_resize(&api, &shared, &shared).is_ok());
        for mode in ["ReadWriteMany", "ReadOnlyMany", "ReadWriteOnce"] {
            let mut unsupported = requested.clone();
            unsupported["spec"]["accessModes"] = json!([mode]);
            if mode == "ReadWriteOnce" {
                unsupported["spec"]["volumeMode"] = json!("Block");
            }
            let mut reduced = unsupported.clone();
            reduced["spec"]["resources"]["requests"]["storage"] = json!("1536Mi");
            assert_eq!(validate_resize(&api, &unsupported, &reduced),
                Err("CSI expansion requires a writable ReadWriteOnce or ReadWriteOncePod filesystem"));
        }
        Ok(())
    }

    #[test]
    fn reconcile_preserves_resizer_allocation_and_confirmed_capacity() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        let claim = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        let status = json!({
            "phase": "Bound",
            "accessModes": ["ReadWriteOnce"],
            "capacity": {"storage": "1Gi"},
            "allocatedResources": {"storage": "2Gi"},
            "allocatedResourceStatuses": {"storage": "NodeResizePending"},
            "conditions": [
                {"type": "FileSystemResizePending", "status": "True"},
                {"type": "Resizing", "status": "True"}
            ]
        });
        util::write_status(&api, "", "persistentvolumeclaims", &claim, status)?;
        let mut pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        pv["spec"]["capacity"]["storage"] = json!("4Gi");
        api.update_object("", "persistentvolumes", pv)?;
        reconcile_claim(&api, "default", "data")?;
        let status = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap()["status"]
            .clone();
        assert_eq!(status["capacity"]["storage"], "1Gi");
        assert_eq!(status["allocatedResources"]["storage"], "2Gi");
        assert_eq!(status["allocatedResourceStatuses"]["storage"], "NodeResizePending");
        assert!(status["conditions"].as_array().unwrap().iter().any(|c| c["type"] == "Resizing"));
        Ok(())
    }

    #[test]
    fn interrupted_binding_does_not_reclaim_the_reserved_volume() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        // The PV reservation survived, while the PVC write has not succeeded.
        reconcile_volume(&api, "disk")?;
        let live = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert_eq!(live, pv);
        reconcile_claim(&api, "default", "data")?;
        let bound = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        assert_eq!(util::uid(&bound), util::uid(&claim));
        assert_eq!(bound["spec"]["volumeName"], "disk");
        assert_eq!(bound["status"]["phase"], "Bound");
        Ok(())
    }

    #[test]
    fn exclusive_volume_move_waits_for_confirmed_terminal_pod_cleanup() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOncePod")?;
        bind(&api, &claim, pv)?;
        let pod = |name, node| {
            api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {
                "nodeName": node,
                "containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]
            }
        }))
        };
        let first = pod("first", "node-a")?;
        reconcile_volume(&api, "disk")?;
        let second = pod("second", "node-b")?;
        let get = |name| api.get_object("", "pods", "default", name).unwrap();
        let owner = || {
            exclusive_consumer(&api.get_object("", "persistentvolumes", "", "disk").unwrap())
                .to_owned()
        };
        let mut terminal = get("first");
        terminal["status"]["phase"] = json!("Succeeded");
        api.update_status("", "pods", terminal)?;
        api.finish_pod_deletion("node-a", "default", "first", &util::uid(&first), false);
        reconcile_volume(&api, "disk")?;
        assert_eq!(owner(), util::uid(&first));
        assert!(pod_protected(&get("first")));
        assert!(!pod_protected(&get("second")));
        api.finish_pod_deletion("node-a", "default", "first", &util::uid(&first), true);
        reconcile_volume(&api, "disk")?;
        assert_eq!(owner(), util::uid(&second));
        assert!(!pod_protected(&get("first")));
        assert!(pod_protected(&get("second")));
        assert_eq!(get("first")["status"]["phase"], "Succeeded");
        Ok(())
    }
}
