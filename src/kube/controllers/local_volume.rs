//! Binding and reclaim of bundled node-local volumes. A Delete PV remains
//! in the store until the owning node confirms removal of its runtime volume.

use std::path::{Component, Path};
use std::time::Duration;

use serde_json::{Value, json};

use super::csi::{CLAIM_PROTECTION, VOLUME_PROTECTION, protect};
use super::util::{self, s};
use crate::kube::quantity;
use crate::kube::server::{ApiError, ApiState};

pub(super) const NO_PROVISIONER: &str = "kubernetes.io/no-provisioner";
pub(crate) const PROVISIONER: &str = "litek8s.dev/local-path";
pub(crate) const PV_PROVISIONER: &str = "pv.kubernetes.io/provisioned-by";
pub(crate) const NAMESPACE_PROTECTION: &str = "storage.litek8s.dev/local-volume-namespace-cleanup";
pub(crate) const RECLAIM_FINALIZER: &str = "storage.litek8s.dev/local-volume-reclaim";
pub(crate) const BOUND_VOLUME_UID: &str = "storage.litek8s.dev/bound-volume-uid";
const BIND_COMPLETED: &str = "pv.kubernetes.io/bind-completed";
pub(crate) const LOCAL_BACKING: &str = "storage.litek8s.dev/local-backing";
const DECLARED_PATH: &str = "declared-path";
const LEGACY_RUNTIME: &str = "legacy-runtime";

pub(super) fn is_default_class(class: &Value) -> bool {
    let annotations = &class["metadata"]["annotations"];
    annotations["storageclass.kubernetes.io/is-default-class"] == "true"
        || annotations["storageclass.beta.kubernetes.io/is-default-class"] == "true"
}

/// Admission and later reconciliation must pick the same class. Prefer
/// the most recently created default, then the lexically first name.
pub(crate) fn default_class_name(api: &ApiState) -> Option<String> {
    api.store()
        .values(super::csi::GROUP, "storageclasses", None)
        .0
        .filter(is_default_class)
        .max_by(|left, right| {
            s(left, "/metadata/creationTimestamp")
                .cmp(s(right, "/metadata/creationTimestamp"))
                .then_with(|| s(right, "/metadata/name").cmp(s(left, "/metadata/name")))
        })
        .map(|class| s(&class, "/metadata/name").to_owned())
}

pub(crate) fn class_unspecified(claim: &Value) -> bool {
    claim["spec"]["storageClassName"].is_null()
        && claim["metadata"]["annotations"].get("volume.beta.kubernetes.io/storage-class").is_none()
}

pub(super) fn needs_default_class(claim: &Value) -> bool {
    class_unspecified(claim)
        && s(claim, "/spec/volumeName").is_empty()
        && !binding_completed(claim)
        && !util::is_deleting(claim)
}

fn provisioner(pv: &Value) -> &str {
    pv.pointer("/metadata/annotations")
        .and_then(|annotations| annotations.get(PV_PROVISIONER))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(crate) fn has_local_source(pv: &Value) -> bool {
    pv.pointer("/spec/local").is_some_and(Value::is_object)
        || pv.pointer("/spec/hostPath").is_some_and(Value::is_object)
}

pub(crate) fn is_local(pv: &Value) -> bool {
    has_local_source(pv)
        && pv.pointer("/spec/csi").is_none_or(Value::is_null)
        && matches!(provisioner(pv), "" | PROVISIONER)
}

/// Older bundled volumes, including manually re-created moves, can lack
/// the provisioner annotation. Their generated path identifies the source.
pub(crate) fn managed_node(pv: &Value) -> Option<&str> {
    if backing_choice(pv).is_some() {
        return None;
    }
    bundled_node(pv)
}

fn bundled_node(pv: &Value) -> Option<&str> {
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

fn backing_choice(pv: &Value) -> Option<&Value> {
    pv.get("metadata")?.get("annotations")?.get(LOCAL_BACKING)
}

fn static_local(pv: &Value) -> bool {
    is_local(pv)
        && pv.pointer("/spec/local").is_some_and(Value::is_object)
        && bundled_node(pv).is_none()
}

/// An unmarked PV loaded from storage may have had either backing on an
/// older agent. Only new API objects default to the declared path.
pub(crate) fn default_backing(pv: &mut Value) {
    if static_local(pv) {
        if !pv["metadata"]["annotations"].is_object() {
            pv["metadata"]["annotations"] = json!({});
        }
        pv["metadata"]["annotations"][LOCAL_BACKING] = json!(DECLARED_PATH);
    } else if let Some(annotations) = pv
        .pointer_mut("/metadata/annotations")
        .and_then(Value::as_object_mut)
    {
        annotations.remove(LOCAL_BACKING);
    }
}

pub(crate) fn backing_update_error(old: &Value, new: &Value) -> Option<&'static str> {
    let previous = backing_choice(old);
    let next = backing_choice(new);
    if let Some(previous) = previous {
        return (Some(previous) != next).then_some("a selected local backing is immutable");
    }
    if static_local(old) && bundled_node(new).is_some() {
        return Some("cannot turn a static local PV into a bundled volume");
    }
    if let Some(next) = next {
        if !static_local(old) || util::is_deleting(old) {
            return Some(
                "local backing can only be selected for an existing static local PV outside deletion",
            );
        }
        if !matches!(next.as_str(), Some(DECLARED_PATH | LEGACY_RUNTIME)) {
            return Some("choose declared-path or legacy-runtime");
        }
    }
    None
}

mod nfs;
pub(crate) use nfs::NfsExport;
use nfs::nfs_export;

mod iscsi;
pub(crate) use iscsi::{IscsiTarget, iscsi_target};

fn handles_binding(pv: &Value) -> bool {
    is_local(pv)
        || nfs_export(pv).is_some() && (filesystem(pv) || static_block(pv))
        || iscsi_target(pv).is_some()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Backing<'a> {
    Managed(&'a str),
    Nfs(NfsExport),
    Iscsi(IscsiTarget),
    LegacyRuntime,
    UnselectedLocal,
    Path {
        path: &'a str,
        host_path_type: &'a str,
    },
}

/// PersistentVolumeSpec inlines each backing source with the mutable fields.
pub(crate) fn source_fields(pv: &Value) -> impl Iterator<Item = (&String, &Value)> {
    pv.get("spec")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, value)| {
            !value.is_null()
                && !matches!(
                    key.as_str(),
                    "capacity"
                        | "accessModes"
                        | "claimRef"
                        | "persistentVolumeReclaimPolicy"
                        | "storageClassName"
                        | "mountOptions"
                        | "volumeMode"
                        | "nodeAffinity"
                        | "volumeAttributesClassName"
                )
        })
}

/// Only filesystem volumes can supply a local mount source.
pub(crate) fn backing(pv: &Value) -> Option<Backing<'_>> {
    if !filesystem(pv) {
        return None;
    }
    if let Some(export) = nfs_export(pv) {
        return Some(Backing::Nfs(export));
    }
    if let Some(target) = iscsi_target(pv) {
        return Some(Backing::Iscsi(target));
    }
    checked_source(pv)
}

// Binding never grants a filesystem source or authorizes device I/O.
fn static_block(pv: &Value) -> bool {
    volume_mode(pv) == "Block"
        && provisioner(pv).is_empty()
        && pv["spec"]["volumeAttributesClassName"].is_null()
        && (nfs_export(pv).is_some()
            || iscsi_target(pv).is_some()
            || static_local(pv)
                && !Path::new(s(pv, "/spec/local/path")).starts_with("/var/lib/litek8s/volumes")
                && matches!(checked_source(pv), Some(Backing::Path { .. })))
}

// A local path must be a direct device to participate in automatic Block selection.
fn local_block(pv: &Value) -> bool {
    static_local(pv) && static_block(pv)
        && Path::new(s(pv, "/spec/local/path")).parent() == Some(Path::new("/dev"))
}

fn prebound_block(pv: &Value, claim: &Value) -> bool {
    volume_mode(claim) == "Block"
        && static_block(pv)
        && !s(claim, "/spec/volumeName").is_empty()
        && s(claim, "/spec/volumeName") == s(pv, "/metadata/name")
        && claim["spec"]["dataSource"].is_null()
        && claim["spec"]["dataSourceRef"].is_null()
        && claim["spec"]["volumeAttributesClassName"].is_null()
        // Capacity requests can grow after a binding has been recorded.
        && ((!recorded_volume_uid(claim).is_empty() && same_volume(pv, claim)) || fits_claim(pv, claim))
}

fn checked_source(pv: &Value) -> Option<Backing<'_>> {
    let spec = pv.get("spec")?.as_object()?;
    let mut sources = source_fields(pv);
    let (kind, source) = sources.next()?;
    if sources.next().is_some() {
        return None;
    }
    // A provider's annotation governs provisioning and reclaim. The
    // declared hostPath of an already-bound PV is still a local mount.
    if kind != "hostPath" && !is_local(pv) {
        return None;
    }
    if let Some(node) = managed_node(pv) {
        return Some(Backing::Managed(node));
    }
    if kind == "local" {
        match backing_choice(pv).and_then(Value::as_str) {
            Some(DECLARED_PATH) => {}
            Some(LEGACY_RUNTIME) => return Some(Backing::LegacyRuntime),
            _ => return Some(Backing::UnselectedLocal),
        }
    }
    let path = source.get("path")?.as_str()?;
    let host_path = Path::new(path);
    if path.contains('\0')
        || !host_path.is_absolute()
        || !host_path
            .components()
            .any(|part| matches!(part, Component::Normal(_)))
        || host_path
            .components()
            .any(|part| part == Component::ParentDir)
        || spec.get("mountOptions").is_some_and(|options| {
            !options.is_null() && !options.as_array().is_some_and(Vec::is_empty)
        })
    {
        return None;
    }
    let affinity = pv
        .pointer("/spec/nodeAffinity")
        .filter(|value| !value.is_null());
    if affinity.is_some_and(|affinity| {
        affinity
            .pointer("/required/nodeSelectorTerms")
            .and_then(Value::as_array)
            .is_none_or(|terms| {
                terms.is_empty()
                    || terms.iter().any(|term| {
                        !["matchExpressions", "matchFields"].iter().any(|field| {
                            term.get(field)
                                .and_then(Value::as_array)
                                .is_some_and(|entries| !entries.is_empty())
                        })
                    })
            })
    }) {
        return None;
    }
    let host_path_type = match kind.as_str() {
        "local"
            if affinity.is_some()
                && source
                    .get("fsType")
                    .is_none_or(|value| value.is_null() || value == ""
                        || value == "ext4" && filesystem(pv) && host_path.parent() == Some(Path::new("/dev"))) =>
        {
            "Directory"
        }
        "hostPath" => match source.get("type") {
            None | Some(Value::Null) => "",
            Some(Value::String(ty)) => match ty.as_str() {
                "" | "Directory" | "DirectoryOrCreate" | "File" | "FileOrCreate" => ty,
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    };
    Some(Backing::Path {
        path,
        host_path_type,
    })
}

impl Backing<'_> {
    pub(crate) fn fits_node(&self, pv: &Value, node: &Value) -> bool {
        match self {
            Backing::Managed(owner) => {
                *owner == s(node, "/metadata/name")
                    && *owner == s(node, "/metadata/labels/kubernetes.io~1hostname")
            }
            Backing::Path { .. } | Backing::Nfs(_) | Backing::Iscsi(_) | Backing::LegacyRuntime | Backing::UnselectedLocal => {
                super::scheduler::volume_fits_node(pv, node)
            }
        }
    }
}

fn filesystem(obj: &Value) -> bool {
    volume_mode(obj) == "Filesystem"
}

pub(crate) fn volume_mode(obj: &Value) -> &str {
    match s(obj, "/spec/volumeMode") {
        "" => "Filesystem",
        mode => mode,
    }
}

pub(crate) fn has_finalizer(obj: &Value, finalizer: &str) -> bool {
    obj.pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .is_some_and(|entries| entries.iter().any(|entry| entry == finalizer))
}

pub(crate) fn default_finalizers(pv: &mut Value) {
    if managed_node(pv).is_some() {
        add_finalizers(pv, &[VOLUME_PROTECTION, RECLAIM_FINALIZER]);
    } else if backing(pv).is_some() || static_block(pv) {
        add_finalizers(pv, &[VOLUME_PROTECTION]);
    }
}

pub(crate) fn reclaim_owner_changed(old: &Value, new: &Value) -> bool {
    has_finalizer(old, RECLAIM_FINALIZER)
        && managed_node(old).is_some()
        && !matches!(provisioner(new), "" | PROVISIONER)
}

fn add_finalizers(obj: &mut Value, finalizers: &[&str]) {
    let entries = obj["metadata"]
        .as_object_mut()
        .unwrap()
        .entry("finalizers")
        .or_insert_with(|| json!([]));
    if entries.is_null() {
        *entries = json!([]);
    }
    if let Some(entries) = entries.as_array_mut() {
        for &finalizer in finalizers {
            if !entries.iter().any(|entry| entry == finalizer) {
                entries.push(json!(finalizer));
            }
        }
    }
}

fn reclaim_policy(pv: &Value) -> &str {
    s(pv, "/spec/persistentVolumeReclaimPolicy")
}

/// The deleting branch's holds: an active claim, a UID-matched claim, a
/// pre-upgrade binding that is not Lost, or a scheduled Pod.
pub(crate) fn reclaim_blocked(api: &ApiState, pv: &Value) -> bool {
    let name = s(pv, "/metadata/name");
    let ns = s(pv, "/spec/claimRef/namespace");
    let claim_name = s(pv, "/spec/claimRef/name");
    let uid = s(pv, "/spec/claimRef/uid");
    let current = if claim_name.is_empty() {
        None
    } else {
        api.get_object("", "persistentvolumeclaims", ns, claim_name)
    };
    if current
        .as_ref()
        .is_some_and(|claim| active_volume_claim(claim, name, uid))
    {
        return true;
    }
    if has_reverse_binding(api, pv) || legacy_completed_claim(api, pv) {
        return true;
    }
    pod_still_mounted(api, pv, ns, claim_name, current.as_ref())
}

pub(crate) fn persisted_reclaim_is_safe(api: &ApiState, node: &str, pv: &Value) -> bool {
    reclaim_requested(pv, node) && !reclaim_blocked(api, pv)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReclaimAction {
    Send,
    Wait,
    Drop,
}

pub(crate) fn reclaim_action(
    api: &ApiState,
    node: &str,
    pv: Option<&Value>,
    uid: &str,
) -> ReclaimAction {
    match pv {
        Some(pv) if s(pv, "/metadata/uid") == uid && persisted_reclaim_is_safe(api, node, pv) => {
            ReclaimAction::Send
        }
        Some(pv) if s(pv, "/metadata/uid") == uid && reclaim_requested(pv, node) => {
            ReclaimAction::Wait
        }
        _ => ReclaimAction::Drop,
    }
}

pub(crate) fn authorized_reclaim(api: &ApiState, node: &str, name: &str) -> Option<Value> {
    let pv = api.get_object("", "persistentvolumes", "", name)?;
    persisted_reclaim_is_safe(api, node, &pv).then_some(pv)
}

pub(crate) fn reclaim_requested(pv: &Value, node: &str) -> bool {
    managed_node(pv) == Some(node)
        && reclaim_policy(pv) == "Delete"
        && util::is_deleting(pv)
        && !has_finalizer(pv, VOLUME_PROTECTION)
        && has_finalizer(pv, RECLAIM_FINALIZER)
}

#[cfg(test)]
pub(crate) fn complete_reclaim(api: &ApiState, node: &str, name: &str, uid: &str) -> Result<(), ApiError> {
    complete_reclaim_fenced(api, node, name, uid, &Default::default())
}

pub(crate) fn complete_reclaim_fenced(
    api: &ApiState, node: &str, name: &str, uid: &str, fence: &crate::kube::store::CommitFence,
) -> Result<(), ApiError> {
    if let Some(mut pv) = api.get_object("", "persistentvolumes", "", name)
        .filter(|pv| s(pv, "/metadata/uid") == uid && reclaim_requested(pv, node))
        && super::csi::set_finalizer(&mut pv, RECLAIM_FINALIZER, false)
    {
        api.update_object_fenced("", "persistentvolumes", pv, fence.clone())?;
    }
    Ok(())
}

fn reserved_for(pv: &Value, claim: &Value) -> bool {
    let reference = &pv["spec"]["claimRef"];
    reference.is_object()
        && s(reference, "/namespace") == s(claim, "/metadata/namespace")
        && s(reference, "/name") == s(claim, "/metadata/name")
        && (s(reference, "/uid").is_empty() || s(reference, "/uid") == s(claim, "/metadata/uid"))
}

fn reserved_uid_matches(pv: &Value, claim: &Value) -> bool {
    !s(pv, "/spec/claimRef/uid").is_empty() && reserved_for(pv, claim)
}

pub(crate) fn recorded_volume_uid(claim: &Value) -> &str {
    claim
        .pointer("/metadata/annotations")
        .map_or("", |annotations| {
            annotations
                .get(BOUND_VOLUME_UID)
                .and_then(Value::as_str)
                .unwrap_or_default()
        })
}

fn same_volume(pv: &Value, claim: &Value) -> bool {
    let uid = recorded_volume_uid(claim);
    uid.is_empty() || uid == s(pv, "/metadata/uid")
}

fn has_reverse_binding(api: &ApiState, pv: &Value) -> bool {
    let name = s(pv, "/metadata/name");
    let uid = s(pv, "/metadata/uid");
    // A claim can be Lost after its PV's reservation changes and still
    // identify the original volume. Read current claims before reclaim.
    !uid.is_empty()
        && api
            .store()
            .any("", "persistentvolumeclaims", None, |claim| s(claim, "/spec/volumeName") == name && recorded_volume_uid(claim) == uid)
}

fn claim_is_lost(claim: &Value) -> bool {
    s(claim, "/status/phase") == "Lost"
}

/// A pre-upgrade binding that still owns this volume. A Lost claim has no
/// recorded PV UID, so it does not identify a replacement that reused the name.
fn legacy_active_holder(claim: &Value, pv_name: &str) -> bool {
    s(claim, "/spec/volumeName") == pv_name
        && recorded_volume_uid(claim).is_empty()
        && !claim_is_lost(claim)
        && binding_completed(claim)
}

fn active_volume_claim(claim: &Value, pv_name: &str, claim_ref_uid: &str) -> bool {
    s(claim, "/spec/volumeName") == pv_name
        && !claim_is_lost(claim)
        && (!claim_ref_uid.is_empty() || binding_completed(claim))
}

/// A completed pre-upgrade binding names this volume but has not recorded its
/// UID. Reclaim stays held until that claim is gone or adoption records the UID.
/// A stale Lost claim is not an active holder.
fn legacy_completed_claim(api: &ApiState, pv: &Value) -> bool {
    let name = s(pv, "/metadata/name");
    let uid = s(pv, "/metadata/uid");
    !name.is_empty()
        && !uid.is_empty()
        && api
            .store()
            .any("", "persistentvolumeclaims", None, |claim| legacy_active_holder(claim, name))
}

/// A scheduled Pod can still hold a volume after its claim is marked Lost
/// because the PV was reserved to someone else.
fn pod_still_mounted(
    api: &ApiState,
    pv: &Value,
    ns: &str,
    claim_name: &str,
    current_claim: Option<&Value>,
) -> bool {
    if !claim_name.is_empty()
        && current_claim.is_none_or(claim_is_lost)
        && claim_in_use(api, ns, claim_name)
    {
        return true;
    }
    let name = s(pv, "/metadata/name");
    api.store()
        .any("", "persistentvolumeclaims", None, |claim| {
            s(claim, "/spec/volumeName") == name
                && same_volume(pv, claim)
                && claim_in_use(
                    api,
                    s(claim, "/metadata/namespace"),
                    s(claim, "/metadata/name"),
                )
        })
}

pub(crate) fn bound_to(pv: &Value, claim: &Value) -> bool {
    s(claim, "/status/phase") == "Bound"
        && s(pv, "/status/phase") == "Bound"
        && s(claim, "/spec/volumeName") == s(pv, "/metadata/name")
        && reserved_uid_matches(pv, claim)
        && same_volume(pv, claim)
        && ((filesystem(claim) && filesystem(pv)) || prebound_block(pv, claim))
}

#[cfg(target_os = "linux")]
pub(crate) fn publishable_block(pv: &Value, claim: &Value) -> bool {
    local_block(pv) && bound_to(pv, claim) && !recorded_volume_uid(claim).is_empty()
        && (!util::is_deleting(claim) || has_finalizer(claim, CLAIM_PROTECTION))
}

pub(crate) fn mountable(pv: &Value, claim: &Value) -> bool {
    filesystem(claim)
        && bound_to(pv, claim)
        && (!util::is_deleting(claim) || has_finalizer(claim, CLAIM_PROTECTION))
}

pub(super) fn provisioned_for(pv: &Value, claim: &Value) -> bool {
    matches!(backing(pv), Some(Backing::Managed(_)))
        && !util::is_deleting(pv)
        && reserved_uid_matches(pv, claim)
}

/// Even a delayed-binding claim can have a PV reserved by its administrator.
pub(super) fn reserved_volume(api: &ApiState, claim: &Value) -> Option<Value> {
    api.store()
        .list("", "persistentvolumes", None)
        .0
        .into_iter()
        .filter(|pv| {
            reserved_for(pv, claim)
                && !util::is_deleting(pv)
                && (is_local(pv)
                    || static_nfs_reservation(pv, claim)
                    || s(pv, "/spec/storageClassName") == s(claim, "/spec/storageClassName")
                        && pv.pointer("/spec/csi").is_none_or(Value::is_null))
        })
        .min_by_key(|pv| backing(pv).is_none() || !fits_claim(pv, claim))
}

// FindMatchingVolume considers an administrator's prebind before filtering
// by class. Never extend this exception to external provisioning.
fn static_nfs_reservation(pv: &Value, claim: &Value) -> bool {
    filesystem(pv) && provisioner(pv).is_empty() && reserved_for(pv, claim)
        && nfs_export(pv).is_some() && claim["spec"]["volumeAttributesClassName"].is_null()
}

/// A named class can be a static pool even when no StorageClass exists.
/// Classless local disks still require a selector. A claim handed
/// off for provisioning, cloning or restoring must never adopt unrelated data.
pub(super) fn selects_static_volume(claim: &Value) -> bool {
    claim["spec"]["storageClassName"].is_string()
        && s(
            claim,
            "/metadata/annotations/volume.beta.kubernetes.io~1storage-class",
        )
        .is_empty()
        && s(
            claim,
            "/metadata/annotations/volume.kubernetes.io~1storage-provisioner",
        )
        .is_empty()
        && super::csi::selected_node(claim).is_empty()
        && s(claim, "/spec/volumeName").is_empty()
        && claim["spec"]["dataSource"].is_null()
        && claim["spec"]["dataSourceRef"].is_null()
        && claim["spec"]["volumeAttributesClassName"].is_null()
        && matches!(volume_mode(claim), "Filesystem" | "Block")
        && !binding_completed(claim)
        && !util::is_deleting(claim)
}

pub(super) fn available_static_volume(pv: &Value) -> bool {
    s(pv, "/status/phase") == "Available"
        && pv["spec"]["claimRef"].is_null()
        && s(
            pv,
            "/metadata/annotations/volume.beta.kubernetes.io~1storage-class",
        )
        .is_empty()
        && pv["spec"]["volumeAttributesClassName"].is_null()
        && provisioner(pv).is_empty()
        && !util::is_deleting(pv)
        && (is_local(pv) && matches!(backing(pv), Some(Backing::Path { .. }))
            || local_block(pv)
            || filesystem(pv) && nfs_export(pv).is_some()
            || iscsi_target(pv).is_some())
}

fn static_selector(claim: &Value) -> Option<crate::kube::selector::LabelSelector> {
    if !selects_static_volume(claim) {
        return None;
    }
    let selector = &claim["spec"]["selector"];
    if selector.is_null() {
        return Some(Default::default());
    }
    let mut errors = Vec::new();
    crate::kube::validation::validate_label_selector(selector, "spec.selector", &mut errors);
    let labels = crate::kube::selector::LabelSelector::from_object(Some(selector))?;
    if !errors.is_empty() || labels.is_empty() && s(claim, "/spec/storageClassName").is_empty() {
        return None;
    }
    Some(labels)
}

fn free_static_volumes(api: &ApiState, claims: &[Value]) -> Vec<Value> {
    if claims.is_empty() {
        return Vec::new();
    }
    let mut candidates: std::collections::BTreeMap<_, _> = api
        .store()
        .values("", "persistentvolumes", None)
        .0
        .filter(|pv| {
            available_static_volume(pv) && claims.iter().any(|claim| fits_claim(pv, claim))
        })
        .map(|pv| (util::name(&pv), pv))
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    // A volume may be temporarily missing its claimRef during repair.
    // Check reverse bindings once for the pool instead of scanning all PVCs per disk.
    for other in api.store().values("", "persistentvolumeclaims", None).0 {
        let name = s(&other, "/spec/volumeName");
        if let Some(pv) = candidates.get(name)
            && binding_completed(&other)
            && same_volume(pv, &other)
        {
            candidates.remove(name);
        }
    }
    let mut available: Vec<_> = candidates.into_values().collect();
    available.sort_by_key(|pv| {
        (
            pv["spec"]["accessModes"].as_array().map(Vec::len),
            quantity::milli_of(&pv["spec"]["capacity"]["storage"]),
        )
    });
    available
}

fn selected_volume(api: &ApiState, claim: &Value) -> Option<Value> {
    let labels = static_selector(claim)?;
    if let Some(class) = super::csi::class(api, claim)
        && (s(&class, "/provisioner") != NO_PROVISIONER
            || !matches!(s(&class, "/volumeBindingMode"), "" | "Immediate"))
    {
        return None;
    }
    free_static_volumes(api, std::slice::from_ref(claim))
        .into_iter()
        .find(|pv| {
            labels.matches(pv)
                && (!s(claim, "/spec/storageClassName").is_empty()
                    || !labels.is_empty()
                    || pv["spec"]["nfs"].is_object())
        })
}

pub(super) fn delayed_class(class: &Value) -> bool {
    s(class, "/provisioner") == NO_PROVISIONER
        && s(class, "/volumeBindingMode") == "WaitForFirstConsumer"
}

/// One snapshot per scheduling cycle. A node is feasible only when all
/// distinct delayed claims can use different available volumes on that node.
pub(super) struct DelayedVolumes {
    claims: Vec<Value>,
    volumes: Vec<Value>,
    candidates: Vec<Vec<usize>>,
}

impl DelayedVolumes {
    pub(super) fn new(api: &ApiState, claims: Vec<Value>) -> Self {
        let volumes = free_static_volumes(api, &claims);
        let candidates = claims
            .iter()
            .map(|claim| {
                let Some(labels) = static_selector(claim) else {
                    return Vec::new();
                };
                volumes
                    .iter()
                    .enumerate()
                    .filter(|(_, pv)| labels.matches(pv) && fits_claim(pv, claim))
                    .map(|(i, _)| i)
                    .collect()
            })
            .collect();
        Self {
            claims,
            volumes,
            candidates,
        }
    }

    pub(super) fn plan(&self, node: &Value) -> Option<Vec<usize>> {
        if self.claims.is_empty() {
            return Some(Vec::new());
        }
        let fits: Vec<_> = self
            .volumes
            .iter()
            .map(|pv| super::scheduler::volume_fits_node(pv, node))
            .collect();
        if fits.iter().filter(|f| **f).count() < self.claims.len() {
            return None;
        }
        // Find an augmenting path for each claim. A flexible claim may
        // have to move to leave the only matching disk for a narrower one.
        let mut owner = vec![None; self.volumes.len()];
        let mut selected = vec![None; self.claims.len()];
        for start in 0..self.claims.len() {
            let mut search = std::collections::VecDeque::from([start]);
            let mut parent = vec![None; self.volumes.len()];
            let mut free = 'search: loop {
                let index = search.pop_front()?;
                for &disk in &self.candidates[index] {
                    if !fits[disk] || parent[disk].is_some() {
                        continue;
                    }
                    parent[disk] = Some(index);
                    if let Some(previous) = owner[disk] {
                        search.push_back(previous);
                    } else {
                        break 'search disk;
                    }
                }
            };
            loop {
                let claim = parent[free]?;
                owner[free] = Some(claim);
                let Some(previous) = selected[claim].replace(free) else {
                    break;
                };
                free = previous;
            }
        }
        selected.into_iter().collect()
    }

    pub(super) fn bind_on_node(&self, api: &ApiState, node: &Value) -> Result<bool, ApiError> {
        let Some(plan) = self.plan(node) else {
            return Ok(false);
        };
        // Recheck the entire plan before the first write. In particular a PV
        // can acquire an explicit claimRef after the node was scored.
        for (claim, &disk) in self.claims.iter().zip(&plan) {
            let pv = &self.volumes[disk];
            let (ns, name) = util::ns_name(claim);
            if api
                .get_object("", "persistentvolumeclaims", &ns, &name)
                .as_ref()
                != Some(claim)
                || api
                    .get_object("", "persistentvolumes", "", &util::name(pv))
                    .as_ref()
                    != Some(pv)
                || !super::csi::class(api, claim)
                    .as_ref()
                    .is_some_and(delayed_class)
                || reserved_volume(api, claim).is_some()
            {
                return Ok(false);
            }
        }
        for (claim, disk) in self.claims.iter().zip(plan) {
            let pv = &self.volumes[disk];
            let (ns, name) = util::ns_name(claim);
            // bind writes the versioned PV reservation before the PVC.
            // A racing replacement or competing reservation forces a retry.
            bind(api, claim, pv.clone())?;
            let bound = api
                .get_object("", "persistentvolumeclaims", &ns, &name)
                .zip(api.get_object("", "persistentvolumes", "", &util::name(pv)))
                .is_some_and(|(current, volume)| {
                    bound_to(&volume, &current)
                        && util::uid(&current) == util::uid(claim)
                        && util::uid(&volume) == util::uid(pv)
                        && !util::is_deleting(&current)
                        && !util::is_deleting(&volume)
                        && super::scheduler::volume_fits_node(&volume, node)
                });
            if !bound {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn fits_claim(pv: &Value, claim: &Value) -> bool {
    let want = claim
        .pointer("/spec/resources/requests/storage")
        .and_then(quantity::milli_of);
    let capacity = pv
        .pointer("/spec/capacity/storage")
        .and_then(quantity::milli_of);
    let modes = pv.pointer("/spec/accessModes").and_then(Value::as_array);
    volume_mode(pv) == volume_mode(claim)
        && (s(pv, "/spec/storageClassName") == s(claim, "/spec/storageClassName")
            || static_nfs_reservation(pv, claim))
        && want.is_some_and(|want| capacity.is_some_and(|capacity| capacity >= want))
        && claim
            .pointer("/spec/accessModes")
            .and_then(Value::as_array)
            .is_some_and(|want| {
                modes.is_some_and(|modes| want.iter().all(|mode| modes.contains(mode)))
            })
}

/// Finish an explicit prebind, repair a reservation or finish provisioning.
/// Commit the PV reservation first, so another claim cannot use those files.
pub(super) fn bind(api: &ApiState, claim: &Value, mut pv: Value) -> Result<(), ApiError> {
    // A reservation cannot turn an unfulfilled snapshot restore into
    // a completed local binding. A prior binding still gets repaired.
    if !binding_completed(claim) && crate::kube::defaults::snapshot_source(claim).is_some() {
        return Ok(());
    }
    if !handles_binding(&pv) {
        return Ok(());
    }
    let pv_name = util::name(&pv);
    let requested = s(claim, "/spec/volumeName");
    let managed = match backing(&pv) {
        Some(Backing::Managed(node)) if filesystem(claim) => Some(node.to_owned()),
        Some(_) if filesystem(claim) => None,
        None if prebound_block(&pv, claim) => None,
        None if (local_block(&pv) || iscsi_target(&pv).is_some())
            && selects_static_volume(claim) && fits_claim(&pv, claim) => None,
        _ => return Ok(()),
    };
    let free = pv["spec"]["claimRef"].is_null();
    if util::is_deleting(claim)
        || (!requested.is_empty() && requested != pv_name)
        || !same_volume(&pv, claim)
        || (!free && !reserved_for(&pv, claim))
        || (util::is_deleting(&pv) && !bound_to(&pv, claim))
        // An explicit request for a free PV must satisfy the claim. An
        // existing matching reservation is completed as in syncUnboundClaim.
        || ((requested.is_empty() || (free || pv["spec"]["nfs"].is_object() || pv["spec"]["iscsi"].is_object()) && !binding_completed(claim))
            && !fits_claim(&pv, claim))
    {
        return Ok(());
    }
    if free
        && !binding_completed(claim)
        && api
            .store()
            .any("", "persistentvolumeclaims", None, |other| {
                s(other, "/spec/volumeName") == pv_name
                    && binding_completed(other)
                    && same_volume(&pv, other)
            })
    {
        return Ok(());
    }
    let (ns, name) = util::ns_name(claim);
    let uid = util::uid(claim);
    let reserved = reserved_uid_matches(&pv, claim);
    if !util::is_deleting(&pv) && (!reserved || !has_finalizer(&pv, VOLUME_PROTECTION)) {
        if !reserved {
            pv["spec"]["claimRef"] = json!({
                "apiVersion": "v1", "kind": "PersistentVolumeClaim",
                "namespace": ns, "name": name, "uid": uid,
            });
        }
        add_finalizers(&mut pv, &[VOLUME_PROTECTION]);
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
    annotations[BIND_COMPLETED] = json!("yes");
    annotations[BOUND_VOLUME_UID] = pv["metadata"]["uid"].clone();
    if requested.is_empty() {
        annotations["pv.kubernetes.io/bound-by-controller"] = json!("yes");
    }
    if let Some(node) = managed {
        annotations["volume.kubernetes.io/selected-node"] = json!(node);
        annotations["volume.kubernetes.io/storage-provisioner"] = json!(PROVISIONER);
    }
    // The spec and its protection must become visible in the same write.
    add_finalizers(&mut bound, &[CLAIM_PROTECTION]);
    if &bound != claim {
        bound = api.update_object("", "persistentvolumeclaims", bound)?;
    }
    // Binding owns only these fields. Other controllers maintain conditions.
    let mut status = bound["status"].clone();
    status["phase"] = json!("Bound");
    status["accessModes"] = pv["spec"]["accessModes"].clone();
    // A change to the advertised local device size is not evidence of
    // filesystem growth. The attached node confirms the allocation.
    if !(static_local(&pv) && filesystem(&pv)
        && Path::new(s(&pv, "/spec/local/path")).parent() == Some(Path::new("/dev"))
        && s(&bound, "/status/phase") == "Bound" && !status["capacity"]["storage"].is_null())
    {
        status["capacity"] = pv["spec"]["capacity"].clone();
    }
    util::write_status(api, "", "persistentvolumeclaims", &bound, status)
}

pub(super) fn binding_completed(claim: &Value) -> bool {
    !recorded_volume_uid(claim).is_empty()
        || matches!(s(claim, "/status/phase"), "Bound" | "Lost")
        || s(
            claim,
            "/metadata/annotations/pv.kubernetes.io~1bind-completed",
        ) == "yes"
}

/// Prefer the persisted binding identity, then the current PV and class.
pub(super) fn local_claim_source(api: &ApiState, claim: &Value, pv: Option<&Value>) -> bool {
    if !recorded_volume_uid(claim).is_empty() {
        return true;
    }
    if let Some(pv) = pv {
        return handles_binding(pv);
    }
    if let Some(class) = super::csi::class(api, claim) {
        if super::csi::external_class(&class) {
            return false;
        }
        if s(&class, "/provisioner") == PROVISIONER {
            return true;
        }
    }
    is_managed_claim(claim) || (binding_completed(claim) && !api.integrations().enable_csi)
}

/// Protect new local claims and adopt older claims before processing DELETE.
pub(crate) fn default_claim_protection(api: &ApiState, claim: &mut Value) {
    if has_finalizer(claim, CLAIM_PROTECTION) {
        return;
    }
    let pv = api.get_object("", "persistentvolumes", "", s(claim, "/spec/volumeName"));
    if local_claim_source(api, claim, pv.as_ref())
        || pv
            .as_ref()
            .is_some_and(|pv| backing(pv).is_some() && bound_to(pv, claim))
    {
        add_finalizers(claim, &[CLAIM_PROTECTION]);
    }
}

fn claim_lost(api: &ApiState, claim: &Value, reason: &str, message: &str) -> Result<(), ApiError> {
    if s(claim, "/status/phase") != "Lost" {
        util::write_status(
            api,
            "",
            "persistentvolumeclaims",
            claim,
            json!({"phase": "Lost"}),
        )?;
        util::record_event(
            api,
            claim,
            "Warning",
            reason,
            message,
            "persistentvolume-controller",
        );
    }
    Ok(())
}

pub(crate) fn reconcile_claim(
    api: &ApiState,
    ns: &str,
    name: &str,
) -> Result<super::Requeue, ApiError> {
    let Some(mut claim) = api.get_object("", "persistentvolumeclaims", ns, name) else {
        return Ok(None);
    };
    if util::is_deleting(&claim) {
        if !has_finalizer(&claim, CLAIM_PROTECTION) {
            return Ok(None);
        }
        if !claim_needs_protection(api, ns, &claim) {
            if super::csi::has_pending_assignment(&claim) {
                return Ok(Some(std::time::Duration::from_secs(2)));
            }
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

    let requested = s(&claim, "/spec/volumeName");
    let pv = api.get_object("", "persistentvolumes", "", requested);
    if binding_completed(&claim) && local_claim_source(api, &claim, pv.as_ref()) {
        claim = protect(api, "persistentvolumeclaims", claim, CLAIM_PROTECTION, true)?;
        match pv {
            None => claim_lost(
                api,
                &claim,
                "ClaimLost",
                "Bound claim has lost its PersistentVolume",
            )?,
            Some(pv)
                if !same_volume(&pv, &claim)
                    || (!pv["spec"]["claimRef"].is_null() && !reserved_for(&pv, &claim))
                    || (util::is_deleting(&pv) && !reserved_uid_matches(&pv, &claim)) =>
            {
                claim_lost(
                    api,
                    &claim,
                    "ClaimMisbound",
                    "PersistentVolume no longer matches this claim's binding",
                )?;
            }
            Some(pv) if !(filesystem(&claim) && backing(&pv).is_some() || prebound_block(&pv, &claim)) => {
                claim_lost(
                    api,
                    &claim,
                    "ClaimMisbound",
                    "PersistentVolume backing is unsupported for this claim",
                )?;
            }
            Some(pv) => bind(api, &claim, pv)?,
        }
    } else if !binding_completed(&claim)
        && let Some(pv) = pv.or_else(|| {
            requested
                .is_empty()
                .then(|| reserved_volume(api, &claim).or_else(|| selected_volume(api, &claim)))
                .flatten()
        })
    {
        bind(api, &claim, pv)?;
    } else if needs_default_class(&claim)
        && let Some(class) = default_class_name(api)
    {
        // A reserved PV gets the first chance to bind. Otherwise write
        // the class with the claim's resourceVersion and let its update
        // drive the normal binding, provisioning and scheduling paths.
        claim["spec"]["storageClassName"] = json!(class);
        default_claim_protection(api, &mut claim);
        api.update_object("", "persistentvolumeclaims", claim)?;
    }
    Ok(None)
}

pub(crate) fn is_managed_claim(claim: &Value) -> bool {
    !recorded_volume_uid(claim).is_empty()
        || s(
            claim,
            "/metadata/annotations/volume.kubernetes.io~1storage-provisioner",
        ) == PROVISIONER
}

fn claim_in_use(api: &ApiState, ns: &str, name: &str) -> bool {
    api.store().any("", "pods", Some(ns), |pod| {
        !s(pod, "/spec/nodeName").is_empty() && super::csi::claims(pod).any(|claim| claim == name)
    })
}

fn claim_needs_protection(api: &ApiState, ns: &str, claim: &Value) -> bool {
    let name = s(claim, "/metadata/name");
    api.store().any("", "pods", Some(ns), |pod| {
        if s(pod, "/spec/nodeName").is_empty() {
            return false;
        }
        pod["spec"]["volumes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|volume| {
                if super::csi::claim_name(pod, volume).as_deref() != Some(name) {
                    return false;
                }
                // Foreground deletion keeps the Pod until its generated PVC is
                // gone. Stop counting that reference after shutdown, while still
                // requiring CSI unpublish confirmation even on force deletion.
                !volume["persistentVolumeClaim"].is_null()
                    || (super::ephemeral_volume::owned(pod, claim)
                        && (!util::is_deleting(pod)
                            || pod["metadata"]["deletionGracePeriodSeconds"] != 0
                            || super::csi::pod_protected(pod)))
            })
    }) || super::csi::stage::holds_claim(api, claim)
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
        .filter(|pv| (has_local_source(pv) && pv.pointer("/spec/csi").is_none_or(Value::is_null)) || ((pv["spec"]["nfs"].is_object() || pv["spec"]["iscsi"].is_object()) && source_fields(pv).count() == 1))
    else {
        return Ok(None);
    };
    let ns = s(&pv, "/spec/claimRef/namespace").to_owned();
    let claim_name = s(&pv, "/spec/claimRef/name").to_owned();
    let uid = s(&pv, "/spec/claimRef/uid").to_owned();
    let current_claim = api.get_object("", "persistentvolumeclaims", &ns, &claim_name);
    let claim = current_claim
        .as_ref()
        .filter(|claim| reserved_for(&pv, claim) && same_volume(&pv, claim));
    let managed = managed_node(&pv).is_some();
    let managed_delete = managed && reclaim_policy(&pv) == "Delete";
    if !util::is_deleting(&pv) {
        // Adopt already-bound volumes and persist the deletion intent before
        // removing their API object. Do not change their name or affinity.
        if managed {
            pv = protect(api, "persistentvolumes", pv, RECLAIM_FINALIZER, true)?;
        }
        if backing(&pv).is_some() || static_block(&pv) {
            pv = protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, true)?;
        }
        if !handles_binding(&pv) {
            return Ok(None);
        }
        if uid.is_empty() {
            volume_phase(api, pv, "Available")?;
            return Ok(None);
        }
        if let Some(claim) = claim {
            let requested = s(claim, "/spec/volumeName");
            if requested == name || requested.is_empty() {
                return Ok(None);
            }
        }
        if claim.is_some() && !managed_delete {
            return Ok(None);
        }
        if managed_delete && (has_reverse_binding(api, &pv) || legacy_completed_claim(api, &pv)) {
            return Ok(None);
        }
        if managed && pod_still_mounted(api, &pv, &ns, &claim_name, current_claim.as_ref()) {
            return Ok(Some(Duration::from_secs(5)));
        }
        if s(&pv, "/status/phase") != "Failed" {
            pv = volume_phase(api, pv, "Released")?;
        }
        if managed_delete {
            api.delete_current("", "persistentvolumes", &pv)?;
        }
        return Ok(None);
    }

    // A name-only reservation normally represents a prebind. A claim
    // already marked bound can also be waiting for repair of an older PV.
    if claim
        .as_ref()
        .is_some_and(|claim| active_volume_claim(claim, name, &uid))
    {
        return Ok(None);
    }
    if !handles_binding(&pv) {
        protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, false)?;
        return Ok(None);
    }
    if has_reverse_binding(api, &pv) || legacy_completed_claim(api, &pv) {
        return Ok(None);
    }
    if !managed_delete {
        pv = protect(api, "persistentvolumes", pv, RECLAIM_FINALIZER, false)?;
        protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, false)?;
        return Ok(None);
    }
    if pod_still_mounted(api, &pv, &ns, &claim_name, current_claim.as_ref()) {
        return Ok(Some(Duration::from_secs(5)));
    }
    // Clearing protection commits the reclaim intent for the node's
    // connection, even when the agent is attached to a different server.
    protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, false)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(dir: Option<&std::path::Path>) -> ApiState {
        ApiState::open(dir, "127.0.0.1:0".into(), false).unwrap()
    }

    #[test]
    fn foreground_ephemeral_claim_waits_for_node_cleanup_then_releases_owner() -> anyhow::Result<()> {
        use super::super::{csi, ephemeral_volume, gc};
        let api = open(None);
        let ns = "default";
        let pod = api.create_object("", "pods", Some(ns), json!({
            "metadata":{"name":"job","finalizers":["foregroundDeletion"]},
            "spec":{"nodeName":"worker","containers":[{"name":"app","image":"busybox"}],
                "volumes":[{"name":"data","ephemeral":{"volumeClaimTemplate":{"spec":{
                    "accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}
                }}}}]}
        }))?;
        let uid = util::uid(&pod);
        protect(&api, "pods", pod, csi::POD_PROTECTION, true)?;
        ephemeral_volume::reconcile(&api, ns, "job")?;
        let claim = || api.get_object("", "persistentvolumeclaims", ns, "job-data");
        protect(&api, "persistentvolumeclaims", claim().unwrap(), CLAIM_PROTECTION, true)?;
        api.delete_named("", "pods", ns, "job")?;
        assert!(gc::foreground(&api, ns, "|pods|job")?.is_some());
        assert!(util::is_deleting(&claim().unwrap()));
        reconcile_claim(&api, ns, "job-data")?;
        assert!(claim().is_some());
        api.finish_pod_deletion("worker", ns, "job", &uid, false, false);
        reconcile_claim(&api, ns, "job-data")?;
        assert!(claim().is_some(), "still waiting for CSI unpublish");
        api.finish_pod_deletion("worker", ns, "job", &uid, true, false);
        reconcile_claim(&api, ns, "job-data")?;
        assert!(claim().is_none(), "PVC and Pod finalizers are waiting on each other");
        gc::foreground(&api, ns, "|pods|job")?;
        assert!(api.get_object("", "pods", ns, "job").is_none());
        Ok(())
    }

    #[test]
    fn stopped_pod_with_an_explicit_reference_still_protects_its_claim() -> anyhow::Result<()> {
        let api = open(None);
        let ns = "default";
        let pvc = claim(&api, "", "1Gi");
        let explicit = api.create_object("", "pods", Some(ns), json!({
            "metadata":{"name":"other","finalizers":["example.org/hold"]},
            "spec":{"nodeName":"worker","containers":[{"name":"app","image":"busybox"}],
                "volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data"}}]}
        }))?;
        api.delete_named("", "pods", ns, "other")?;
        api.finish_pod_deletion("worker", ns, "other", &util::uid(&explicit), true, false);
        assert!(claim_needs_protection(&api, ns, &pvc));
        Ok(())
    }

    #[test]
    fn retroactive_class_assignment_preserves_explicit_intent_and_completed_claims() {
        let api = open(None);
        let claim = json!({"metadata": {"name":"waiting"}, "spec": {
            "accessModes":["ReadWriteOnce"], "resources":{"requests":{"storage":"1Gi"}}
        }});
        let mut legacy = claim.clone();
        legacy["metadata"]["annotations"] = json!({"volume.beta.kubernetes.io/storage-class":""});
        let created = api.create_object("", "persistentvolumeclaims", Some("default"), legacy).unwrap();
        assert!(created["spec"]["storageClassName"].is_null());
        assert!(!needs_default_class(&created));
        for patch in [
            json!({"status":{"phase":"Bound"}}),
            json!({"status":{"phase":"Lost"}}),
            json!({"metadata":{"annotations":{"pv.kubernetes.io/bind-completed":"yes"}}}),
            json!({"metadata":{"deletionTimestamp":"2026-12-01T00:00:00Z"}}),
        ] {
            assert!(!needs_default_class(&patch));
        }

        // A pending claim can predate the current default after a restart.
        let key = crate::kube::store::ObjectKey::new("", "persistentvolumeclaims", "default", "pending");
        let mut waiting = claim;
        waiting["metadata"] = json!({"name":"pending", "namespace":"default","uid":"pending-uid"});
        api.store().create(key, waiting).unwrap();
        reconcile_claim(&api, "default", "pending").unwrap();
        let current = api.get_object("", "persistentvolumeclaims", "default", "pending").unwrap();
        assert_eq!(current["spec"]["storageClassName"], "local-path");
        assert!(has_finalizer(&current, CLAIM_PROTECTION));
        reconcile_claim(&api, "default", "pending").unwrap();
        assert_eq!(api.get_object("", "persistentvolumeclaims", "default", "pending").unwrap(), current);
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
    fn iscsi_binds_matching_static_modes_without_granting_a_device() -> anyhow::Result<()> {
        for mode in ["Filesystem", "Block"] {
            for request in ["automatic", "named", "reserved", "wrong-mode"] {
                let api = open(None);
                let mut claim = json!({"metadata":{"name":"data"}, "spec":{
                    "storageClassName":"pool", "volumeMode":mode, "accessModes":["ReadWriteOnce"],
                    "resources":{"requests":{"storage":"1Gi"}}}});
                let mut pv = json!({"metadata":{"name":"disk"}, "spec":{
                    "storageClassName":"pool", "volumeMode":mode, "accessModes":["ReadWriteOnce"],
                    "capacity":{"storage":"1Gi"}, "persistentVolumeReclaimPolicy":"Retain",
                    "iscsi":{"targetPortal":"10.0.0.2", "iqn":"iqn.2026-01.example:disk", "lun":1}}});
                match request {
                    "named" => claim["spec"]["volumeName"] = json!("disk"),
                    "reserved" => pv["spec"]["claimRef"] = json!({"name":"data","namespace":"default"}),
                    "wrong-mode" => {
                        claim["spec"]["volumeName"] = json!("disk");
                        pv["spec"]["volumeMode"] = json!(if mode == "Block" { "Filesystem" } else { "Block" });
                    }
                    _ => {}
                }
                api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
                api.create_object("", "persistentvolumes", None, pv)?;
                reconcile_volume(&api, "disk")?;
                reconcile_claim(&api, "default", "data")?;
                let (pv, claim) = (get_pv(&api, "disk"), get_claim(&api));
                assert_eq!(bound_to(&pv, &claim), request != "wrong-mode", "{mode} {request}");
                assert_eq!(mountable(&pv, &claim), mode == "Filesystem" && request != "wrong-mode");
                assert_eq!(backing(&pv).is_some(), volume_mode(&pv) == "Filesystem");
            }
        }
        Ok(())
    }

    #[test]
    fn iscsi_static_binding_requires_a_supported_single_lun_source() {
        let api = open(None);
        api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name":"data"},
            "spec": {"accessModes":["ReadWriteOncePod"], "storageClassName":"disk",
                     "resources":{"requests":{"storage":"1Gi"}}}
        })).unwrap();
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name":"disk"},
            "spec":{"accessModes":["ReadWriteOncePod"], "capacity":{"storage":"1Gi"},
                    "storageClassName":"disk", "persistentVolumeReclaimPolicy":"Retain",
                    "iscsi":{"targetPortal":"10.0.0.2:3260","iqn":"iqn.2026-01.example:disk"}}
        })).unwrap();
        reconcile_volume(&api,"disk").unwrap();
        reconcile_claim(&api,"default","data").unwrap();
        assert!(mountable(&get_pv(&api,"disk"), &get_claim(&api)));
        for (key,value) in [
            ("lun",json!(-1)), ("fsType",json!("xfs")), ("targetPortal",json!("server:3260")),
            ("iqn",json!("iqn.invalid/../other")), ("portals",json!(["10.0.0.3:3260"])),
            ("secretRef",json!({"name":"chap"})), ("chapAuthSession",json!(true))
        ] {
            let mut invalid = pv.clone();
            invalid["spec"]["iscsi"][key] = value;
            assert!(backing(&invalid).is_none(),"{key}");
        }
    }

    #[test]
    fn nfs_filesystem_binding_is_shared_and_retained() -> anyhow::Result<()> {
        for request in ["automatic", "named", "reserved", "other-class", "classless"] {
            let api = open(None);
            let mut claim = json!({"metadata":{"name":"data"}, "spec":{
                "storageClassName":"", "selector":{"matchLabels":{"pool":"shared"}},
                "accessModes":["ReadWriteMany"], "resources":{"requests":{"storage":"1500Mi"}}
            }});
            let mut pv = json!({"metadata":{"name":"export","labels":{"pool":"shared"}},
                "spec":{"accessModes":["ReadWriteMany","ReadOnlyMany"], "capacity":{"storage":"2Gi"},
                    "persistentVolumeReclaimPolicy":"Retain","nfs":{"server":"192.168.77.90","path":"/exports"}}});
            match request {
                "named" => claim["spec"]["volumeName"] = json!("export"),
                "reserved" | "other-class" => {
                    pv["spec"]["claimRef"] = json!({"namespace":"default","name":"data"});
                    if request == "other-class" {
                        // A second PV for the same export can be reserved by
                        // name before the claim has a UID (CreatePVCPV).
                        pv["spec"]["storageClassName"] = json!("source");
                        claim["spec"]["storageClassName"] = json!("destination");
                    }
                }
                "classless" => {
                    claim["spec"].as_object_mut().unwrap().remove("selector");
                    let mut local = static_volume("host", "test", "2Gi");
                    local["spec"]["accessModes"] = json!(["ReadWriteMany"]);
                    api.create_object("", "persistentvolumes", None, local)?;
                    reconcile_volume(&api, "host")?;
                }
                _ => {}
            }
            api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
            api.create_object("", "persistentvolumes", None, pv)?;
            reconcile_volume(&api, "export")?;
            reconcile_claim(&api, "default", "data")?;
            let bound = get_pv(&api, "export");
            let pvc = get_claim(&api);
            assert!(mountable(&bound, &pvc), "{request}: {}", pvc["status"]);
            assert!(bound["spec"]["nodeAffinity"].is_null());
            assert!(super::super::csi::selected_node(&pvc).is_empty());
            assert!(has_finalizer(&pvc, CLAIM_PROTECTION));
            assert!(!has_finalizer(&bound, RECLAIM_FINALIZER));
            api.delete_named("", "persistentvolumeclaims", "default", "data")?;
            reconcile_claim(&api, "default", "data")?;
            reconcile_volume(&api, "export")?;
            assert_eq!(get_pv(&api, "export")["status"]["phase"], "Released");
        }
        Ok(())
    }

    #[test]
    fn nfs_block_prebind_is_never_a_filesystem_mount() -> anyhow::Result<()> {
        let api = open(None);
        let mut pv = static_volume("disk", "nfs", "2Gi");
        pv["spec"].as_object_mut().unwrap().remove("hostPath");
        pv["spec"]["nfs"] = json!({"server":"10.0.0.1","path":"/exports"});
        pv["spec"]["volumeMode"] = json!("Block");
        api.create_object("", "persistentvolumes", None, pv)?;
        let mut pvc = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"data"}, "spec":{"volumeName":"disk", "storageClassName":"",
                "volumeMode":"Block","accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        reconcile_claim(&api, "default", "data")?;
        let pv = get_pv(&api, "disk");
        assert!(bound_to(&pv, &get_claim(&api)));
        assert!(backing(&pv).is_none());
        assert!(!mountable(&pv, &get_claim(&api)));
        pvc["spec"]["volumeMode"] = json!("Filesystem");
        assert!(!prebound_block(&pv, &pvc));
        Ok(())
    }

    #[test]
    fn nfs_prebind_preserves_external_reclaim_and_rejects_unknown_options() {
        let api = open(None);
        let pvc = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name":"data"},
            "spec": {"accessModes":["ReadWriteOncePod"], "storageClassName":"external",
                     "resources":{"requests":{"storage":"1Gi"}}}
        })).unwrap();
        let mut pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name":"export","annotations":{
                "pv.kubernetes.io/provisioned-by":"example.com/nfs",
                "volume.beta.kubernetes.io/mount-options":"vers=3"}},
            "spec":{"accessModes":["ReadWriteOncePod"], "capacity":{"storage":"1Gi"},
                    "storageClassName":"external", "persistentVolumeReclaimPolicy":"Delete",
                    "claimRef":{"namespace":"default","name":"data","uid":pvc["metadata"]["uid"]},
                    "nfs":{"server":"10.0.0.2","path":"/export/private"}}
        })).unwrap();
        reconcile_claim(&api,"default","data").unwrap();
        let bound = get_pv(&api, "export");
        assert!(mountable(&bound, &get_claim(&api)));
        assert!(!has_finalizer(&bound, RECLAIM_FINALIZER));
        assert_eq!(nfs_export(&bound).unwrap().version,"3");
        pv["spec"]["mountOptions"] = json!(["vers=4.0"]);
        assert!(backing(&pv).is_none());
        pv["metadata"]["annotations"] = json!({});
        assert_eq!(nfs_export(&pv).unwrap().version,"4.0");
        for (key,value) in [
            ("accessModes",json!(["ReadWriteOncePod","ReadWriteMany"])),
            ("nfs",json!({"server":"server","path":"/export"})),
            ("nfs",json!({"server":"10.0.0.2","path":"/../x"})),
            ("mountOptions",json!(["vers=3,soft"])),("mountOptions",json!(["vers=3","suid"])),
            ("hostPath",json!({"path":"/"})),("volumeMode",json!("Block"))
        ] {
            let mut invalid=pv.clone();
            invalid["spec"][key]=value;
            assert!(backing(&invalid).is_none(),"{key}");
        }
    }

    #[test]
    fn rebinding_preserves_status_from_other_controllers() {
        let api = open(None);
        volume(&api, "original", "Retain");
        claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        let mut bound = get_claim(&api);
        assert_eq!(bound["status"]["phase"], "Bound");
        bound["status"]["conditions"] = json!([{"type":"Resizing","status":"True"}]);
        let saved = api.update_status("", "persistentvolumeclaims", bound).unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        assert_eq!(get_claim(&api), saved);
    }

    #[tokio::test]
    async fn pvc_unused_tracks_unscheduled_running_and_completed_consumers() -> anyhow::Result<()> {
        use super::super::Manager;
        let api = std::sync::Arc::new(open(None));
        volume(&api, "original", "Retain");
        claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data")?;
        let mut bound = get_claim(&api);
        bound["status"]["conditions"] = json!([{"type":"Resizing","status":"True"}]);
        api.update_status("", "persistentvolumeclaims", bound)?;
        let mut manager = Manager::new(api.clone());
        manager.resync();
        manager.process().await;
        let unused = get_claim(&api);
        let condition = util::condition(&unused, "Unused").expect("missing Unused condition");
        assert_eq!(condition["status"], "True");
        assert_eq!(condition["reason"], "NoPodsUsingPVC");
        assert!(condition["lastTransitionTime"].is_string());
        assert!(condition.get("lastUpdateTime").is_none());

        let mut events = api.store().subscribe(None).unwrap().live;
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name":"pending"},
            "spec": {
                "nodeSelector":{"missing":"node"},
                "containers":[{"name":"app","image":"busybox"}],
                "volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data"}}]
            }
        }))?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        let pending = api.get_object("", "pods", "default", "pending").unwrap();
        assert!(s(&pending, "/spec/nodeName").is_empty());
        assert_eq!(util::condition(&pending, "PodScheduled").unwrap()["reason"], "Unschedulable");
        let mut used = get_claim(&api);
        let condition = util::condition(&used, "Unused").unwrap();
        assert_eq!(condition["status"], "False");
        assert_eq!(condition["reason"], "PodUsingPVC");

        // Backdate the transition to test the timestamp without a clock delay.
        let before = "2000-01-01T00:00:00Z";
        used["status"]["conditions"][1]["lastTransitionTime"] = json!(before);
        let used = api.update_status("", "persistentvolumeclaims", used)?;
        consumer(&api, "Running");
        api.delete_named("", "pods", "default", "pending")?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        assert_eq!(get_claim(&api), used, "one reference remains, no write needed");

        let mut pod = api.get_object("", "pods", "default", "consumer").unwrap();
        pod["status"]["phase"] = json!("Succeeded");
        api.update_status("", "pods", pod)?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        let completed = get_claim(&api);
        assert!(util::condition_true(&completed, "Unused"));
        assert!(util::condition_true(&completed, "Resizing"));
        let after = s(util::condition(&completed, "Unused").unwrap(), "/lastTransitionTime");
        assert!(util::parse_time(after).unwrap() > util::parse_time(before).unwrap());
        assert_eq!(completed["status"]["capacity"]["storage"], "1Gi");
        manager.resync();
        manager.process().await;
        assert_eq!(get_claim(&api), completed, "stable condition on resync");
        Ok(())
    }

    fn consumer(api: &ApiState, phase: &str) -> Value {
        let mut pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {
                "nodeName": "worker",
                "containers": [{"name": "consumer", "image": "busybox"}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}],
            },
        })).unwrap();
        pod["status"]["phase"] = json!(phase);
        api.update_status("", "pods", pod).unwrap()
    }

    fn selected_claim(api: &ApiState) -> Value {
        api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data"},
            "spec": {"storageClassName": "", "selector": {"matchLabels": {"pool": "test"}},
                     "accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "2Gi"}}}
        })).unwrap()
    }

    fn static_volume(name: &str, pool: &str, size: &str) -> Value {
        json!({
            "metadata": {"name": name, "labels": {"pool": pool}},
            "spec": {"hostPath": {"path": "/tmp/data"}, "capacity": {"storage": size},
                     "accessModes": ["ReadWriteOnce"], "persistentVolumeReclaimPolicy": "Retain"}
        })
    }

    #[test]
    fn selector_binding_protects_the_smallest_suitable_static_volume_until_release() {
        let api = open(None);
        let mut reserved = static_volume("reserved", "test", "2Gi");
        reserved["spec"]["claimRef"] = json!({"namespace": "default", "name": "other"});
        let mut wrong_class = static_volume("other-class", "test", "2Gi");
        wrong_class["spec"]["storageClassName"] = json!("other");
        for pv in [
            reserved,
            wrong_class,
            static_volume("small", "test", "1Gi"),
            static_volume("wrong-label", "different", "2Gi"),
        ] {
            let name = util::name(&pv);
            api.create_object("", "persistentvolumes", None, pv)
                .unwrap();
            reconcile_volume(&api, &name).unwrap();
        }
        selected_claim(&api);
        reconcile_claim(&api, "default", "data").unwrap();
        assert!(!binding_completed(&get_claim(&api)));
        for (name, size) in [("large", "3Gi"), ("exact", "2Gi")] {
            api.create_object(
                "",
                "persistentvolumes",
                None,
                static_volume(name, "test", size),
            )
            .unwrap();
            reconcile_volume(&api, name).unwrap();
        }
        reconcile_claim(&api, "default", "data").unwrap();
        assert!(bound_to(&get_pv(&api, "exact"), &get_claim(&api)));
        api.delete_named("", "persistentvolumes", "", "exact")
            .unwrap();
        reconcile_volume(&api, "exact").unwrap();
        assert!(util::is_deleting(&get_pv(&api, "exact")));
        api.delete_named("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        reconcile_volume(&api, "exact").unwrap();
        assert!(
            api.get_object("", "persistentvolumes", "", "exact")
                .is_none()
        );
        assert!(get_pv(&api, "large")["spec"]["claimRef"].is_null());
    }

    #[test]
    fn selector_binding_never_substitutes_a_free_volume_for_a_clone_or_invalid_request() {
        let api = open(None);
        let claim = selected_claim(&api);
        api.create_object(
            "",
            "persistentvolumes",
            None,
            static_volume("disk", "test", "2Gi"),
        )
        .unwrap();
        reconcile_volume(&api, "disk").unwrap();
        assert!(selected_volume(&api, &claim).is_some());
        for (field, value) in [
            (
                "dataSource",
                json!({"kind": "PersistentVolumeClaim", "name": "source"}),
            ),
            (
                "dataSourceRef",
                json!({"kind": "VolumeSnapshot", "name": "source"}),
            ),
            ("volumeAttributesClassName", json!("fast")),
            ("volumeMode", json!("Block")),
            ("storageClassName", json!("local-path")),
            ("selector", json!({})),
            (
                "selector",
                json!({"matchExpressions": [{"key": "pool", "operator": "NotIn", "values": []}]}),
            ),
        ] {
            let mut other = claim.clone();
            other["spec"][field] = value;
            assert!(selected_volume(&api, &other).is_none(), "{field}");
        }
    }

    #[tokio::test]
    async fn selector_binding_retries_when_a_new_volume_becomes_available() {
        let api = std::sync::Arc::new(open(None));
        selected_claim(&api);
        reconcile_claim(&api, "default", "data").unwrap();
        let controller = tokio::spawn(super::super::run(api.clone()));
        tokio::task::yield_now().await;
        api.create_object(
            "",
            "persistentvolumes",
            None,
            static_volume("late", "test", "2Gi"),
        )
        .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !bound_to(&get_pv(&api, "late"), &get_claim(&api)) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        controller.abort();
    }

    #[test]
    fn local_claim_protection_exists_before_binding_and_releases_an_unused_claim() {
        let api = open(None);
        let pending = claim(&api, "", "1Gi");
        assert!(has_finalizer(&pending, CLAIM_PROTECTION));
        api.delete_named("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        assert!(util::is_deleting(&get_claim(&api)));
        reconcile_claim(&api, "default", "data").unwrap();
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "data")
                .is_none()
        );
    }

    #[test]
    fn external_hostpath_mounts_when_bound_without_adopting_external_reclaim() {
        let api = open(None);
        let mut pending = claim(&api, "disk", "1Gi");
        let pv = api
            .create_object(
                "",
                "persistentvolumes",
                None,
                json!({
                    "metadata": {
                        "name": "disk",
                        "annotations": {(PV_PROVISIONER): "rancher.io/local-path"},
                        "finalizers": ["example.com/external-cleanup"],
                    },
                    "spec": {
                        "hostPath": {"path": "/srv/disk", "type": "Directory"},
                        "capacity": {"storage": "1Gi"},
                        "accessModes": ["ReadWriteOnce"],
                        "storageClassName": "local-path",
                        "claimRef": {"namespace": "default", "name": "data", "uid": util::uid(&pending)},
                        "persistentVolumeReclaimPolicy": "Delete",
                    },
                }),
            )
            .unwrap();
        assert!(has_finalizer(&pv, VOLUME_PROTECTION));
        assert!(!has_finalizer(&pv, RECLAIM_FINALIZER));
        reconcile_claim(&api, "default", "data").unwrap();
        assert!(!binding_completed(&get_claim(&api)));

        pending["status"]["phase"] = json!("Bound");
        let bound = api
            .update_status("", "persistentvolumeclaims", pending)
            .unwrap();
        assert!(mountable(&pv, &bound));
        assert!(matches!(
            backing(&pv),
            Some(Backing::Path {
                path: "/srv/disk",
                ..
            })
        ));
        api.delete_named("", "persistentvolumes", "", "disk")
            .unwrap();
        reconcile_volume(&api, "disk").unwrap();
        assert!(has_finalizer(&get_pv(&api, "disk"), VOLUME_PROTECTION));

        api.delete_named("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        reconcile_volume(&api, "disk").unwrap();
        let terminating = get_pv(&api, "disk");
        assert!(util::is_deleting(&terminating));
        assert_eq!(
            terminating["metadata"]["finalizers"],
            json!(["example.com/external-cleanup"])
        );
        assert_eq!(provisioner(&terminating), "rancher.io/local-path");
        assert!(!reclaim_requested(&terminating, "worker"));
    }

    #[test]
    fn pending_claim_protection_follows_pod_use_after_its_class_disappears() {
        for scheduled in [false, true] {
            let api = open(None);
            let pending = claim(&api, "", "1Gi");
            assert!(has_finalizer(&pending, CLAIM_PROTECTION));
            assert!(!is_managed_claim(&pending));
            let pod = scheduled.then(|| consumer(&api, "Pending"));
            api.delete_named("storage.k8s.io", "storageclasses", "", "local-path")
                .unwrap();
            api.delete_named("", "persistentvolumeclaims", "default", "data")
                .unwrap();
            reconcile_claim(&api, "default", "data").unwrap();

            if let Some(pod) = pod {
                let held = get_claim(&api);
                assert!(util::is_deleting(&held));
                assert!(has_finalizer(&held, CLAIM_PROTECTION));
                api.delete_current("", "pods", &pod).unwrap();
                reconcile_claim(&api, "default", "data").unwrap();
            }
            assert!(
                api.get_object("", "persistentvolumeclaims", "default", "data")
                    .is_none()
            );
        }
    }

    #[test]
    fn namespace_delete_protects_legacy_bound_and_current_pending_claims_without_csi() {
        for legacy in [false, true] {
            let api = open(None);
            if legacy {
                volume(&api, "original", "Retain");
                claim(&api, "original", "1Gi");
                reconcile_claim(&api, "default", "data").unwrap();
                let mut bound = get_claim(&api);
                assert_eq!(s(&bound, "/status/phase"), "Bound");
                bound["metadata"]["finalizers"] = Value::Null;
                bound["metadata"]["annotations"] = json!({});
                api.update_object("", "persistentvolumeclaims", bound)
                    .unwrap();
            } else {
                let pending = claim(&api, "", "1Gi");
                assert!(has_finalizer(&pending, CLAIM_PROTECTION));
                assert!(!is_managed_claim(&pending));
            }
            let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}})).unwrap();
            util::write_status(&api, "", "nodes", &node, json!({"conditions": [{"type": "Ready", "status": "True"}]})).unwrap();
            let pod = consumer(&api, "Running");
            let namespace = api.delete_named("", "namespaces", "", "default").unwrap();
            assert!(util::is_deleting(&namespace));
            let stopping = api.get_object("", "pods", "default", "consumer").unwrap();
            assert!(util::is_deleting(&stopping));
            assert!(!util::is_deleting(&get_claim(&api)));

            super::super::csi::reconcile_namespace(&api, "default").unwrap();
            assert!(!util::is_deleting(&get_claim(&api)));
            api.finish_pod_deletion("worker", "default", "consumer", &util::uid(&pod), false, false);
            assert!(api.get_object("", "pods", "default", "consumer").is_none());
            super::super::csi::reconcile_namespace(&api, "default").unwrap();
            let held = get_claim(&api);
            assert!(util::is_deleting(&held));
            assert!(has_finalizer(&held, CLAIM_PROTECTION));
            reconcile_claim(&api, "default", "data").unwrap();
            assert!(
                api.get_object("", "persistentvolumeclaims", "default", "data")
                    .is_none()
            );
            super::super::csi::reconcile_namespace(&api, "default").unwrap();
            assert!(api.get_object("", "namespaces", "", "default").is_none());
        }
    }

    #[test]
    fn binding_publishes_volume_name_and_claim_protection_together() {
        let api = open(None);
        volume(&api, "original", "Retain");
        let mut legacy = claim(&api, "", "1Gi");
        legacy["metadata"]["finalizers"] = json!([]);
        api.update_object("", "persistentvolumeclaims", legacy)
            .unwrap();
        let mut watch = api.store().subscribe(None).unwrap().live;

        reconcile_claim(&api, "default", "data").unwrap();

        let first_binding = std::iter::from_fn(|| watch.try_recv().ok())
            .find(|event| {
                event.key.resource == "persistentvolumeclaims"
                    && s(&event.object, "/spec/volumeName") == "original"
            })
            .expect("claim binding was published");
        assert!(has_finalizer(&first_binding.object, CLAIM_PROTECTION));
        assert!(bound_to(&get_pv(&api, "original"), &get_claim(&api)));
    }

    #[test]
    fn legacy_claim_delete_waits_for_finished_scheduled_pod_even_without_the_pv() {
        for phase in ["Succeeded", "Failed"] {
            let api = open(None);
            volume(&api, "original", "Retain");
            claim(&api, "original", "1Gi");
            reconcile_claim(&api, "default", "data").unwrap();
            let mut old = get_claim(&api);
            old["metadata"]["finalizers"] = Value::Null;
            old["metadata"]["annotations"]
                .as_object_mut()
                .unwrap()
                .remove(BOUND_VOLUME_UID);
            api.update_object("", "persistentvolumeclaims", old)
                .unwrap();
            let pod = consumer(&api, phase);

            api.delete_named("", "persistentvolumeclaims", "default", "data")
                .unwrap();
            let deleting = get_claim(&api);
            assert!(util::is_deleting(&deleting));
            assert!(has_finalizer(&deleting, CLAIM_PROTECTION));
            api.store()
                .delete(
                    &crate::kube::store::ObjectKey::new("", "persistentvolumes", "", "original"),
                    None,
                )
                .unwrap();
            reconcile_claim(&api, "default", "data").unwrap();
            assert_eq!(get_claim(&api), deleting);

            api.delete_current("", "pods", &pod).unwrap();
            reconcile_claim(&api, "default", "data").unwrap();
            assert!(
                api.get_object("", "persistentvolumeclaims", "default", "data")
                    .is_none()
            );
        }
    }

    #[test]
    fn a_bound_claim_repairs_its_reservation_and_reports_foreign_claim_uid() {
        let api = open(None);
        volume(&api, "original", "Retain");
        claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        let claim = get_claim(&api);
        let mut pv = get_pv(&api, "original");
        let reference = pv["spec"]["claimRef"].clone();

        for reservation in [Value::Null, json!({"namespace": "default", "name": "data"})] {
            pv["spec"]["claimRef"] = reservation;
            let unreserved = api.update_object("", "persistentvolumes", pv).unwrap();
            assert!(!mountable(&unreserved, &claim));
            reconcile_claim(&api, "default", "data").unwrap();
            pv = get_pv(&api, "original");
            assert_eq!(pv["spec"]["claimRef"], reference);
            assert!(mountable(&pv, &get_claim(&api)));
        }

        pv["spec"]["claimRef"]["uid"] = json!("foreign");
        api.update_object("", "persistentvolumes", pv).unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        assert_eq!(s(&get_claim(&api), "/status/phase"), "Lost");
        assert_eq!(s(&get_claim(&api), "/spec/volumeName"), "original");
        assert_eq!(
            s(&get_pv(&api, "original"), "/spec/claimRef/uid"),
            "foreign"
        );
    }

    #[test]
    fn released_local_volume_becomes_available_after_removing_the_previous_uid() {
        for new_reservation in [
            Value::Null,
            json!({"namespace": "default", "name": "replacement"}),
        ] {
            let api = open(None);
            let mut pv = volume(&api, "retained", "Retain");
            pv["spec"]["claimRef"] =
                json!({"namespace": "default", "name": "gone", "uid": "old-claim"});
            api.update_object("", "persistentvolumes", pv).unwrap();
            reconcile_volume(&api, "retained").unwrap();

            let mut pv = get_pv(&api, "retained");
            assert_eq!(s(&pv, "/status/phase"), "Released");
            pv["spec"]["claimRef"] = new_reservation.clone();
            api.update_object("", "persistentvolumes", pv).unwrap();
            reconcile_volume(&api, "retained").unwrap();

            let pv = get_pv(&api, "retained");
            assert_eq!(s(&pv, "/status/phase"), "Available");
            assert_eq!(pv["spec"]["claimRef"], new_reservation);
        }
    }

    #[tokio::test]
    async fn deleting_a_pv_reconciles_the_claim_to_lost_and_a_replacement_stays_unbound() {
        let api = std::sync::Arc::new(open(None));
        volume(&api, "original", "Retain");
        claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        let controller = tokio::spawn(super::super::run(api.clone()));
        // Make sure the controller has already subscribed to the store.
        tokio::task::yield_now().await;
        api.store()
            .delete(
                &crate::kube::store::ObjectKey::new("", "persistentvolumes", "", "original"),
                None,
            )
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while s(&get_claim(&api), "/status/phase") != "Lost" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        controller.abort();
        volume(&api, "original", "Retain");
        reconcile_claim(&api, "default", "data").unwrap();
        assert_eq!(s(&get_claim(&api), "/status/phase"), "Lost");
        assert_eq!(s(&get_pv(&api, "original"), "/spec/claimRef/uid"), "");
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
    fn a_tracked_claim_protects_a_deleting_pv_with_a_cleared_or_conflicting_reservation() {
        for reservation in [
            Value::Null,
            json!({"namespace": "default", "name": "data", "uid": "foreign"}),
        ] {
            let api = open(None);
            volume(&api, "original", "Delete");
            claim(&api, "original", "1Gi");
            reconcile_claim(&api, "default", "data").unwrap();
            let mut pv = get_pv(&api, "original");
            let uid = util::uid(&pv);
            assert!(bound_to(&pv, &get_claim(&api)));
            assert_eq!(recorded_volume_uid(&get_claim(&api)), uid);

            pv["spec"]["claimRef"] = reservation.clone();
            api.update_object("", "persistentvolumes", pv).unwrap();
            if !reservation.is_null() {
                // A conflicting reservation cannot trigger automatic reclaim either.
                reconcile_volume(&api, "original").unwrap();
                assert!(!util::is_deleting(&get_pv(&api, "original")));
            }
            // Delete before claim reconciliation can repair the reservation.
            api.delete_named("", "persistentvolumes", "", "original")
                .unwrap();

            for phase in ["Bound", "Lost"] {
                assert_eq!(s(&get_claim(&api), "/status/phase"), phase);
                reconcile_volume(&api, "original").unwrap();
                let deleting = get_pv(&api, "original");
                assert!(util::is_deleting(&deleting));
                assert_eq!(deleting["spec"]["claimRef"], reservation);
                assert!(has_finalizer(&deleting, VOLUME_PROTECTION));
                assert!(!reclaim_requested(&deleting, "worker"));
                complete_reclaim(&api, "worker", "original", &uid).unwrap();
                assert_eq!(get_pv(&api, "original"), deleting);
                reconcile_claim(&api, "default", "data").unwrap();
            }

            api.delete_named("", "persistentvolumeclaims", "default", "data")
                .unwrap();
            reconcile_claim(&api, "default", "data").unwrap();
            reconcile_volume(&api, "original").unwrap();
            assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
            complete_reclaim(&api, "worker", "original", &uid).unwrap();
            assert!(
                api.get_object("", "persistentvolumes", "", "original")
                    .is_none()
            );
        }
    }

    #[test]
    fn a_lost_claim_for_another_pv_uid_does_not_protect_a_replacement() {
        let api = open(None);
        let original = volume(&api, "original", "Delete");
        let claim = claim(&api, "original", "1Gi");
        reconcile_claim(&api, "default", "data").unwrap();
        let reference = get_pv(&api, "original")["spec"]["claimRef"].clone();
        api.store()
            .delete(
                &crate::kube::store::ObjectKey::new("", "persistentvolumes", "", "original"),
                None,
            )
            .unwrap();
        let mut replacement = volume(&api, "original", "Delete");
        assert_ne!(util::uid(&replacement), util::uid(&original));
        replacement["spec"]["claimRef"] = reference;
        api.update_object("", "persistentvolumes", replacement)
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        let lost = get_claim(&api);
        assert_eq!(s(&lost, "/status/phase"), "Lost");
        assert_eq!(recorded_volume_uid(&lost), util::uid(&original));
        assert!(reserved_uid_matches(&get_pv(&api, "original"), &claim));

        api.delete_named("", "persistentvolumes", "", "original")
            .unwrap();
        reconcile_volume(&api, "original").unwrap();
        assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
        assert_eq!(get_claim(&api), lost);
    }

    #[test]
    fn prebound_local_block_checks_requirements_and_protects_only_the_api_object() -> anyhow::Result<()> {
        let api = open(None);
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata":{"name":"disk"}, "spec":{
                "local":{"path":"/srv/disk"}, "volumeMode":"Block", "storageClassName":"disks",
                "persistentVolumeReclaimPolicy":"Delete", "accessModes":["ReadWriteOnce"],
                "capacity":{"storage":"1Gi"}, "nodeAffinity":{"required":{"nodeSelectorTerms":[
                    {"matchExpressions":[{"key":"kubernetes.io/hostname","operator":"In","values":["worker"]}]}
                ]}}
            }
        }))?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"data"}, "spec":{"volumeName":"disk", "storageClassName":"disks",
                "volumeMode":"Block", "accessModes":["ReadWriteOnce"], "resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        assert!(prebound_block(&pv, &claim));
        for (field, value) in [
            ("volumeMode", json!("Filesystem")), ("volumeName", json!("")),
            ("storageClassName", json!("other")), ("accessModes", json!(["ReadWriteMany"])),
            ("resources", json!({"requests":{"storage":"2Gi"}})),
            ("dataSource", json!({"kind":"PersistentVolumeClaim","name":"other"})),
        ] {
            let mut wrong = claim.clone();
            wrong["spec"][field] = value;
            assert!(!prebound_block(&pv, &wrong), "{field}");
        }
        for (field, value) in [
            ("volumeMode", json!("Filesystem")), ("nodeAffinity", Value::Null),
            ("local", json!({"path":"/var/lib/litek8s/volumes/disk"})),
            ("local", json!({"path":"/srv/../disk"})), ("hostPath", json!({"path":"/extra"})),
        ] {
            let mut wrong = pv.clone();
            wrong["spec"][field] = value;
            assert!(!prebound_block(&wrong, &claim), "{field}");
        }
        reconcile_claim(&api, "default", "data")?;
        api.delete_named("", "persistentvolumes", "", "disk")?;
        reconcile_volume(&api, "disk")?;
        let deleting = get_pv(&api, "disk");
        assert!(has_finalizer(&deleting, VOLUME_PROTECTION));
        assert!(!has_finalizer(&deleting, RECLAIM_FINALIZER));
        assert!(!reclaim_requested(&deleting, "worker"));
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        reconcile_claim(&api, "default", "data")?;
        reconcile_volume(&api, "disk")?;
        assert!(api.get_object("", "persistentvolumes", "", "disk").is_none());
        Ok(())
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
        assert!(reconcile_volume(&api, "original").unwrap().is_none());
        complete_reclaim(&api, "other", "original", &uid).unwrap();
        complete_reclaim(&api, "worker", "original", "stale").unwrap();
        assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
        complete_reclaim(&api, "worker", "original", &uid).unwrap();
        assert!(
            api.get_object("", "persistentvolumes", "", "original")
                .is_none()
        );
    }

    fn legacy_bound_claim(api: &ApiState) -> Value {
        let mut claim = claim(api, "original", "1Gi");
        claim["metadata"]["annotations"] = json!({"pv.kubernetes.io/bind-completed": "yes"});
        let claim = api
            .update_object("", "persistentvolumeclaims", claim)
            .unwrap();
        let mut status = claim.clone();
        status["status"] = json!({"phase": "Bound"});
        api.update_status("", "persistentvolumeclaims", status)
            .unwrap()
    }

    #[test]
    fn legacy_completed_claim_holds_reclaim_before_uid_adoption() {
        for reservation in [
            Value::Null,
            json!({"namespace": "default", "name": "other", "uid": "foreign"}),
        ] {
            let api = open(None);
            let mut pv = volume(&api, "original", "Delete");
            pv["spec"]["claimRef"] = reservation;
            api.update_object("", "persistentvolumes", pv).unwrap();
            let claim = legacy_bound_claim(&api);
            assert!(recorded_volume_uid(&claim).is_empty());
            assert!(binding_completed(&claim));
            consumer(&api, "Running");

            api.delete_named("", "persistentvolumes", "", "original")
                .unwrap();
            assert!(reconcile_volume(&api, "original").unwrap().is_none());
            let deleting = get_pv(&api, "original");
            assert!(util::is_deleting(&deleting));
            assert!(has_finalizer(&deleting, VOLUME_PROTECTION));
            assert!(!reclaim_requested(&deleting, "worker"));

            api.delete_named("", "pods", "default", "consumer").unwrap();
            api.delete_named("", "persistentvolumeclaims", "default", "data")
                .unwrap();
            reconcile_claim(&api, "default", "data").unwrap();
            assert!(
                api.get_object("", "persistentvolumeclaims", "default", "data")
                    .is_none()
            );
            reconcile_volume(&api, "original").unwrap();
            assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
        }
    }

    #[test]
    fn empty_claim_ref_waits_while_a_scheduled_pod_uses_the_named_claim() {
        let api = open(None);
        let mut pv = volume(&api, "original", "Delete");
        pv["spec"]["claimRef"] = Value::Null;
        api.update_object("", "persistentvolumes", pv).unwrap();
        claim(&api, "original", "1Gi");
        assert!(!binding_completed(&get_claim(&api)));
        consumer(&api, "Running");

        api.delete_named("", "persistentvolumes", "", "original")
            .unwrap();
        assert_eq!(
            reconcile_volume(&api, "original").unwrap(),
            Some(Duration::from_secs(5))
        );
        assert!(!reclaim_requested(&get_pv(&api, "original"), "worker"));

        api.delete_named("", "pods", "default", "consumer").unwrap();
        reconcile_volume(&api, "original").unwrap();
        assert!(reclaim_requested(&get_pv(&api, "original"), "worker"));
    }

    fn clear_protection(api: &ApiState, name: &str) {
        protect(
            api,
            "persistentvolumes",
            get_pv(api, name),
            VOLUME_PROTECTION,
            false,
        )
        .unwrap();
    }

    #[test]
    fn legacy_lost_claim_does_not_hold_a_replacement() {
        let api = open(None);
        let original = volume(&api, "original", "Delete");
        let original_uid = util::uid(&original).to_string();
        legacy_bound_claim(&api);
        api.store()
            .delete(
                &crate::kube::store::ObjectKey::new("", "persistentvolumes", "", "original"),
                None,
            )
            .unwrap();
        let replacement = volume(&api, "original", "Delete");
        let replacement_uid = util::uid(&replacement).to_string();
        assert_ne!(replacement_uid, original_uid);
        let mut lost = get_claim(&api);
        lost["status"]["phase"] = json!("Lost");
        api.update_status("", "persistentvolumeclaims", lost)
            .unwrap();
        assert!(recorded_volume_uid(&get_claim(&api)).is_empty());
        assert!(claim_is_lost(&get_claim(&api)));

        api.delete_named("", "persistentvolumes", "", "original")
            .unwrap();
        consumer(&api, "Running");
        assert!(reconcile_volume(&api, "original").unwrap().is_some());
        assert!(!reclaim_requested(&get_pv(&api, "original"), "worker"));

        api.delete_named("", "pods", "default", "consumer").unwrap();
        reconcile_volume(&api, "original").unwrap();
        let deleting = get_pv(&api, "original");
        assert!(reclaim_requested(&deleting, "worker"));
        assert_eq!(
            reclaim_action(&api, "worker", Some(&deleting), &replacement_uid),
            ReclaimAction::Send
        );
        assert!(authorized_reclaim(&api, "worker", "original").is_some());
    }

    #[test]
    fn persisted_reclaim_waits_for_live_holders_on_either_side_of_the_write() {
        let api = open(None);
        let mut pv = volume(&api, "original", "Delete");
        pv["spec"]["claimRef"] = Value::Null;
        api.update_object("", "persistentvolumes", pv).unwrap();
        legacy_bound_claim(&api);
        consumer(&api, "Running");
        let uid = util::uid(&get_pv(&api, "original")).to_string();

        api.delete_named("", "persistentvolumes", "", "original")
            .unwrap();
        assert!(reconcile_volume(&api, "original").unwrap().is_none());
        let before = get_pv(&api, "original");
        assert!(has_finalizer(&before, VOLUME_PROTECTION));
        assert!(!reclaim_requested(&before, "worker"));
        assert!(matches!(
            reclaim_action(&api, "worker", Some(&before), &uid),
            ReclaimAction::Drop
        ));
        assert!(authorized_reclaim(&api, "worker", "original").is_none());

        clear_protection(&api, "original");
        let persisted = get_pv(&api, "original");
        assert!(reclaim_requested(&persisted, "worker"));
        assert!(reclaim_blocked(&api, &persisted));
        assert!(matches!(
            reclaim_action(&api, "worker", Some(&persisted), &uid),
            ReclaimAction::Wait
        ));
        assert!(authorized_reclaim(&api, "worker", "original").is_none());

        api.delete_named("", "pods", "default", "consumer").unwrap();
        api.delete_named("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        let released = get_pv(&api, "original");
        assert!(persisted_reclaim_is_safe(&api, "worker", &released));
        assert!(matches!(
            reclaim_action(&api, "worker", Some(&released), &uid),
            ReclaimAction::Send
        ));
        assert_eq!(
            util::uid(&authorized_reclaim(&api, "worker", "original").unwrap()),
            uid
        );
    }

    #[test]
    fn mounted_legacy_claim_marked_lost_still_holds_its_pv() {
        let api = open(None);
        let mut pv = volume(&api, "original", "Delete");
        legacy_bound_claim(&api);
        consumer(&api, "Running");
        pv["spec"]["claimRef"] = json!({"namespace": "default", "name": "other", "uid": "foreign"});
        api.update_object("", "persistentvolumes", pv).unwrap();
        reconcile_claim(&api, "default", "data").unwrap();
        let lost = get_claim(&api);
        assert!(claim_is_lost(&lost));
        assert!(recorded_volume_uid(&lost).is_empty());

        api.delete_named("", "persistentvolumes", "", "original").unwrap();
        clear_protection(&api, "original");
        let deleting = get_pv(&api, "original");
        let uid = util::uid(&deleting);
        assert!(reclaim_requested(&deleting, "worker"));
        assert_eq!(reclaim_action(&api, "worker", Some(&deleting), &uid), ReclaimAction::Wait);
        assert!(authorized_reclaim(&api, "worker", "original").is_none());

        api.delete_named("", "pods", "default", "consumer").unwrap();
        assert!(authorized_reclaim(&api, "worker", "original").is_some());
    }
}
