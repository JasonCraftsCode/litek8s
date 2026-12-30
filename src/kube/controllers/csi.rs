//! Bind CSI PVs and coordinate external provisioners and
//! attachers. The sidecars own operations on the storage system.

pub(crate) mod stage;
pub(crate) mod selinux;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::util::{self, s};
use crate::kube::quantity;
use crate::kube::server::{ApiError, ApiState};
use crate::kube::store::{ObjectKey, Store};

pub(crate) const GROUP: &str = "storage.k8s.io";
pub(crate) const ATTRIBUTES_CLASSES: &str = "volumeattributesclasses";
const VAC_PROTECTION: &str = "kubernetes.io/vac-protection";
pub(crate) const SELECTED_NODE: &str = "volume.kubernetes.io/selected-node";
const PROVISIONER: &str = "volume.kubernetes.io/storage-provisioner";
const PRE_RESIZE_CAPACITY: &str = "volume.alpha.kubernetes.io/pre-resize-capacity";
pub(super) const CLAIM_PROTECTION: &str = "kubernetes.io/pvc-protection";
pub(crate) const VOLUME_PROTECTION: &str = "kubernetes.io/pv-protection";
pub(crate) const POD_PROTECTION: &str = "storage.litek8s.dev/csi-pod-cleanup";
pub(crate) const NAMESPACE_PROTECTION: &str = "storage.litek8s.dev/csi-namespace-cleanup";
const EXCLUSIVE_CONSUMER: &str = "storage.litek8s.dev/csi-exclusive-consumer";
/// Claim name and UID pairs observed in the same Pod write as `nodeName`.
pub(crate) const VOLUME_ASSIGNMENT: &str = "storage.litek8s.dev/volume-assignment";
/// Per-claim reservation committed on the PVC before that Pod write.
///
/// `podUid=claimUid@expiresAtUnixSeconds`, comma-separated. Installing the
/// pending hold and PVC protection is one resourceVersion-guarded write.
const CLAIM_RESERVATION: &str = "storage.litek8s.dev/assignment-reservation";
const RESERVATION_SECONDS: i64 = 90;
const ATTACHMENT_PV_UID: &str = "storage.litek8s.dev/pv-uid";
const ATTACHMENT_CLAIM: &str = "storage.litek8s.dev/claim-binding";
/// Pod UIDs this attachment was published for. Comma-separated.
const ATTACHMENT_PODS: &str = "storage.litek8s.dev/pod-uids";
/// NoAttach publications. One record per Pod, semicolon-separated:
/// `pvUid,claimNs,claimName,claimUid,podNs,podName,podUid,node,driver[,unstaging]`.
const PUBLICATIONS: &str = "storage.litek8s.dev/csi-publications";
const BOUND_BY_CONTROLLER: &str = "pv.kubernetes.io/bound-by-controller";

pub(crate) fn verify_disabled(store: &Store) -> anyhow::Result<()> {
    use super::local_volume::has_finalizer;
    let live = store
        .any("", "persistentvolumes", None, |pv| !driver(pv).is_empty() && has_finalizer(pv, VOLUME_PROTECTION))
        || store
            .any("", "persistentvolumeclaims", None, |claim| has_finalizer(claim, CLAIM_PROTECTION) && claim_uses_csi(store, claim))
        || store
            .any("", "namespaces", None, |namespace| has_finalizer(namespace, NAMESPACE_PROTECTION))
        || store.any("", "pods", None, pod_protected);
    anyhow::ensure!(
        !live,
        "the cluster still has CSI claims or finalizers; finish CSI cleanup before disabling it"
    );
    Ok(())
}

/// Prefer the named volume and current class over provisioner metadata
/// copied from another claim or retained after a class change.
pub(super) fn claim_uses_csi(store: &Store, claim: &Value) -> bool {
    let name = s(claim, "/spec/volumeName");
    if !name.is_empty()
        && let Some(pv) = store.get(&ObjectKey::new("", "persistentvolumes", "", name))
    {
        return !driver(&pv).is_empty();
    }
    if !super::local_volume::recorded_volume_uid(claim).is_empty() {
        return false;
    }
    if let Some(class) = stored_class(store, claim) {
        return external_class(&class);
    }
    let provisioner = claim["metadata"]["annotations"][PROVISIONER]
        .as_str()
        .unwrap_or_default();
    is_external_provisioner(provisioner)
}

pub(crate) fn protected_children(
    api: &ApiState,
    namespace: &str,
) -> Vec<crate::kube::store::ObjectKey> {
    let enable_csi = api.integrations().enable_csi;
    api.store()
        .objects_in_namespace(namespace)
        .into_iter()
        .filter(|(key, object)| {
            protected_child(key, object, enable_csi)
                || (api.integrations().enable_dra && super::dra::protected_child(key, object))
        })
        .map(|(key, _)| key)
        .collect()
}

pub(crate) fn protected_child(key: &crate::kube::store::ObjectKey, object: &Value, enable_csi: bool) -> bool {
    let entries = object.pointer("/metadata/finalizers").and_then(Value::as_array);
    match (key.group.as_str(), key.resource.as_str()) {
        ("", "pods") => entries.is_some_and(|entries| entries.iter().any(|entry| entry == POD_PROTECTION)),
        ("", "persistentvolumeclaims") => entries.is_some_and(|entries| {
            entries.iter().any(|entry| entry == CLAIM_PROTECTION)
                || (enable_csi && !entries.is_empty() && util::is_deleting(object)
                    && crate::kube::defaults::snapshot_source(object).is_some())
        }),
        // The snapshot controller records Delete-policy cleanup on the
        // VolumeSnapshot finalizer. While CSI hands snapshots to that
        // controller, namespace deletion has to leave the object in place.
        // Other custom resources keep the direct namespace delete.
        ("snapshot.storage.k8s.io", "volumesnapshots") => enable_csi && entries.is_some_and(|entries| !entries.is_empty()),
        _ => false,
    }
}

/// Pending claims that restore a snapshot this namespace is still waiting on.
///
/// Snapshot-controller v8.2.0 treats a Pending claim's `spec.dataSource`
/// as a restore in progress. Namespace deletion requests deletion of those
/// claims even when they could eventually bind. The normal PVC delete path
/// honors any protection finalizer already installed.
fn pending_restore_claims(api: &ApiState, namespace: &str, snapshots: &BTreeSet<String>) -> Vec<crate::kube::store::ObjectKey> {
    if snapshots.is_empty() {
        return Vec::new();
    }
    api.store().list("", "persistentvolumeclaims", Some(namespace)).0.into_iter().filter_map(|claim| {
        let source = crate::kube::defaults::snapshot_source(&claim)?;
        let name = source.get("name").and_then(Value::as_str)?;
        if !snapshots.contains(name) {
            return None;
        }
        let source_namespace = source.get("namespace").and_then(Value::as_str).unwrap_or("");
        if !source_namespace.is_empty() && source_namespace != namespace {
            return None;
        }
        let phase = s(&claim, "/status/phase");
        if phase != "Pending" && !phase.is_empty() {
            return None;
        }
        Some(crate::kube::store::ObjectKey::new("", "persistentvolumeclaims", namespace, &util::name(&claim)))
    }).collect()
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
    if api.store().has_resource_in_namespace("", "pods", namespace) {
        return super::misc::reconcile_namespace(api, namespace);
    }
    let mut children = protected_children(api, namespace);
    // Snapshot controller v8.2.0 will not drop a snapshot finalizer while a
    // Pending restore claim still names the snapshot. Those claims join the
    // deletion list with their Pods so namespace deletion can proceed even
    // if provisioning or binding never completes.
    let snapshots = children
        .iter()
        .filter(|child| child.group == "snapshot.storage.k8s.io" && child.resource == "volumesnapshots")
        .map(|child| child.name.clone())
        .collect::<BTreeSet<_>>();
    for claim in pending_restore_claims(api, namespace, &snapshots) {
        if !children.contains(&claim) {
            children.push(claim);
        }
    }
    if children.is_empty() {
        return super::misc::reconcile_namespace(api, namespace);
    }
    let claims_to_delete: BTreeSet<_> = children
        .iter()
        .filter(|child| child.resource == "persistentvolumeclaims")
        .map(|child| child.name.clone())
        .collect();
    for pod in api.store().list("", "pods", Some(namespace)).0 {
        if claims(&pod).any(|name| claims_to_delete.contains(name.as_ref()))
            || (api.integrations().enable_dra && super::dra::has_claims(&pod))
        {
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

pub(crate) fn claim_name<'a>(pod: &Value, volume: &'a Value) -> Option<std::borrow::Cow<'a, str>> {
    volume.pointer("/persistentVolumeClaim/claimName").and_then(Value::as_str)
        .map(std::borrow::Cow::Borrowed)
        .or_else(|| super::ephemeral_volume::name(pod, volume).map(std::borrow::Cow::Owned))
}

pub(crate) fn claims(pod: &Value) -> impl Iterator<Item = std::borrow::Cow<'_, str>> {
    pod["spec"]["volumes"].as_array().into_iter().flatten().filter_map(|v| claim_name(pod, v))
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

pub(crate) fn assignment_annotation(pod: &Value) -> &str {
    s(pod, "/metadata/annotations/storage.litek8s.dev~1volume-assignment")
}

/// `name=uid` pairs written with `nodeName`. Names and UIDs contain neither `,` nor `=`.
pub(crate) fn assignment_pairs(pod: &Value) -> Vec<(&str, &str)> {
    assignment_annotation(pod)
        .split(',')
        .filter_map(|entry| entry.split_once('='))
        .filter(|(name, uid)| !name.is_empty() && !uid.is_empty())
        .collect()
}

pub(crate) fn assignment_covers(pod: &Value, claim: &str, uid: &str) -> bool {
    assignment_pairs(pod).into_iter().any(|(name, recorded)| name == claim && recorded == uid)
}

/// The assignment names this claim for a different UID.
pub(crate) fn assignment_conflicts(pod: &Value, claim: &str, uid: &str) -> bool {
    assignment_pairs(pod)
        .into_iter()
        .any(|(name, recorded)| name == claim && recorded != uid)
}

/// Reserve each referenced claim, then record `name=uid` on the Pod.
///
/// Callers use this for every path that sets `nodeName`: the scheduler, the
/// binding endpoint, HTTP POST, server-side apply create, and a spec update
/// that assigns a Pod. A client-supplied annotation is replaced. A later
/// update does not call this, so a claim mounted afterwards is not added to
/// the record.
///
/// The reservation is an ordinary PVC update fenced by that object's
/// resourceVersion. Deletion is itself an update, so it conflicts with the
/// version that was read while `deletionTimestamp` was absent; the retry
/// then sees the timestamp and refuses the assignment. This does not add a
/// Raft field or a cross-object precondition.
///
/// Mixed version: an older leader still writes `nodeName` with only the Pod's
/// resourceVersion and no reservation. A bare `nodeName` is not recovered
/// onto a deleting claim. It cannot be told apart from a `nodeName` written
/// after deletion, and the Pod-wide cleanup finalizer is not evidence for a
/// claim the assignment does not name. That skew is not a safe fence.
pub(crate) fn prepare_volume_assignment(
    api: &ApiState,
    ns: &str,
    pod: &mut Value,
    commit: bool,
) -> Result<(), ApiError> {
    remove_assignment(pod);
    if s(pod, "/spec/nodeName").is_empty() {
        return Ok(());
    }
    let pod_uid = util::uid(pod);
    if pod_uid.is_empty() {
        return Err(ApiError::bad_request(
            "pod UID is required to reserve volume claims",
        ));
    }
    let mut records = Vec::new();
    for claim_name in claims(pod) {
        let Some(uid) = reserve_claim(api, ns, &claim_name, pod, commit && api.integrations().enable_csi)? else {
            continue;
        };
        records.push(format!("{claim_name}={uid}"));
    }
    if records.is_empty() {
        return Ok(());
    }
    set_annotation(pod, VOLUME_ASSIGNMENT, &records.join(","));
    Ok(())
}

fn remove_assignment(pod: &mut Value) {
    if let Some(annotations) = pod.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
        annotations.remove(VOLUME_ASSIGNMENT);
    }
}

pub(crate) fn preserve_assignment(old: &Value, pod: &mut Value) {
    let assignment = assignment_annotation(old);
    if assignment.is_empty() {
        remove_assignment(pod);
    } else {
        set_annotation(pod, VOLUME_ASSIGNMENT, assignment);
    }
}

pub(crate) fn reservation_annotation(claim: &Value) -> &str {
    s(
        claim,
        "/metadata/annotations/storage.litek8s.dev~1assignment-reservation",
    )
}

/// The pending assignment and its protection belong to the server. An
/// ordinary client write must not drop them while a Pod write is in flight.
pub(crate) fn restore_claim_reservations(record: &str, claim: &mut Value) {
    if record.is_empty() {
        if let Some(annotations) = claim.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
            annotations.remove(CLAIM_RESERVATION);
        }
        return;
    }
    set_annotation(claim, CLAIM_RESERVATION, record);
    let now = chrono::Utc::now().timestamp();
    if reservations(claim).any(|(_, uid, expires)| uid == util::s(claim, "/metadata/uid") && expires > now) {
        set_finalizer(claim, CLAIM_PROTECTION, true);
    }
}

pub(crate) fn publication_keys(group: &str, resource: &str) -> &'static [&'static str] {
    match (group, resource) {
        ("", "persistentvolumes") => &[PUBLICATIONS],
        (GROUP, "volumeattachments") => &[ATTACHMENT_PV_UID, ATTACHMENT_CLAIM, ATTACHMENT_PODS],
        _ => &[],
    }
}

pub(crate) fn restore_publication_annotations(
    keys: &[&str],
    saved: Option<&Value>,
    object: &mut Value,
) {
    for key in keys {
        if let Some(value) = saved.and_then(|annotations| annotations.get(*key)).and_then(Value::as_str) {
            set_annotation(object, key, value);
        } else if let Some(annotations) = object.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
            annotations.remove(*key);
        }
    }
}

fn reservations(claim: &Value) -> impl Iterator<Item = (&str, &str, i64)> {
    reservation_annotation(claim).split(',').filter_map(|entry| {
        let (pod, rest) = entry.split_once('=')?;
        let (uid, expires) = rest.split_once('@')?;
        Some((pod, uid, expires.parse().ok()?))
    })
}

pub(super) fn has_pending_assignment(claim: &Value) -> bool {
    let uid = s(claim, "/metadata/uid");
    let now = chrono::Utc::now().timestamp();
    reservations(claim).any(|(_, claim_uid, expires)| claim_uid == uid && expires > now)
}

/// The reservation covers the gap before nodeName and VOLUME_ASSIGNMENT
/// commit together. Once that exact Pod and claim UID pair is visible,
/// scheduled-Pod and publication protection take over. Leaving the hold
/// until expiry can outlive a short-lived workload and its provisioner.
fn retire_observed_assignments(api: &ApiState, claim: &Value, pods: &[Value]) -> Result<(), ApiError> {
    let record = reservation_annotation(claim);
    if record.is_empty() {
        return Ok(());
    }
    let name = s(claim, "/metadata/name");
    let uid = s(claim, "/metadata/uid");
    let observed: BTreeSet<_> = pods.iter()
        .filter(|pod| assigned_consumer(pod, name) && assignment_covers(pod, name, uid))
        .map(|pod| s(pod, "/metadata/uid"))
        .collect();
    let pending = reservations(claim)
        .filter(|(pod, reserved, _)| *reserved != uid || !observed.contains(pod))
        .map(|(pod, reserved, expiry)| format!("{pod}={reserved}@{expiry}"))
        .collect::<Vec<_>>().join(",");
    if pending != record {
        let mut updated = claim.clone();
        restore_claim_reservations(&pending, &mut updated);
        api.update_object("", "persistentvolumeclaims", updated)?;
    }
    Ok(())
}

/// Commit a short pending hold before assigning the Pod. The ordinary
/// scheduled-Pod check takes over once the Pod write is observed. If the
/// request fails or the leader crashes, the pending hold expires.
fn reserve_claim(
    api: &ApiState,
    ns: &str,
    claim_name: &str,
    pod: &Value,
    commit: bool,
) -> Result<Option<String>, ApiError> {
    let pod_uid = s(pod, "/metadata/uid");
    let mut observed_uid = None;
    for _ in 0..8 {
        let Some(mut claim) = api.get_object("", "persistentvolumeclaims", ns, claim_name) else {
            if observed_uid.is_some() {
                break;
            }
            return Ok(None);
        };
        if !super::ephemeral_volume::allows(pod, &claim) {
            return Err(ApiError::bad_request("ephemeral claim belongs to another owner"));
        }
        if util::is_deleting(&claim) {
            return Err(ApiError::bad_request(format!(
                "persistentvolumeclaim \"{claim_name}\" is being deleted"
            )));
        }
        let uid = util::uid(&claim);
        if observed_uid.get_or_insert_with(|| uid.clone()) != &uid {
            break;
        }
        if uid.is_empty() {
            return Ok(None);
        }
        if !commit {
            return Ok(Some(uid));
        }
        // An assigned PVC can still reference a protected, deleting PV.
        // The matching helper intentionally excludes that PV from new
        // bindings and therefore cannot classify an existing one.
        let volume = s(&claim, "/spec/volumeName");
        let csi_volume = if volume.is_empty() {
            matching_volume(api, &claim, None)
        } else {
            api.get_object("", "persistentvolumes", "", volume)
        };
        if !claim_uses_csi(api.store(), &claim) && csi_volume.as_ref().is_none_or(|pv| !has_csi_source(pv)) {
            return Ok(Some(uid));
        }
        let now = chrono::Utc::now().timestamp();
        let expires = now + RESERVATION_SECONDS;
        let mut entries: Vec<_> = reservations(&claim)
            .filter(|(pod, claim_uid, expiry)| *pod != pod_uid && *claim_uid == uid && *expiry > now)
            .map(|(pod, uid, expiry)| format!("{pod}={uid}@{expiry}"))
            .collect();
        entries.push(format!("{pod_uid}={uid}@{expires}"));
        set_annotation(&mut claim, CLAIM_RESERVATION, &entries.join(","));
        set_finalizer(&mut claim, CLAIM_PROTECTION, true);
        match api.update_object("", "persistentvolumeclaims", claim) {
            Ok(updated) if claim_protected(&updated) && !util::is_deleting(&updated)
                && reservations(&updated).any(|entry| entry == (pod_uid, uid.as_str(), expires)) =>
            {
                return Ok(Some(uid));
            }
            Ok(_) => return Err(ApiError::bad_request(format!(
                "persistentvolumeclaim \"{claim_name}\" changed during reservation admission"
            ))),
            Err(error) if error.is_conflict() => continue,
            Err(error) if error.is_not_found() => break,
            Err(error) => return Err(error),
        }
    }
    Err(ApiError::new(
        hyper::StatusCode::CONFLICT,
        "Conflict",
        format!("persistentvolumeclaim \"{claim_name}\" changed while reserving it"),
    ))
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

pub(crate) use super::local_volume::volume_mode;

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

/// A sidecar can send a versionless status patch after an old attachment
/// was deleted. Give every creation its own name so the patch cannot apply
/// to a later attachment of the same PV or node.
fn attachment_name() -> String {
    format!("csi-{}", crate::kube::server::random_uid())
}

pub(crate) fn selected_node(claim: &Value) -> &str {
    s(
        claim,
        "/metadata/annotations/volume.kubernetes.io~1selected-node",
    )
}

pub(crate) fn class(api: &ApiState, claim: &Value) -> Option<Value> {
    stored_class(api.store(), claim)
}

fn stored_class(store: &Store, claim: &Value) -> Option<Value> {
    store.get(&ObjectKey::new(
        GROUP,
        "storageclasses",
        "",
        s(claim, "/spec/storageClassName"),
    ))
}

pub(crate) fn external_class(class: &Value) -> bool {
    is_external_provisioner(s(class, "/provisioner"))
}

fn is_external_provisioner(provisioner: &str) -> bool {
    !matches!(
        provisioner,
        "" | "kubernetes.io/no-provisioner" | super::local_volume::PROVISIONER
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
    let metadata = &mut obj["metadata"];
    if !metadata.is_object() {
        *metadata = json!({});
    }
    let annotations = &mut metadata["annotations"];
    if !annotations.is_object() {
        *annotations = json!({});
    }
    annotations[key] = json!(value);
}

pub(crate) fn claim_protected(claim: &Value) -> bool {
    claim
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .is_some_and(|finalizers| finalizers.iter().any(|f| f == CLAIM_PROTECTION))
}

fn binding_completed(claim: &Value) -> bool {
    claim
        .pointer("/metadata/annotations/pv.kubernetes.io~1bind-completed")
        .and_then(Value::as_str)
        .is_some()
}

/// Return a matching named or available CSI PV.
pub(crate) fn matching_volume(
    api: &ApiState,
    claim: &Value,
    node: Option<&Value>,
) -> Option<Value> {
    let requested = s(claim, "/spec/volumeName");
    let candidates = if requested.is_empty() {
        api.store().list("", "persistentvolumes", None).0
    } else {
        api.get_object("", "persistentvolumes", "", requested)
            .into_iter()
            .collect()
    };
    matching_candidate(claim, node, candidates.iter()).cloned()
}

/// Use the same matching rules when the scheduler simulates binding on each node.
pub(super) fn matching_candidate<'a>(
    claim: &Value,
    node: Option<&Value>,
    candidates: impl Iterator<Item = &'a Value>,
) -> Option<&'a Value> {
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
    // A restore must wait for the CSI provisioner to reserve restored data
    // for this claim generation. A free volume may contain unrelated data.
    let needs_reservation = binding_completed(claim)
        || crate::kube::defaults::snapshot_source(claim).is_some();
    candidates
        .filter_map(|pv| {
            if driver(pv).is_empty()
                || util::is_deleting(pv)
                || volume_mode(pv) != volume_mode(claim)
                || node.is_some_and(|n| !super::scheduler::volume_fits_node(pv, n))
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
            // A PV-side reservation identifies the consumer before the
            // StorageClass filter for free volumes. A PVC naming a volume
            // does not establish such a reservation on its own.
            if s(pv, "/spec/storageClassName") != s(claim, "/spec/storageClassName") {
                if !prebound {
                    return None;
                }
                // The requested attributes class can change after binding.
                if !binding_completed(claim)
                    && s(pv, "/spec/volumeAttributesClassName") != s(claim, "/spec/volumeAttributesClassName")
                {
                    return None;
                }
            }
            // A retry can complete the status write for the existing
            // reservation. Never adopt a replacement by name alone.
            if needs_reservation && (!prebound || uid.is_empty() || s(pv, "/spec/claimRef/uid") != uid) {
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
                || (requested.is_empty() && !selector.matches(pv))
            {
                return None;
            }
            Some((!prebound, capacity, util::name(pv), pv))
        })
        .min_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)))
        .map(|(_, _, _, pv)| pv)
}

pub(crate) fn protect_claim(api: &ApiState, claim: &Value) -> Result<Value, ApiError> {
    protect(
        api,
        "persistentvolumeclaims",
        claim.clone(),
        CLAIM_PROTECTION,
        true,
    )
}

fn pre_resize_capacity(pv: &Value) -> Option<&Value> {
    let prior = &pv["metadata"]["annotations"][PRE_RESIZE_CAPACITY];
    (volume_mode(pv) == "Filesystem"
        && prior.is_string()
        && quantity::positive_units(prior).is_some()
        && quantity::cmp_exact(prior, &pv["spec"]["capacity"]["storage"]).is_some_and(|o| o.is_lt()))
        .then_some(prior)
}

pub(crate) fn bind(api: &ApiState, claim: &Value, mut pv: Value) -> Result<(), ApiError> {
    if !has_csi_source(&pv) {
        return Err(ApiError::bad_request("expected a CSI volume"));
    }
    if volume_mode(claim) != volume_mode(&pv) {
        return Err(ApiError::bad_request(
            "CSI claim and volume have different volume modes",
        ));
    }
    let claim = protect_claim(api, claim)?;
    let (ns, name) = util::ns_name(&claim);
    let pv_name = util::name(&pv);
    let reference = json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "namespace": ns, "name": name, "uid": util::uid(&claim)});
    // Write the finished-binding mark in the same PV update as claimRef,
    // before the claim update. A restart can then tell this binding from a
    // parent-format UID prebind, which the previous apiserver stored as
    // phase Bound merely because claimRef was set. Piece 2 owns protection
    // and reclaim of ordinary local claims; this mark is what Piece 6's
    // resync is allowed to trust.
    let mut record_binding = false;
    // Only a matching bound claim can confirm that the filesystem caught
    // up. Keep the marker during recovery or a concurrent backend resize.
    if pre_resize_capacity(&pv).is_some()
        && util::claim_bound_to_volume(&claim, &pv)
        && claim["status"]["allocatedResourceStatuses"]["storage"].is_null()
        && !util::condition(&claim, "FileSystemResizePending").is_some_and(|c| c["status"] == "True")
        && quantity::cmp_exact(&claim["status"]["capacity"]["storage"], &pv["spec"]["capacity"]["storage"])
            .is_some_and(|o| o.is_eq())
        && let Some(annotations) = pv["metadata"]["annotations"].as_object_mut()
    {
        annotations.remove(PRE_RESIZE_CAPACITY);
        record_binding = true;
    }
    if pv.pointer("/spec/claimRef") != Some(&reference) {
        pv["spec"]["claimRef"] = reference;
        record_binding = true;
    }
    if s(&pv, "/metadata/annotations/pv.kubernetes.io~1bound-by-controller") != "yes" {
        set_annotation(&mut pv, BOUND_BY_CONTROLLER, "yes");
        record_binding = true;
    }
    if record_binding {
        pv = api.update_object("", "persistentvolumes", pv)?;
    }
    pv = protect(api, "persistentvolumes", pv, VOLUME_PROTECTION, true)?;
    // Reconciliation must not continually replace the phase timestamp.
    if s(&pv, "/status/phase") != "Bound" {
        util::write_status(api, "", "persistentvolumes", &pv, json!({"phase": "Bound"}))?;
    }

    let mut bound = claim.clone();
    bound["spec"]["volumeName"] = json!(pv_name);
    set_annotation(&mut bound, "pv.kubernetes.io/bind-completed", "yes");
    set_annotation(&mut bound, "pv.kubernetes.io/bound-by-controller", "yes");
    bound = update_if_changed(api, "persistentvolumeclaims", &claim, bound)?;
    let mut status = bound.get("status").cloned().unwrap_or_else(|| json!({}));
    if s(&bound, "/status/phase") != "Bound" {
        status["capacity"] = pv["spec"]["capacity"].clone();
        // A retained PV may have grown offline and lost the original
        // claim before NodeExpandVolume. Carry the last filesystem size
        // and the outstanding expansion across that change of owner.
        if let Some(prior) = pre_resize_capacity(&pv) {
            status["capacity"]["storage"] = prior.clone();
            let mut conditions = util::conditions_of(&bound);
            conditions.retain(|condition| condition["type"] != "FileSystemResizePending");
            conditions.push(json!({
                "type": "FileSystemResizePending", "status": "True",
                "lastTransitionTime": util::rfc3339(util::now()),
                "message": "Waiting for node expansion of the retained filesystem",
            }));
            status["conditions"] = json!(conditions);
        }
    }
    // A static binding can complete before the first Pending status.
    // After binding the external resizer owns the confirmed class.
    if matches!(s(&bound, "/status/phase"), "" | "Pending") {
        if let Some(class) = pv["spec"]["volumeAttributesClassName"].as_str() {
            status["currentVolumeAttributesClassName"] = json!(class);
        } else if let Some(fields) = status.as_object_mut() {
            fields.remove("currentVolumeAttributesClassName");
        }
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
    // The class must authorize growth independently of the worker's
    // ability to expand this volume. Recovery can reduce the request.
    if order == Ordering::Greater
        && (s(old, "/spec/storageClassName") != s(new, "/spec/storageClassName")
            || !old_class.is_some_and(|class| class["allowVolumeExpansion"] == true))
    {
        return Err("the StorageClass must allow volume expansion");
    }
    if !supports_node_expansion(new) || volume.as_ref().is_some_and(|pv| !supports_node_expansion(pv)) {
        return Err("CSI expansion requires a writable ReadWriteOnce or ReadWriteOncePod filesystem");
    }
    if order == Ordering::Less
        && old.pointer("/status/capacity/storage").and_then(|size| quantity::cmp_exact(requested, size)) != Some(Ordering::Greater)
    {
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

pub(crate) fn protect(
    api: &ApiState, resource: &str, object: Value, name: &str, enabled: bool,
) -> Result<Value, ApiError> {
    protect_fenced(api, resource, object, name, enabled, Default::default())
}

pub(crate) fn protect_fenced(
    api: &ApiState, resource: &str, mut object: Value, name: &str, enabled: bool, fence: crate::kube::store::CommitFence,
) -> Result<Value, ApiError> {
    if set_finalizer(&mut object, name, enabled) {
        api.update_object_fenced("", resource, object, fence)
    } else {
        Ok(object)
    }
}

pub(super) fn set_finalizer(object: &mut Value, name: &str, enabled: bool) -> bool {
    let mut finalizers = object
        .pointer("/metadata/finalizers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let had = finalizers.iter().any(|f| f == name);
    if had == enabled {
        return false;
    }
    finalizers.retain(|f| f != name);
    if enabled {
        finalizers.push(json!(name));
    }
    object["metadata"]["finalizers"] = json!(finalizers);
    true
}

pub(crate) fn protect_attributes_class(class: &mut Value) {
    set_finalizer(class, VAC_PROTECTION, true);
}

fn claim_uses_class(claim: &Value, name: &str) -> bool {
    [
        "/spec/volumeAttributesClassName",
        "/status/currentVolumeAttributesClassName",
        "/status/modifyVolumeStatus/targetVolumeAttributesClassName",
    ].iter().any(|path| s(claim, path) == name)
}

/// Class references can outlive both the PVC's requested setting and the
/// PVC itself. Check all namespaces and retained PVs even with CSI disabled.
pub(super) fn reconcile_attributes_class(api: &ApiState, name: &str) -> Result<super::Requeue, ApiError> {
    let Some(class) = api.get_object(GROUP, ATTRIBUTES_CLASSES, "", name) else { return Ok(None) };
    reconcile_class_version(api, name, class)
}

/// Use the exact marked version for the initial check. An intervening
/// change must be resolved by normal reconciliation.
pub(crate) fn reconcile_class_version(api: &ApiState, name: &str, mut class: Value) -> Result<super::Requeue, ApiError> {
    let deleting = util::is_deleting(&class);
    if !set_finalizer(&mut class, VAC_PROTECTION, !deleting) {
        return Ok(None);
    }
    if deleting {
        // Recheck only terminating classes. A reference can move between
        // objects, so never infer absence from two different revisions.
        let (mut claims, claim_rv) = api.store().values("", "persistentvolumeclaims", None);
        let (mut volumes, volume_rv) = api.store().values("", "persistentvolumes", None);
        if claim_rv != volume_rv || claims.any(|claim| claim_uses_class(&claim, name))
            || volumes.any(|pv| s(&pv, "/spec/volumeAttributesClassName") == name)
        {
            return Ok(Some(std::time::Duration::from_secs(5)));
        }
    }
    api.update_object(GROUP, ATTRIBUTES_CLASSES, class)?;
    Ok(None)
}

pub(crate) fn reconcile_claim(
    api: &ApiState,
    ns: &str,
    name: &str,
    enable_csi: bool,
) -> Result<super::Requeue, ApiError> {
    let Some(mut claim) = api.get_object("", "persistentvolumeclaims", ns, name) else {
        return Ok(None);
    };
    // Piece 2 coordinates deletion and ordinary local binding.
    if !enable_csi || util::is_deleting(&claim) {
        return Ok(None);
    }
    let volume_name = s(&claim, "/spec/volumeName");
    let volume = api.get_object("", "persistentvolumes", "", volume_name);
    if super::local_volume::local_claim_source(api, &claim, volume.as_ref()) {
        return Ok(None);
    }
    if !volume_name.is_empty() && binding_completed(&claim) {
        let missing = volume.is_none();
        let misbound = volume.as_ref().is_some_and(|pv| {
            s(pv, "/spec/claimRef/uid") != s(&claim, "/metadata/uid")
                || s(pv, "/spec/claimRef/name") != name
                || s(pv, "/spec/claimRef/namespace") != ns
        });
        if missing || misbound {
            if s(&claim, "/status/phase") != "Lost" {
                // The current PV may be gone or a same-name replacement. Keep the
                // binding name for diagnosis and require the original identity.
                util::write_status(
                    api,
                    "",
                    "persistentvolumeclaims",
                    &claim,
                    json!({"phase": "Lost"}),
                )?;
                let (reason, message) = if missing {
                    (
                        "ClaimLost",
                        "Bound claim has lost its PersistentVolume. Data on the volume is lost!",
                    )
                } else {
                    (
                        "ClaimMisbound",
                        "The named volume no longer has this claim's reservation",
                    )
                };
                util::record_event(
                    api,
                    &claim,
                    "Warning",
                    reason,
                    message,
                    "persistentvolume-controller",
                );
            }
            return Ok(None);
        }
    }
    if volume.as_ref().is_some_and(|pv| !has_csi_source(pv)) {
        return Ok(None);
    }
    let explicitly_csi = volume.is_some();
    let class = class(api, &claim).filter(external_class);
    if class.is_none()
        && !explicitly_csi
        && !claim_protected(&claim)
        && matching_volume(api, &claim, None).is_none()
    {
        return Ok(None);
    }
    claim = protect(api, "persistentvolumeclaims", claim, CLAIM_PROTECTION, true)?;
    if let Some(class) = class {
        let provisioner = s(&class, "/provisioner");
        if claim["metadata"]["annotations"][PROVISIONER] != provisioner {
            // Match setClaimProvisioner: older external provisioners watch
            // only the beta key. Publish both in the same claim revision.
            let mut annotated = claim.clone();
            set_annotation(&mut annotated, PROVISIONER, provisioner);
            set_annotation(&mut annotated, "volume.beta.kubernetes.io/storage-provisioner", provisioner);
            claim = update_if_changed(api, "persistentvolumeclaims", &claim, annotated)?;
        }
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

fn attachment_annotation<'a>(attachment: &'a Value, key: &str) -> &'a str {
    attachment.pointer("/metadata/annotations").and_then(Value::as_object).and_then(|annotations| annotations.get(key)).and_then(Value::as_str).unwrap_or_default()
}

/// `namespace/name/uid` recorded when the attachment was created.
fn recorded_claim(attachment: &Value) -> Option<(&str, &str, &str)> {
    let raw = attachment_annotation(attachment, ATTACHMENT_CLAIM);
    let mut parts = raw.split('/');
    let ns = parts.next()?;
    let name = parts.next()?;
    let uid = parts.next()?;
    if ns.is_empty() || name.is_empty() || uid.is_empty() || parts.next().is_some() {
        return None;
    }
    Some((ns, name, uid))
}

fn recorded_pod_uids(attachment: &Value) -> Vec<&str> {
    attachment_annotation(attachment, ATTACHMENT_PODS)
        .split(',')
        .filter(|uid| !uid.is_empty())
        .collect()
}

/// The Pod that published this attachment still has its cleanup finalizer.
///
/// The attachment records the PV UID, the claim UID, and the Pod UIDs it was
/// published for. `finish_pod_deletion` removes the finalizer only after the
/// node agent reports that Pod unpublished. A same-name claim or PV does not
/// become a holder by sharing the Pod-wide finalizer or the claim name.
///
/// For older attachments without Pod UIDs, use an exact assignment when
/// the claim is recorded. Without any recorded identity, retain the
/// attachment for a possible existing holder on that node, while refusing
/// to publish using that attachment's metadata.
fn attachment_has_protected_holder(api: &ApiState, attachment: &Value) -> bool {
    let node = s(attachment, "/spec/nodeName");
    if node.is_empty() {
        return false;
    }
    let Some((ns, claim_name, claim_uid)) = recorded_claim(attachment) else {
        let volume = s(attachment, "/spec/source/persistentVolumeName");
        return api.store().any("", "pods", None, |pod| {
            s(pod, "/spec/nodeName") == node && pod_protected(pod) && claims(pod).any(|name| {
                api.get_object("", "persistentvolumeclaims", s(pod, "/metadata/namespace"), &name)
                    .is_some_and(|claim| s(&claim, "/spec/volumeName") == volume)
            })
        });
    };
    let recorded = recorded_pod_uids(attachment);
    api.store().any("", "pods", Some(ns), |pod| {
        if s(pod, "/spec/nodeName") != node || !pod_protected(pod)
            || assignment_conflicts(pod, claim_name, claim_uid)
        {
            return false;
        }
        if recorded.is_empty() {
            assigned_consumer(pod, claim_name)
        } else {
            recorded.iter().any(|uid| *uid == util::uid(pod))
        }
    })
}

/// An older NoAttach publish left only the Pod cleanup finalizer and
/// the PVC's bound volume name. A current claimRef can belong to a newer
/// claim, so consult those reverse references before release or publication.
fn legacy_publication_holder(api: &ApiState, pv: &Value) -> bool {
    let volume = s(pv, "/metadata/name");
    api.store().any("", "pods", None, |pod| {
        pod_protected(pod) && !s(pod, "/spec/nodeName").is_empty() && claims(pod).any(|claim| {
            api.get_object("", "persistentvolumeclaims", s(pod, "/metadata/namespace"), &claim)
                .is_some_and(|claim| {
                    s(&claim, "/spec/volumeName") == volume
                        && binding_completed(&claim)
                        && !util::claim_bound_to_volume(&claim, pv)
                        && !assignment_conflicts(pod, &util::name(&claim), &util::uid(&claim))
                })
        })
    })
}

pub(crate) fn retain_pod_cleanup(old: &Value, pod: &mut Value) {
    if pod_protected(old) {
        set_finalizer(pod, POD_PROTECTION, true);
    }
}

/// Publish context is the attachment's metadata. Serve it only when the
/// attachment was created for this PV UID, claim UID, driver, and node.
/// A same-name PV replacement keeps the old object until unpublish; its
/// metadata is not the new volume's.
pub(crate) fn publish_authorized(
    attachment: &Value,
    pv_uid: &str,
    claim_ns: &str,
    claim_name: &str,
    claim_uid: &str,
    node: &str,
    driver: &str,
) -> bool {
    attachment.pointer("/status/attached").and_then(Value::as_bool) == Some(true)
        && attachment_matches(attachment, pv_uid, claim_ns, claim_name, claim_uid, node, driver)
}

fn attachment_matches(
    attachment: &Value,
    pv_uid: &str,
    claim_ns: &str,
    claim_name: &str,
    claim_uid: &str,
    node: &str,
    driver: &str,
) -> bool {
    !util::is_deleting(attachment)
        && s(attachment, "/spec/nodeName") == node
        && s(attachment, "/spec/attacher") == driver
        && attachment_annotation(attachment, ATTACHMENT_PV_UID) == pv_uid
        && !pv_uid.is_empty()
        && recorded_claim(attachment) == Some((claim_ns, claim_name, claim_uid))
}

/// Only an unattached record for this protected consumer can be evidence
/// of exhaustion. This never authorizes publication or exposes driver data.
pub(crate) fn attachment_exhausted(attachment: &Value, pv: &Value, claim: &Value, pod: &Value) -> bool {
    // An error-only merge patch may omit the zero-value attached field.
    matches!(attachment.pointer("/status/attached"), None | Some(Value::Bool(false)))
        && attachment.pointer("/status/attachError/errorCode").and_then(Value::as_i64) == Some(8)
        && !s(attachment, "/metadata/uid").is_empty()
        && s(attachment, "/spec/source/persistentVolumeName") == s(pv, "/metadata/name")
        && attachment_matches(attachment, s(pv, "/metadata/uid"), s(claim, "/metadata/namespace"),
            s(claim, "/metadata/name"), s(claim, "/metadata/uid"), s(pod, "/spec/nodeName"), driver(pv))
        && recorded_pod_uids(attachment).contains(&s(pod, "/metadata/uid"))
}

#[derive(Clone, PartialEq, Eq)]
struct Publication {
    pv_uid: String,
    claim_ns: String,
    claim_name: String,
    claim_uid: String,
    pod_ns: String,
    pod_name: String,
    pod_uid: String,
    node: String,
    driver: String,
    unstaging: bool,
}

fn publication_text(pv: &Value) -> &str {
    s(
        pv,
        "/metadata/annotations/storage.litek8s.dev~1csi-publications",
    )
}

fn parse_publications(pv: &Value) -> Vec<Publication> {
    publication_text(pv)
        .split(';')
        .filter_map(|record| {
            let mut parts = record.split(',');
            Some(Publication {
                pv_uid: parts.next()?.to_string(),
                claim_ns: parts.next()?.to_string(),
                claim_name: parts.next()?.to_string(),
                claim_uid: parts.next()?.to_string(),
                pod_ns: parts.next()?.to_string(),
                pod_name: parts.next()?.to_string(),
                pod_uid: parts.next()?.to_string(),
                node: parts.next()?.to_string(),
                driver: parts.next()?.to_string(),
                unstaging: match parts.next() {
                    None => false,
                    Some("unstaging") => true,
                    _ => return None,
                },
            })
            .filter(|p| {
                !p.pv_uid.is_empty()
                    && !p.claim_uid.is_empty()
                    && !p.pod_uid.is_empty()
                    && !p.node.is_empty()
                    && !p.driver.is_empty()
                    && parts.next().is_none()
            })
        })
        .collect()
}

fn encode_publications(pubs: &[Publication]) -> String {
    pubs.iter()
        .map(|p| {
            format!(
                "{},{},{},{},{},{},{},{},{}{}",
                p.pv_uid,
                p.claim_ns,
                p.claim_name,
                p.claim_uid,
                p.pod_ns,
                p.pod_name,
                p.pod_uid,
                p.node,
                p.driver,
                if p.unstaging { ",unstaging" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn write_publications(pv: &mut Value, pubs: &[Publication]) -> bool {
    let encoded = encode_publications(pubs);
    if publication_text(&pv) != encoded {
        if encoded.is_empty() {
            if let Some(annotations) = pv
                .pointer_mut("/metadata/annotations")
                .and_then(Value::as_object_mut)
            {
                annotations.remove(PUBLICATIONS);
            }
        } else {
            set_annotation(pv, PUBLICATIONS, &encoded);
        }
        return true;
    }
    false
}

/// NoAttach has no VolumeAttachment. The publication record is the identity
/// that claimRef rewrite must not release before this Pod's unpublish.
fn publication_held(api: &ApiState, publication: &Publication) -> bool {
    if publication.unstaging {
        return true;
    }
    let Some(pod) = api.get_object("", "pods", &publication.pod_ns, &publication.pod_name) else {
        return false;
    };
    util::uid(&pod) == publication.pod_uid
        && s(&pod, "/spec/nodeName") == publication.node
        && pod_protected(&pod)
        && !assignment_conflicts(&pod, &publication.claim_name, &publication.claim_uid)
}

pub(crate) fn publication_authorizes(pv: &Value, pod: &Value, claim: &Value, node: &str) -> bool {
    let pod_uid = util::uid(pod);
    let pv_uid = util::uid(pv);
    let claim_uid = util::uid(claim);
    let claim_ns = s(claim, "/metadata/namespace");
    let claim_name = util::name(claim);
    let pod_name = util::name(pod);
    parse_publications(pv).iter().any(|p| {
        !p.unstaging && p.pv_uid == pv_uid && p.claim_uid == claim_uid && p.pod_uid == pod_uid
            && p.claim_ns == claim_ns && p.pod_ns == s(pod, "/metadata/namespace")
            && p.claim_name == claim_name && p.pod_name == pod_name && p.node == node
            && p.driver == driver(pv)
    })
}

pub(crate) fn reconcile_volume(api: &ApiState, name: &str) -> Result<super::Requeue, ApiError> {
    let Some(mut pv) = api.get_object("", "persistentvolumes", "", name) else {
        api.selinux_warnings.clear(name);
        return Ok(None);
    };
    let driver = driver(&pv).to_string();
    if driver.is_empty() {
        api.selinux_warnings.clear(name);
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
        .is_some_and(|claim| util::claim_bound_to_volume(claim, &pv) && volume_mode(claim) == volume_mode(&pv));
    // The scheduler, binding endpoint, HTTP POST, and server-side apply write
    // VOLUME_ASSIGNMENT in the same object as a new nodeName, after a
    // per-claim reservation. That record is the evidence a Pod was admitted
    // before claim deletion. POD_PROTECTION is one finalizer for every claim
    // on the Pod, so it must not admit a different claim. Creation time is
    // not evidence: an older leader can assign nodeName afterwards, and the
    // timestamp only has one-second precision. A bare nodeName from that
    // leader is not recovered.
    let claim_deleting = claim.as_ref().is_some_and(util::is_deleting);
    let claim_uid = claim
        .as_ref()
        .map(|claim| util::uid(claim).to_string())
        .unwrap_or_else(|| uid.clone());
    let usable_by_assigned_pods = bound
        && claim
            .as_ref()
            .is_some_and(|claim| !util::is_deleting(claim) || claim_protected(claim));
    let pv_uid = util::uid(&pv).to_string();
    let mut pubs = parse_publications(&pv);
    pubs.retain(|publication| publication_held(api, publication));
    let legacy_held = legacy_publication_holder(api, &pv);
    let previous_claim_held = legacy_held || pubs.iter().any(|p| {
        p.pv_uid == pv_uid
            && (p.claim_ns != ns || p.claim_name != claim_name || p.claim_uid != claim_uid || p.driver != driver)
    });
    let mut current: BTreeMap<String, Value> = BTreeMap::new();
    // A previous or unknown attachment cannot authorize a new publication.
    // Keep it for any existing holder. Once the holder is gone, detach it
    // before protecting a new consumer or creating a replacement attachment.
    let mut previous = Vec::new();
    for attachment in api.store().list(GROUP, "volumeattachments", None).0 {
        if s(&attachment, "/spec/source/persistentVolumeName") != name {
            continue;
        }
        let matches = s(&attachment, "/spec/attacher") == driver
            && attachment_annotation(&attachment, ATTACHMENT_PV_UID) == pv_uid
            && !pv_uid.is_empty()
            && recorded_claim(&attachment) == Some((&ns, &claim_name, &claim_uid));
        if matches {
            current.insert(s(&attachment, "/spec/nodeName").to_owned(), attachment);
        } else {
            previous.push(attachment);
        }
    }
    for attachment in &previous {
        if !attachment_has_protected_holder(api, attachment) && !util::is_deleting(attachment) {
            api.delete_named_at_version(
                GROUP, "volumeattachments", "", &util::name(attachment),
                crate::kube::store::resource_version(attachment),
            )?;
        }
    }
    let pods = api.store().list("", "pods", Some(&ns)).0;
    if bound && volume_mode(&pv) != "Block" && api.get_object(GROUP, "csidrivers", "", &driver)
        .is_some_and(|d| d["spec"]["seLinuxMount"] == true) {
        api.selinux_warnings.reconcile(api, name, &claim_name, &pods);
    } else {
        api.selinux_warnings.clear(name);
    }
    let saved_consumer = exclusive_consumer(&pv).to_string();
    let multi_node = pv
        .pointer("/spec/accessModes")
        .and_then(Value::as_array)
        .is_some_and(|m| {
            m.iter()
                .any(|v| v == "ReadWriteMany" || v == "ReadOnlyMany")
        });
    let mut consumers: Vec<_> = pods
        .iter()
        .filter(|pod| uses_volume(pod, &claim_name))
        .filter_map(|pod| {
            let node = s(pod, "/spec/nodeName");
            let protected = pod_protected(pod);
            let covers = assignment_covers(pod, &claim_name, &claim_uid);
            let conflicts = assignment_conflicts(pod, &claim_name, &claim_uid);
            let admitted_before_claim_deletion = !claim_deleting || covers;
            let eligible = util::is_active(pod)
                && claim.as_ref().is_some_and(|pvc| super::ephemeral_volume::allows(pod, pvc))
                && usable_by_assigned_pods
                && admitted_before_claim_deletion
                && !conflicts
                && !previous_claim_held
                && (multi_node || !pubs.iter().any(|p| p.unstaging && p.pv_uid == pv_uid && p.node != node))
                && previous.is_empty()
                && (super::scheduler::volume_node_selector(&pv).is_none()
                    || api
                        .get_object("", "nodes", "", node)
                        .is_some_and(|node| super::scheduler::volume_fits_node(&pv, &node)));
            let listed = current.get(node).is_some_and(|attachment| {
                recorded_pod_uids(attachment)
                    .iter()
                    .any(|uid| *uid == util::uid(pod))
            });
            // Keep a published Pod until its own unpublish. Another claim's
            // finalizer, or an assignment for a different claim UID, does not.
            let retain = protected
                && !conflicts
                && (listed
                    || (covers
                        && (current.contains_key(node)
                            || (!saved_consumer.is_empty() && util::uid(pod) == saved_consumer))));
            (eligible || retain).then_some((pod, eligible))
        })
        .collect();
    if read_write_once_pod(&pv) || claim.as_ref().is_some_and(read_write_once_pod) {
        let consumer = consumers
            .iter()
            .map(|(pod, _)| *pod)
            .find(|pod| util::uid(pod) == saved_consumer)
            .or_else(|| {
                consumers.iter().map(|(pod, _)| *pod).min_by_key(|pod| {
                    (
                        s(pod, "/metadata/creationTimestamp"),
                        s(pod, "/metadata/uid"),
                    )
                })
            });
        let owner = consumer.map(util::uid).unwrap_or_default();
        if saved_consumer != owner {
            // Publish checks this persisted reservation, including for Pods
            // whose nodeName was assigned outside the scheduler.
            set_annotation(&mut pv, EXCLUSIVE_CONSUMER, &owner);
            pv = api.update_object("", "persistentvolumes", pv)?;
        }
        // A directly assigned Pod bypasses the scheduler. It cannot reach
        // NodePublishVolume while the current owner holds the reservation.
        for (pod, eligible) in &consumers {
            if *eligible && util::uid(pod) != owner {
                util::record_event_counted(
                    api,
                    pod,
                    "Warning",
                    "FailedMount",
                    &format!("Cannot mount claim {claim_name:?}: volume uses the ReadWriteOncePod access mode and is already in use by another pod"),
                    "persistentvolume-controller",
                );
            }
        }
        consumers.retain(|(pod, _)| util::uid(pod) == owner);
    }
    let mut desired = BTreeSet::new();
    let mut publishing: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut extra_pubs = Vec::new();
    for (pod, eligible) in consumers {
        let node = s(pod, "/spec/nodeName").to_string();
        if eligible {
            let protected_pod = protect(api, "pods", pod.clone(), POD_PROTECTION, true)?;
            let pod_uid = util::uid(&protected_pod).to_string();
            let pod_ns = s(&protected_pod, "/metadata/namespace");
            publishing
                .entry(node.clone())
                .or_default()
                .push(pod_uid.clone());
            extra_pubs.push(Publication {
                pv_uid: pv_uid.clone(),
                claim_ns: ns.clone(),
                claim_name: claim_name.clone(),
                claim_uid: claim_uid.clone(),
                pod_ns: if pod_ns.is_empty() { ns.clone() } else { pod_ns.to_string() },
                pod_name: util::name(&protected_pod).to_string(),
                pod_uid,
                node: node.clone(),
                driver: driver.clone(),
                unstaging: false,
            });
        }
        desired.insert(node);
    }
    for extra in extra_pubs {
        if !pubs.contains(&extra) {
            pubs.push(extra);
        }
    }
    pubs.retain(|publication| publication_held(api, publication));
    let publication_blocks = pubs.iter().any(|publication| publication.pv_uid == pv_uid);
    if write_publications(&mut pv, &pubs) {
        pv = api.update_object("", "persistentvolumes", pv)?;
    }
    for (node, uids) in &publishing {
        let Some(attachment) = current.get(node) else {
            continue;
        };
        let recorded = recorded_pod_uids(attachment);
        let mut have: BTreeSet<String> = recorded.iter().map(|uid| (*uid).to_owned()).collect();
        if recorded.is_empty() {
            // Capture terminating legacy holders too. Once the list exists,
            // the empty-list fallback no longer protects those consumers.
            have.extend(pods.iter().filter(|pod| {
                s(pod, "/spec/nodeName") == node && pod_protected(pod)
                    && assigned_consumer(pod, &claim_name)
                    && !assignment_conflicts(pod, &claim_name, &claim_uid)
            }).map(util::uid));
        }
        have.extend(uids.iter().cloned());
        if have.len() != recorded.len() {
            let mut updated = attachment.clone();
            set_annotation(&mut updated, ATTACHMENT_PODS, &have.into_iter().collect::<Vec<_>>().join(","));
            let updated = api.update_object(GROUP, "volumeattachments", updated)?;
            current.insert(node.clone(), updated);
        }
    }

    for (node, attachment) in &current {
        // A recorded holder keeps the attachment across a claimRef change.
        // The agent removes POD_PROTECTION only after that Pod's unpublish.
        if !desired.contains(node.as_str())
            && !attachment_has_protected_holder(api, attachment)
            && !util::is_deleting(attachment)
        {
            api.delete_named(GROUP, "volumeattachments", "", &util::name(attachment))?;
        }
    }
    if publishing.values().any(|uids| !uids.is_empty()) && attach_required(api, &driver) {
        for (node, uids) in &publishing {
            if !driver_on_node(api, node, &driver)
                || current.contains_key(node)
                || (!multi_node && !current.is_empty())
            {
                continue;
            }
            let name_key = attachment_name();
            // PV UID, claim UID, and Pod UIDs are part of the create. A later
            // claimRef or same-name PV replacement cannot rewrite them, and
            // the holder check keeps this object until those Pods unpublish.
            let claim_binding = format!("{ns}/{claim_name}/{claim_uid}");
            match api.create_object(GROUP, "volumeattachments", None, json!({
                "apiVersion": "storage.k8s.io/v1", "kind": "VolumeAttachment",
                "metadata": {"name": name_key, "annotations": {
                    ATTACHMENT_PV_UID: pv_uid,
                    ATTACHMENT_CLAIM: claim_binding,
                    ATTACHMENT_PODS: uids.join(","),
                }},
                "spec": {"attacher": driver, "nodeName": node, "source": {"persistentVolumeName": name}},
            })) {
                Ok(attachment) => {
                    current.insert(node.clone(), attachment);
                }
                Err(error) if error.is_already_exists() => {}
                Err(error) => return Err(error),
            }
        }
    } else if claim.is_none()
        && desired.is_empty()
        && current.is_empty()
        && previous.is_empty()
        && !publication_blocks
        && !legacy_held
    {
        if uid.is_empty() {
            // An administrator can release a retained volume for reuse
            // by clearing the entire reference after the old claim is gone.
            if pv["spec"]["claimRef"].is_null()
                && s(&pv, "/status/phase") == "Released"
                && !util::is_deleting(&pv)
            {
                util::write_status(api, "", "persistentvolumes", &pv, json!({"phase":"Available"}))?;
            }
            return Ok(None);
        }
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
        let Some(released) = api.get_object("", "persistentvolumes", "", name) else {
            return Ok(None);
        };
        if util::uid(&released) != pv_uid
            || s(&released, "/status/phase") != "Released"
            || s(&released, "/spec/claimRef/namespace") != ns
            || s(&released, "/spec/claimRef/name") != claim_name
            || s(&released, "/spec/claimRef/uid") != uid
        {
            return Ok(None);
        }
        // Keep Delete reclaim behind the sidecar's finalizer. A static PV
        // may have no external provisioner and must be retained in that case.
        if s(&released, "/spec/persistentVolumeReclaimPolicy") == "Delete"
            && !s(
                &released,
                "/metadata/annotations/pv.kubernetes.io~1provisioned-by",
            )
            .is_empty()
            && released
                .pointer("/metadata/finalizers")
                .and_then(Value::as_array)
                .is_some_and(|f| {
                    f.iter()
                        .any(|f| f == "external-provisioner.volume.kubernetes.io/finalizer")
                })
            && !util::is_deleting(&released)
            && let Err(error) = api.delete_named_at_version(
                "",
                "persistentvolumes",
                "",
                name,
                crate::kube::store::resource_version(&released),
            )
            && !error.is_not_found()
        {
            return Err(error);
        }
    }
    if bound && let Some(claim) = &claim {
        retire_observed_assignments(api, claim, &pods)?;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_attributes_class_protection_tracks_status_and_preserves_other_finalizers() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        // An older object can be deleted before the first controller resync.
        let key = ObjectKey::new(GROUP, ATTRIBUTES_CLASSES, "", "old");
        api.store().create(key.clone(), json!({
            "metadata":{"name":"old","finalizers":["example.com/other"]},
            "driverName":"example.csi.test","parameters":{"tier":"old"}
        })).unwrap();
        let mut claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"moving"}, "spec":{"storageClassName":"manual","volumeAttributesClassName":"new",
                "accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        claim["status"] = json!({"currentVolumeAttributesClassName":"old"});
        claim = api.update_status("", "persistentvolumeclaims", claim)?;
        api.delete_named(GROUP, ATTRIBUTES_CLASSES, "", "old")?;
        assert!(reconcile_attributes_class(&api, "old")?.is_some());
        claim["status"] = json!({"modifyVolumeStatus":{"targetVolumeAttributesClassName":"old"}});
        claim = api.update_status("", "persistentvolumeclaims", claim)?;
        assert!(reconcile_attributes_class(&api, "old")?.is_some());
        claim["status"] = json!({"currentVolumeAttributesClassName":"new"});
        api.update_status("", "persistentvolumeclaims", claim)?;
        assert!(reconcile_attributes_class(&api, "old")?.is_none());
        let remaining = api.store().get(&key).unwrap();
        assert!(util::is_deleting(&remaining));
        assert_eq!(remaining["metadata"]["finalizers"], json!(["example.com/other"]));
        Ok(())
    }

    #[test]
    fn csi_pv_reservation_takes_precedence_over_storage_class() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "second"},
            "spec": {"storageClassName": "default", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}}
        }))?;
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "alias"},
            "spec": {"storageClassName": "default-generated", "accessModes": ["ReadWriteOnce"],
                "capacity": {"storage": "1Gi"}, "persistentVolumeReclaimPolicy": "Retain",
                "claimRef": {"namespace": "default", "name": "second"},
                "csi": {"driver": "test.csi", "volumeHandle": "existing"}}
        }))?;
        let matches = |candidate: &Value| matching_candidate(&claim, None, std::iter::once(candidate)).is_some();
        for (path, value) in [
            ("/spec/claimRef", Value::Null),
            ("/spec/claimRef/name", json!("first")),
            ("/spec/claimRef/namespace", json!("elsewhere")),
            ("/spec/capacity/storage", json!("512Mi")),
            ("/spec/accessModes", json!(["ReadOnlyMany"])),
        ] {
            let mut other = pv.clone();
            *other.pointer_mut(path).unwrap() = value;
            assert!(!matches(&other), "{path}");
        }
        let mut stale = pv.clone();
        stale["spec"]["claimRef"]["uid"] = json!("previous");
        assert!(!matches(&stale));
        let mut different = pv.clone();
        different["spec"]["volumeAttributesClassName"] = json!("gold");
        assert!(!matches(&different));
        let mut named = claim.clone();
        named["spec"]["volumeName"] = json!("alias");
        let mut free = pv.clone();
        free["spec"]["claimRef"] = Value::Null;
        assert!(matching_candidate(&named, None, std::iter::once(&free)).is_none());
        assert!(matches(&pv));
        reconcile_claim(&api, "default", "second", true)?;
        let bound = api.get_object("", "persistentvolumeclaims", "default", "second").unwrap();
        let reserved = api.get_object("", "persistentvolumes", "", "alias").unwrap();
        assert!(util::claim_bound_to_volume(&bound, &reserved));
        assert_eq!(bound["spec"]["storageClassName"], "default");
        assert_eq!(reserved["spec"]["storageClassName"], "default-generated");
        assert_eq!(matching_volume(&api, &bound, None), Some(reserved));
        Ok(())
    }

    #[test]
    fn csi_block_claim_only_binds_a_block_volume() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let claim = api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "data"},
                "spec": {
                    "storageClassName": "", "volumeMode": "Block", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}
                }
            }),
        )?;
        let (filesystem, block) = ("filesystem", "block");
        for (name, mode) in [(filesystem, "Filesystem"), (block, "Block")] {
            let pv = api.create_object("", "persistentvolumes", None, json!({
                "metadata": {"name": name},
                "spec": {
                    "storageClassName": "", "volumeMode": mode, "accessModes": ["ReadWriteOnce"],
                    "capacity": {"storage": "1Gi"},
                    "csi": {"driver": "test.csi", "volumeHandle": name}
                }
            }))?;
            if name == filesystem {
                assert!(matching_volume(&api, &claim, None).is_none());
                assert!(bind(&api, &claim, pv).is_err());
            }
        }
        reconcile_claim(&api, "default", "data", true)?;
        let claim = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        assert_eq!(claim["spec"]["volumeName"], block);
        assert_eq!(claim["status"]["phase"], "Bound");
        Ok(())
    }

    #[test]
    fn pending_block_snapshot_waits_for_a_reservation_for_its_claim_uid() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "restore"},
            "spec": {
                "storageClassName": "", "volumeMode": "Block", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}},
                "dataSource": {"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "disk"}
            }
        }))?;
        assert!(crate::kube::defaults::snapshot_source(&claim).is_some());
        let mut volume = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "block"},
            "spec": {
                "storageClassName": "", "volumeMode": "Block", "accessModes": ["ReadWriteOnce"],
                "capacity": {"storage": "1Gi"},
                "csi": {"driver": "test.csi", "volumeHandle": "disk"}
            }
        }))?;

        let phase = || api.get_object("", "persistentvolumeclaims", "default", "restore").unwrap();
        reconcile_claim(&api, "default", "restore", true)?;
        assert_eq!(phase()["status"]["phase"], "Pending");
        assert!(matching_volume(&api, &claim, None).is_none());

        volume["spec"]["claimRef"] = json!({"namespace": "default", "name": "restore"});
        let mut volume = api.update_object("", "persistentvolumes", volume)?;
        reconcile_claim(&api, "default", "restore", true)?;
        assert_eq!(phase()["status"]["phase"], "Pending");

        volume["spec"]["claimRef"]["uid"] = json!(util::uid(&claim));
        api.update_object("", "persistentvolumes", volume)?;
        reconcile_claim(&api, "default", "restore", true)?;
        assert_eq!(phase()["status"]["phase"], "Bound");
        assert_eq!(phase()["spec"]["volumeName"], "block");
        Ok(())
    }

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
                "metadata": {
                    "name": "local-data",
                    "annotations": {"pv.kubernetes.io/bind-completed": "yes"}
                },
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
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]},
                ]}]}},
                "claimRef": {"namespace": "default", "name": "local-data", "uid": util::uid(&claim)},
                "capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"]
            }
        }))?;
        let get_claim = || api.get_object("", "persistentvolumeclaims", "default", "local-data");
        super::super::local_volume::reconcile_claim(&api, "default", "local-data")?;
        let bound = get_claim().unwrap();
        let pv = api
            .get_object("", "persistentvolumes", "", "local-disk")
            .unwrap();
        assert!(util::claim_bound_to_volume(&bound, &pv));
        assert!(claim_protected(&bound));
        assert_eq!(
            s(
                &bound,
                "/metadata/annotations/volume.kubernetes.io~1storage-provisioner"
            ),
            ""
        );

        reconcile_claim(&api, "default", "local-data", true)?;
        assert_eq!(get_claim(), Some(bound));

        // The finalizer can outlive a restart with CSI disabled.
        api.delete_named("", "persistentvolumeclaims", "default", "local-data")?;
        assert!(get_claim().is_some());
        verify_disabled(api.store())?;
        super::super::local_volume::reconcile_claim(&api, "default", "local-data")?;
        assert!(get_claim().is_none());
        Ok(())
    }

    #[test]
    fn named_hostpath_binding_recovers_without_csi_and_keeps_its_reservation() -> anyhow::Result<()>
    {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for name in ["data", "other"] {
            api.create_object("", "persistentvolumeclaims", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"storageClassName": "", "volumeName": "disk", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }))?;
        }
        api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "disk"},
            "spec": {
                "hostPath": {"path": "/volume"}, "claimRef": {"name": "data", "namespace": "default"},
                "persistentVolumeReclaimPolicy": "Delete",
                "accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"}
            }
        }))?;
        let claim = |name| {
            api.get_object("", "persistentvolumeclaims", "default", name)
                .unwrap()
        };
        let volume = || api.get_object("", "persistentvolumes", "", "disk").unwrap();
        super::super::local_volume::reconcile_claim(&api, "default", "other")?;
        assert!(!util::claim_bound_to_volume(&claim("other"), &volume()));
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(util::claim_bound_to_volume(&claim("data"), &volume()));

        // A completed claim cannot adopt a different reservation by name.
        let mut replacement = volume();
        replacement["spec"]["claimRef"]["uid"] = json!("different-claim");
        api.update_object("", "persistentvolumes", replacement)?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert_eq!(s(&volume(), "/spec/claimRef/uid"), "different-claim");
        assert_eq!(s(&claim("data"), "/status/phase"), "Lost");
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "data")
                .is_none()
        );
        super::super::local_volume::reconcile_volume(&api, "disk")?;
        assert_eq!(s(&volume(), "/spec/claimRef/uid"), "different-claim");
        Ok(())
    }

    #[tokio::test]
    async fn disabled_csi_still_repairs_claims_after_restart_and_late_pv_creation()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
        let claim = |api: &ApiState, name: &str, interrupted: bool| {
            let annotations = if interrupted {
                json!({"pv.kubernetes.io/bind-completed": "yes"})
            } else {
                json!({})
            };
            api.create_object("", "persistentvolumeclaims", Some("default"), json!({
                "metadata": {"name": name, "annotations": annotations},
                "spec": {"storageClassName": "", "volumeName": name, "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }))
        };
        let volume = |api: &ApiState, name: &str, claim: Option<&Value>| {
            let mut pv = json!({
                "metadata": {"name": name},
                "spec": {"hostPath": {"path": "/volume"},
                    "accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"}}
            });
            if let Some(claim) = claim {
                pv["spec"]["claimRef"] =
                    json!({"namespace": "default", "name": name, "uid": util::uid(claim)});
            }
            api.create_object("", "persistentvolumes", None, pv)
        };

        let before = open()?;
        assert!(!before.integrations().enable_csi);
        let interrupted = claim(&before, "interrupted", true)?;
        volume(&before, "interrupted", Some(&interrupted))?;
        claim(&before, "late", false)?;
        let before_claim_update = before.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "provisioned"},
                "spec": {"storageClassName": "local-path", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }),
        )?;
        let claim_uid = util::uid(&before_claim_update);
        let provisioned = format!("pvc-{claim_uid}");
        before.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": provisioned, "annotations": {"pv.kubernetes.io/provisioned-by": super::super::local_volume::PROVISIONER}},
            "spec": {"storageClassName": "local-path", "accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"},
                "local": {"path": format!("/var/lib/litek8s/volumes/{provisioned}")},
                "claimRef": {"name": "provisioned", "namespace": "default", "uid": claim_uid},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
                ]}]}}}
        }))?;
        drop(before);

        let api = std::sync::Arc::new(open()?);
        let manager = tokio::spawn(super::super::run(api.clone()));
        for (name, volume_name) in [
            ("interrupted", "interrupted"),
            ("late", "late"),
            ("provisioned", &provisioned),
        ] {
            if name == "late" {
                volume(&api, name, None)?;
            }
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let claim = api
                        .get_object("", "persistentvolumeclaims", "default", name)
                        .unwrap();
                    let pv = api
                        .get_object("", "persistentvolumes", "", volume_name)
                        .unwrap();
                    if util::claim_bound_to_volume(&claim, &pv)
                        && s(&pv, "/status/phase") == "Bound"
                    {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await?;
        }
        manager.abort();
        Ok(())
    }

    fn claim_and_volume(api: &ApiState, mode: &str) -> anyhow::Result<(Value, Value)> {
        named_claim_and_volume(api, mode, "data", "disk")
    }

    fn named_claim_and_volume(api: &ApiState, mode: &str, name: &str, disk: &str) -> anyhow::Result<(Value, Value)> {
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {"storageClassName": "", "accessModes": [mode], "resources": {"requests": {"storage": "1Gi"}}}
        }))?;
        let pv = api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {
                    "name": disk,
                    "annotations": {"pv.kubernetes.io/provisioned-by": "test.csi"},
                    "finalizers": ["external-provisioner.volume.kubernetes.io/finalizer"]
                },
                "spec": {
                    "claimRef": {"name": name, "namespace": "default", "uid": util::uid(&claim)},
                    "accessModes": [mode],
                    "capacity": {"storage": "1Gi"},
                    "persistentVolumeReclaimPolicy": "Delete",
                    "csi": {"driver": "test.csi", "volumeHandle": disk}
                }
            }),
        )?;
        Ok((claim, pv))
    }

    fn bound_consumer(driver_spec: Option<Value>) -> anyhow::Result<ApiState> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        if let Some(spec) = driver_spec {
            api.create_object(GROUP, "csidrivers", None, json!({
                "metadata": {"name": "test.csi"}, "spec": spec
            }))?;
        }
        let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "work"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({
            "conditions": [{"type": "Ready", "status": "True"}]
        }))?;
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {"containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]}
        }))?;
        Ok(api)
    }

    #[test]
    fn selinux_warnings_reconcile_events_metrics_and_terminal_consumers() -> anyhow::Result<()> {
        let api = bound_consumer(Some(json!({"seLinuxMount": true})))?;
        for (name, level) in [("alice","s0:c1,c2"), ("bob","s0:c3,c4")] {
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"securityContext": {"seLinuxOptions":{"level": level}},
                    "containers": [{"name":"app","image":"busybox","volumeMounts":[{"name":"v","mountPath":"/data"}]}],
                    "volumes": [{"name": "v", "persistentVolumeClaim": {"claimName": "data"}}]}
            }))?;
        }
        let metrics = || {
            let mut out = String::new();
            api.selinux_warnings.render(&mut out);
            out
        };
        reconcile_volume(&api, "disk")?;
        reconcile_volume(&api, "disk")?;
        let out = metrics();
        assert_eq!(out.matches("property=\"SELinuxLabel\"").count(), 2, "{out}");
        let events = api.store().list("", "events", Some("default")).0;
        let warnings: Vec<_> = events.iter().filter(|e| e["reason"] == "SELinuxLabelConflict").collect();
        assert_eq!(warnings.len(), 2, "{events:?}");
        assert!(warnings.iter().all(|e| e["count"] == 1));
        let pod = api.get_object("", "pods", "default", "bob").unwrap();
        util::write_status(&api, "", "pods", &pod, json!({"phase":"Succeeded"}))?;
        reconcile_volume(&api, "disk")?;
        assert!(metrics().is_empty());
        Ok(())
    }

    #[test]
    fn bound_csi_volume_can_schedule_before_registration_but_cannot_attach() -> anyhow::Result<()> {
        use super::super::scheduler::{Outcome, schedule};
        for spec in [None, Some(json!({})), Some(json!({"preventPodSchedulingIfMissing": false}))] {
            let api = bound_consumer(spec.clone())?;
            assert!(matches!(schedule(&api, "default", "consumer")?, Outcome::Done), "{spec:?}");
            let pod = api.get_object("", "pods", "default", "consumer").unwrap();
            assert_eq!(pod["spec"]["nodeName"], "work");
            reconcile_volume(&api, "disk")?;
            assert!(api.store().list(GROUP, "volumeattachments", None).0.is_empty());
        }
        Ok(())
    }

    #[test]
    fn bound_csi_volume_prefers_a_registered_node_and_still_requires_topology() -> anyhow::Result<()> {
        use super::super::scheduler::{Outcome, schedule};
        for required in [None, Some("work"), Some("unavailable")] {
            let api = bound_consumer(None)?;
            node_and_driver(&api, "registered")?;
            let node = api.get_object("", "nodes", "", "registered").unwrap();
            util::write_status(&api, "", "nodes", &node, json!({
                "conditions": [{"type": "Ready", "status": "True"}]
            }))?;
            // The registered node is busier, but can start serving the claim.
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": "resident"},
                "spec": {"nodeName": "registered", "containers": [{"name": "app", "image": "busybox"}]}
            }))?;
            if let Some(name) = required {
                let mut pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
                pv["spec"]["nodeAffinity"] = json!({"required": {"nodeSelectorTerms": [{
                    "matchFields": [{"key": "metadata.name", "operator": "In", "values": [name]}]
                }]}});
                api.update_object("", "persistentvolumes", pv)?;
            }
            let outcome = schedule(&api, "default", "consumer")?;
            let pod = api.get_object("", "pods", "default", "consumer").unwrap();
            if required == Some("unavailable") {
                assert!(matches!(outcome, Outcome::Unschedulable));
                assert!(s(&pod, "/spec/nodeName").is_empty());
            } else {
                assert!(matches!(outcome, Outcome::Done), "{required:?}");
                assert_eq!(pod["spec"]["nodeName"], required.unwrap_or("registered"));
            }
        }
        Ok(())
    }

    #[test]
    fn bound_csi_volume_opt_in_names_the_missing_driver_until_registration() -> anyhow::Result<()> {
        use super::super::scheduler::{Outcome, schedule};
        let api = bound_consumer(Some(json!({"preventPodSchedulingIfMissing": true})))?;
        let mut node = api.create_object(GROUP, "csinodes", None, json!({
            "metadata": {"name": "work"}, "spec": {"drivers": [{"name": "other.csi", "nodeID": "work"}]}
        }))?;
        assert!(matches!(schedule(&api, "default", "consumer")?, Outcome::Unschedulable));
        let pod = api.get_object("", "pods", "default", "consumer").unwrap();
        assert!(s(&pod, "/spec/nodeName").is_empty());
        let events = api.store().list("", "events", Some("default")).0;
        assert!(events.iter().any(|event| event["reason"] == "FailedScheduling"
            && event["involvedObject"]["uid"] == pod["metadata"]["uid"]
            && s(event, "/message").contains("test.csi CSI driver is not installed on the node")), "{events:?}");

        node["spec"]["drivers"][0]["name"] = json!("test.csi");
        api.update_object(GROUP, "csinodes", node)?;
        assert!(matches!(schedule(&api, "default", "consumer")?, Outcome::Done));
        reconcile_volume(&api, "disk")?;
        let attachments = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0]["spec"]["nodeName"], "work");
        Ok(())
    }

    #[test]
    fn a_stale_local_provisioner_annotation_does_not_override_the_class() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object(GROUP, "storageclasses", None, json!({
            "metadata": {"name": "external"},
            "provisioner": "test.csi",
            "volumeBindingMode": "Immediate"
        }))?;
        api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {
                "name": "restored",
                "annotations": {
                    (PROVISIONER): super::super::local_volume::PROVISIONER,
                    "volume.beta.kubernetes.io/storage-provisioner": "old.example.com"
                }
            },
            "spec": {
                "storageClassName": "external",
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}
            }
        }))?;
        reconcile_claim(&api, "default", "restored", true)?;
        let claim = api.get_object("", "persistentvolumeclaims", "default", "restored").unwrap();
        assert_eq!(claim["metadata"]["annotations"][PROVISIONER], "test.csi");
        assert_eq!(claim["metadata"]["annotations"]["volume.beta.kubernetes.io/storage-provisioner"], "test.csi");
        reconcile_claim(&api, "default", "restored", true)?;
        assert_eq!(api.get_object("", "persistentvolumeclaims", "default", "restored"), Some(claim));
        Ok(())
    }

    #[test]
    fn csi_resize_reports_storage_class_policy_before_volume_mode() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let mut class = api.create_object(GROUP, "storageclasses", None, json!({
            "metadata": {"name": "external"}, "provisioner": "test.csi", "allowVolumeExpansion": false
        }))?;
        let growth_request = |name, mode| -> anyhow::Result<Value> {
            let mut claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"storageClassName": "external", "volumeMode": mode, "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }))?;
            claim["status"] = json!({"phase": "Bound", "capacity": {"storage": "1Gi"}});
            let mut larger = api.update_status("", "persistentvolumeclaims", claim)?;
            larger["spec"]["resources"]["requests"]["storage"] = json!("2Gi");
            Ok(larger)
        };
        let block = growth_request("block", "Block")?;
        let fs = growth_request("fs", "Filesystem")?;
        let update = |claim: &Value| api.update_object("", "persistentvolumeclaims", claim.clone());
        // Upstream 1275 and 1320 only check Forbidden. Ensure it came
        // from the class, even for an independently unsupported mode.
        for claim in [&block, &fs] {
            let error = update(claim).unwrap_err();
            assert!(error.is_forbidden() && error.message.contains("StorageClass"), "{error}");
        }
        class["allowVolumeExpansion"] = json!(true);
        api.update_object(GROUP, "storageclasses", class)?;
        let error = update(&block).unwrap_err();
        assert!(error.is_forbidden() && error.message.contains("filesystem"), "{error}");
        update(&fs)?;
        Ok(())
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
    fn a_named_csi_volume_takes_precedence_over_a_stale_local_annotation() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        let mut bound = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        set_annotation(&mut bound, PROVISIONER, super::super::local_volume::PROVISIONER);
        api.update_object("", "persistentvolumeclaims", bound)?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        let current = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        assert_eq!(current["status"]["phase"], "Bound");
        assert_eq!(current["spec"]["volumeName"], "disk");
        Ok(())
    }

    #[test]
    fn csi_disabled_restart_checks_current_volume_and_class_ownership() -> anyhow::Result<()> {
        let local = super::super::local_volume::PROVISIONER;
        for (class_provisioner, source, stale_provisioner, can_restart) in [
            (local, None, "test.csi", true),
            (
                "test.csi",
                Some(json!({"hostPath": {"path": "/data"}})),
                "test.csi",
                true,
            ),
            ("test.csi", None, local, false),
            (
                local,
                Some(json!({"csi": {"driver": "test.csi", "volumeHandle": "disk"}})),
                local,
                false,
            ),
        ] {
            let dir = tempfile::tempdir()?;
            let api = ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?;
            api.create_object(
                GROUP,
                "storageclasses",
                None,
                json!({
                    "metadata": {"name": "current"},
                    "provisioner": class_provisioner,
                }),
            )?;
            let mut claim = json!({
                "metadata": {
                    "name": "restored",
                    "annotations": {(PROVISIONER): stale_provisioner},
                    "finalizers": [CLAIM_PROTECTION],
                },
                "spec": {
                    "storageClassName": "current",
                    "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}},
                }
            });
            if let Some(source) = source {
                let mut pv = json!({
                    "metadata": {"name": "disk"},
                    "spec": {"accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"}},
                });
                pv["spec"]
                    .as_object_mut()
                    .unwrap()
                    .extend(source.as_object().unwrap().clone());
                api.create_object("", "persistentvolumes", None, pv)?;
                claim["spec"]["volumeName"] = json!("disk");
            }
            let claim = api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
            drop(api);

            // serve() runs this guard against the recovered store before
            // bootstrapping or starting controllers.
            let recovered = Store::open(Some(dir.path()))?;
            let result = verify_disabled(&recovered);
            assert_eq!(result.is_ok(), can_restart, "{claim}: {result:?}");
        }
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
    fn observed_assignment_releases_only_its_own_pending_hold() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        let get = || api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        reserve_claim(&api, "default", "data", &json!({"metadata":{"uid":"in-flight"}}), true)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"work"},
            "spec":{"nodeName":"worker","containers":[{"name":"app","image":"busybox"}],
                "volumes":[{"name":"input","persistentVolumeClaim":{"claimName":"data"}}]}
        }))?;
        assert!(assignment_covers(&pod, "data", &util::uid(&claim)));
        assert_eq!(reservations(&get()).count(), 2);
        reconcile_volume(&api, "disk")?;
        let current = get();
        assert_eq!(reservations(&current).map(|r| r.0).collect::<Vec<_>>(), ["in-flight"]);
        assert!(claim_protected(&current));
        assert!(has_pending_assignment(&current));
        Ok(())
    }

    #[test]
    fn pending_assignment_holds_a_deleted_claim_until_it_expires() -> anyhow::Result<()> {
        use crate::kube::store::ObjectKey;

        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        api.delete_named("", "persistentvolumes", "", "disk")?;
        assert!(util::is_deleting(&api.get_object("", "persistentvolumes", "", "disk").unwrap()));
        let uid = util::uid(&claim);
        assert_eq!(reserve_claim(&api, "default", "data", &json!({"metadata":{"uid":"pod-in-flight"}}), true)?, Some(uid.clone()));
        let reserved = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        assert!(claim_protected(&reserved));
        assert!(reservations(&reserved).any(|(pod, claim, _)| pod == "pod-in-flight" && claim == uid));
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        assert!(super::super::local_volume::reconcile_claim(&api, "default", "data")?.is_some());
        assert!(reserve_claim(&api, "default", "data", &json!({"metadata":{"uid":"too-late"}}), true).is_err());

        let key = ObjectKey::new("", "persistentvolumeclaims", "default", "data");
        let mut claim = api.store().get(&key).unwrap();
        let expected = crate::kube::store::resource_version(&claim);
        set_annotation(&mut claim, CLAIM_RESERVATION, &format!("pod-in-flight={uid}@0"));
        api.store().update(key.clone(), claim, expected).unwrap();
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(api.store().get(&key).is_none());
        Ok(())
    }

    #[test]
    fn binding_initializes_current_attributes_class_once_from_the_volume() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (mut claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        claim["spec"]["volumeAttributesClassName"] = json!("gold");
        let claim = api.update_object("", "persistentvolumeclaims", claim)?;
        pv["spec"]["volumeAttributesClassName"] = json!("gold");
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &claim, pv)?;
        let get = || api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        let mut bound = get();
        assert_eq!(bound["status"]["currentVolumeAttributesClassName"], "gold");
        bound["spec"]["volumeAttributesClassName"] = json!("silver");
        let bound = api.update_object("", "persistentvolumeclaims", bound)?;
        let mut pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        pv["spec"]["volumeAttributesClassName"] = json!("silver");
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &bound, pv)?;
        // Only the external resizer can confirm the change after binding.
        assert_eq!(get()["status"]["currentVolumeAttributesClassName"], "gold");
        Ok(())
    }

    #[test]
    fn retained_csi_filesystem_rebind_preserves_the_last_confirmed_size() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for (i, prior, pending) in [
            (0, "1Gi", true),
            (1, "invalid", false),
            (2, "7Gi", false),
            (3, "0", false),
            (4, "6144Mi", false),
        ] {
            let name = format!("data-{i}");
            let disk = format!("disk-{i}");
            let (mut claim, mut pv) = named_claim_and_volume(&api, "ReadWriteOnce", &name, &disk)?;
            claim["spec"]["resources"]["requests"]["storage"] = json!("6Gi");
            claim["spec"]["volumeName"] = json!(disk);
            let claim = api.update_object("", "persistentvolumeclaims", claim)?;
            pv["spec"]["persistentVolumeReclaimPolicy"] = json!("Retain");
            pv["spec"]["capacity"]["storage"] = json!("6Gi");
            set_annotation(&mut pv, "volume.alpha.kubernetes.io/pre-resize-capacity", prior);
            let pv = api.update_object("", "persistentvolumes", pv)?;
            bind(&api, &claim, pv)?;
            let get = || api.get_object("", "persistentvolumeclaims", "default", &name).unwrap();
            let bound = get();
            assert_eq!(bound["status"]["phase"], "Bound");
            assert_eq!(bound["status"]["capacity"]["storage"], if pending { "1Gi" } else { "6Gi" });
            assert_eq!(util::condition(&bound, "FileSystemResizePending")
                .is_some_and(|c| c["status"] == "True"), pending);
            reconcile_claim(&api, "default", &name, true)?;
            assert_eq!(get()["status"], bound["status"]);
        }
        Ok(())
    }

    #[test]
    fn confirmed_csi_growth_retires_the_old_filesystem_size_before_reuse() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        pv["spec"]["persistentVolumeReclaimPolicy"] = json!("Retain");
        set_annotation(&mut pv, PRE_RESIZE_CAPACITY, "512Mi");
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &claim, pv)?;
        let get = || api.get_object("", "persistentvolumes", "", "disk").unwrap();
        reconcile_claim(&api, "default", "data", true)?;
        assert_eq!(get()["metadata"]["annotations"][PRE_RESIZE_CAPACITY], "512Mi");

        // The node reports the full size after successful filesystem expansion.
        let mut bound = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        bound["status"]["capacity"]["storage"] = json!("1024Mi");
        bound["status"]["conditions"] = json!([]);
        api.update_status("", "persistentvolumeclaims", bound)?;
        reconcile_claim(&api, "default", "data", true)?;
        let updated = get();
        assert!(updated["metadata"]["annotations"].get(PRE_RESIZE_CAPACITY).is_none());
        assert_eq!(updated["metadata"]["annotations"][BOUND_BY_CONTROLLER], "yes");
        assert_eq!(updated["spec"]["claimRef"]["uid"], util::uid(&claim));
        Ok(())
    }

    #[test]
    fn csi_expansion_request_without_a_resizer_preserves_bound_capacity() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        api.create_object(GROUP, "storageclasses", None, json!({
            "metadata": {"name": "external"}, "provisioner": "test.csi",
            "allowVolumeExpansion": true
        }))?;
        let (mut claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        claim["spec"]["storageClassName"] = json!("external");
        pv["spec"]["storageClassName"] = json!("external");
        let claim = api.update_object("", "persistentvolumeclaims", claim)?;
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &claim, pv)?;
        let get = || api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        let mut bound = get();
        assert_eq!(bound["status"]["capacity"]["storage"], "1Gi");
        bound["spec"]["resources"]["requests"]["storage"] = json!("6Gi");
        api.update_object("", "persistentvolumeclaims", bound)?;

        // Admission accepts the request. Only the external resizer can
        // initiate expansion or confirm a larger volume.
        for _ in 0..2 {
            reconcile_claim(&api, "default", "data", true)?;
            reconcile_volume(&api, "disk")?;
            let current = get();
            assert_eq!(current["spec"]["resources"]["requests"]["storage"], "6Gi");
            assert_eq!(current["status"]["phase"], "Bound");
            assert_eq!(current["status"]["capacity"]["storage"], "1Gi");
            assert!(util::condition(&current, "Resizing").is_none());
            assert!(util::condition(&current, "FileSystemResizePending").is_none());
            let pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
            assert_eq!(pv["spec"]["capacity"]["storage"], "1Gi");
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
        reconcile_claim(&api, "default", "data", true)?;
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
        reconcile_claim(&api, "default", "data", true)?;
        let bound = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        assert_eq!(util::uid(&bound), util::uid(&claim));
        assert_eq!(bound["spec"]["volumeName"], "disk");
        assert_eq!(bound["status"]["phase"], "Bound");
        Ok(())
    }

    #[test]
    fn directly_assigned_pod_cannot_attach_a_pending_named_csi_volume() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (mut claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        claim["spec"]["volumeName"] = json!("disk");
        claim["spec"]["resources"]["requests"]["storage"] = json!("2Gi");
        api.update_object("", "persistentvolumeclaims", claim)?;
        pv["spec"]["claimRef"]
            .as_object_mut()
            .unwrap()
            .remove("uid");
        api.update_object("", "persistentvolumes", pv)?;
        api.create_object(GROUP, "csinodes", None, json!({
            "metadata": {"name": "work"}, "spec": {"drivers": [{"name": "test.csi", "nodeID": "work"}]}
        }))?;
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "consumer"},
                "spec": {
                    "nodeName": "work", "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;

        reconcile_claim(&api, "default", "data", true)?;
        reconcile_volume(&api, "disk")?;
        assert!(
            api.store()
                .list(GROUP, "volumeattachments", None)
                .0
                .is_empty()
        );
        let pod = api.get_object("", "pods", "default", "consumer").unwrap();
        assert!(!pod_protected(&pod));
        Ok(())
    }

    #[test]
    fn protected_pod_attachment_recovery_still_requires_this_volumes_affinity() -> anyhow::Result<()>
    {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        pv["spec"]["nodeAffinity"] = json!({"required": {"nodeSelectorTerms": [{
            "matchExpressions": [{"key": "disk", "operator": "In", "values": ["fast"]}]
        }]}});
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &claim, pv)?;
        let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "work"}}))?;
        api.create_object(GROUP, "csinodes", None, json!({
            "metadata": {"name": "work"}, "spec": {"drivers": [{"name": "test.csi", "nodeID": "work"}]}
        }))?;
        let pod = api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "consumer", "finalizers": [POD_PROTECTION]},
                "spec": {"nodeName": "work", "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]}
            }),
        )?;
        let attachments = || api.store().list(GROUP, "volumeattachments", None).0;
        reconcile_volume(&api, "disk")?;
        assert!(attachments().is_empty());

        protect(&api, "pods", pod, POD_PROTECTION, false)?;
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        let claim = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        assert!(claim_protected(&claim) && util::is_deleting(&claim));
        let mut node = node;
        node["metadata"]["labels"]["disk"] = json!("fast");
        api.update_object("", "nodes", node)?;
        reconcile_volume(&api, "disk")?;
        assert_eq!(attachments().len(), 1);
        assert_eq!(s(&attachments()[0], "/spec/nodeName"), "work");
        let pod = api.get_object("", "pods", "default", "consumer").unwrap();
        assert!(pod_protected(&pod));
        Ok(())
    }

    #[test]
    fn a_completed_assigned_pod_holds_claim_protection_until_the_pod_is_deleted()
    -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        let pod = api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "consumer"},
                "spec": {
                    "nodeName": "work", "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;
        util::write_status(&api, "", "pods", &pod, json!({"phase": "Succeeded"}))?;
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "data")
                .is_some()
        );
        api.delete_named("", "pods", "default", "consumer")?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "data")
                .is_none()
        );
        Ok(())
    }

    fn exclusive_volume_fixture() -> anyhow::Result<ApiState> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOncePod")?;
        bind(&api, &claim, pv)?;
        node_and_driver(&api, "work")?;
        let node = api.get_object("", "nodes", "", "work").unwrap();
        util::write_status(&api, "", "nodes", &node, json!({"conditions": [{"type": "Ready", "status": "True"}]}))?;
        Ok(api)
    }

    fn exclusive_consumer_spec(claims: &[&str]) -> Value {
        let volumes: Vec<_> = claims.iter().map(|name| {
            json!({"name": name, "persistentVolumeClaim": {"claimName": name}})
        }).collect();
        json!({"containers": [{"name": "app", "image": "busybox"}], "volumes": volumes})
    }

    #[test]
    fn exclusive_volume_preemption_waits_for_cleanup_and_spares_unrelated_pods() -> anyhow::Result<()> {
        use super::super::scheduler::{Outcome, schedule};
        let api = exclusive_volume_fixture()?;
        api.create_object("scheduling.k8s.io", "priorityclasses", None, json!({
            "metadata": {"name": "urgent"}, "value": 1000
        }))?;
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "unrelated"},
            "spec": {"nodeName": "work", "priority": -1, "containers": [{"name": "app", "image": "busybox"}]}
        }))?;
        let create = |name, class| {
            let mut spec = exclusive_consumer_spec(&["data"]);
            spec["priorityClassName"] = json!(class);
            api.create_object("", "pods", Some("default"), json!({"metadata": {"name": name}, "spec": spec}))
        };
        let get = |name| api.get_object("", "pods", "default", name).unwrap();
        let owner = create("owner", "")?;
        assert!(matches!(schedule(&api, "default", "owner")?, Outcome::Done));
        reconcile_volume(&api, "disk")?;
        assert!(pod_protected(&get("owner")));
        let high = create("high", "urgent")?;
        assert!(matches!(schedule(&api, "default", "high")?, Outcome::Unschedulable));
        assert_eq!(s(&get("high"), "/status/nominatedNodeName"), "work");
        assert!(util::is_deleting(&get("owner")));
        assert_eq!(util::condition(&get("owner"), "DisruptionTarget").unwrap()["reason"], "PreemptionByScheduler");
        api.finish_pod_deletion("work", "default", "owner", &util::uid(&owner), false, false);
        reconcile_volume(&api, "disk")?;
        assert!(matches!(schedule(&api, "default", "high")?, Outcome::Unschedulable));
        assert!(s(&get("high"), "/spec/nodeName").is_empty());
        assert_eq!(exclusive_consumer(&api.get_object("", "persistentvolumes", "", "disk").unwrap()), util::uid(&owner));
        assert!(util::is_active(&get("unrelated")));

        api.finish_pod_deletion("work", "default", "owner", &util::uid(&owner), true, false);
        assert!(api.get_object("", "pods", "default", "owner").is_none());
        reconcile_volume(&api, "disk")?;
        create("owner", "")?;
        assert!(matches!(schedule(&api, "default", "owner")?, Outcome::Unschedulable));
        create("equal", "urgent")?;
        assert!(matches!(schedule(&api, "default", "equal")?, Outcome::Unschedulable));
        assert!(s(&get("equal"), "/status/nominatedNodeName").is_empty());
        assert!(matches!(schedule(&api, "default", "high")?, Outcome::Done));
        reconcile_volume(&api, "disk")?;
        assert_eq!(exclusive_consumer(&api.get_object("", "persistentvolumes", "", "disk").unwrap()), util::uid(&high));
        assert!(matches!(schedule(&api, "default", "owner")?, Outcome::Unschedulable));
        assert!(util::is_active(&get("high")));
        api.delete_named("", "pods", "default", "high")?;
        api.finish_pod_deletion("work", "default", "high", &util::uid(&high), true, false);
        reconcile_volume(&api, "disk")?;
        assert!(matches!(schedule(&api, "default", "owner")?, Outcome::Done));
        Ok(())
    }

    #[test]
    fn exclusive_volume_preemption_requires_an_eligible_consumer_and_node() -> anyhow::Result<()> {
        use super::super::{dra, scheduler::{Outcome, schedule}};
        let mut api = exclusive_volume_fixture()?;
        api.enable_dra_for_test();
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "owner"}, "spec": exclusive_consumer_spec(&["data"])
        }))?;
        assert!(matches!(schedule(&api, "default", "owner")?, Outcome::Done));
        reconcile_volume(&api, "disk")?;
        let check = |name, overrides: Value| -> anyhow::Result<()> {
            let mut spec = exclusive_consumer_spec(&["data"]);
            spec["priority"] = json!(10);
            spec.as_object_mut().unwrap().extend(overrides.as_object().unwrap().clone());
            api.create_object("", "pods", Some("default"), json!({"metadata": {"name": name}, "spec": spec}))?;
            assert!(matches!(schedule(&api, "default", name)?, Outcome::Unschedulable), "{name}");
            let waiting = api.get_object("", "pods", "default", name).unwrap();
            assert!(s(&waiting, "/spec/nodeName").is_empty(), "{name}");
            assert!(s(&waiting, "/status/nominatedNodeName").is_empty(), "{name}");
            assert!(util::is_active(&api.get_object("", "pods", "default", "owner").unwrap()), "{name}");
            Ok(())
        };
        check("equal", json!({"priority": 0}))?;
        check("never", json!({"preemptionPolicy": "Never"}))?;
        check("too-big", json!({"containers": [{"name": "big", "image": "busybox",
            "resources": {"requests": {"cpu": "10"}}}]}))?;
        api.create_object(dra::GROUP, "deviceclasses", None, json!({"metadata": {"name": "gpu.example.com"}}))?;
        api.create_object(dra::GROUP, dra::CLAIMS, Some("default"), json!({
            "metadata": {"name": "device"}, "spec": {"devices": {"requests": [
                {"name": "gpu", "deviceClassName": "gpu.example.com"}]}}
        }))?;
        check("dra", json!({"resourceClaims": [{"name": "gpu", "resourceClaimName": "device"}]}))?;

        // A different eligible node cannot solve a local conflict by evicting the remote owner.
        node_and_driver(&api, "other")?;
        let other = api.get_object("", "nodes", "", "other").unwrap();
        util::write_status(&api, "", "nodes", &other, json!({"conditions": [{"type": "Ready", "status": "True"}]}))?;
        api.delete_named(GROUP, "csinodes", "", "work")?;
        check("unregistered", json!({}))?;
        api.create_object(GROUP, "csidrivers", None, json!({
            "metadata": {"name": "test.csi"}, "spec": {"preventPodSchedulingIfMissing": true}
        }))?;
        check("driver", json!({}))?;
        api.create_object(GROUP, "csinodes", None, json!({
            "metadata": {"name": "work"}, "spec": {"drivers": [{"name": "test.csi", "nodeID": "work"}]}
        }))?;
        let mut pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        pv["spec"]["nodeAffinity"] = json!({"required": {"nodeSelectorTerms": [{
            "matchFields": [{"key": "metadata.name", "operator": "In", "values": ["other"]}]
        }]}});
        api.update_object("", "persistentvolumes", pv)?;
        check("topology", json!({}))?;
        Ok(())
    }

    #[test]
    fn exclusive_volume_preemption_requires_all_claims_to_be_releasable() -> anyhow::Result<()> {
        use super::super::scheduler::{Outcome, schedule};
        for second_priority in [10, 1] {
            let api = exclusive_volume_fixture()?;
            let (claim, pv) = named_claim_and_volume(&api, "ReadWriteOncePod", "logs", "other")?;
            bind(&api, &claim, pv)?;
            for (name, priority) in [("data", 0), ("logs", second_priority)] {
                let mut spec = exclusive_consumer_spec(&[name]);
                spec["priority"] = json!(priority);
                api.create_object("", "pods", Some("default"), json!({"metadata": {"name": name}, "spec": spec}))?;
                assert!(matches!(schedule(&api, "default", name)?, Outcome::Done));
            }
            reconcile_volume(&api, "disk")?;
            reconcile_volume(&api, "other")?;
            let mut spec = exclusive_consumer_spec(&["data", "logs"]);
            spec["priority"] = json!(10);
            api.create_object("", "pods", Some("default"), json!({"metadata": {"name": "high"}, "spec": spec}))?;
            assert!(matches!(schedule(&api, "default", "high")?, Outcome::Unschedulable));
            for owner in ["data", "logs"] {
                assert_eq!(util::is_deleting(&api.get_object("", "pods", "default", owner).unwrap()), second_priority < 10);
            }
        }
        Ok(())
    }

    #[test]
    fn exclusive_volume_preemption_checks_every_claim_uid_on_the_same_owner() -> anyhow::Result<()> {
        use super::super::scheduler::{Outcome, schedule};
        let api = exclusive_volume_fixture()?;
        let (claim, pv) = named_claim_and_volume(&api, "ReadWriteOncePod", "logs", "other")?;
        bind(&api, &claim, pv)?;
        let mut spec = exclusive_consumer_spec(&["data", "logs"]);
        api.create_object("", "pods", Some("default"), json!({"metadata": {"name": "owner"}, "spec": spec}))?;
        assert!(matches!(schedule(&api, "default", "owner")?, Outcome::Done));
        let key = ObjectKey::new("", "pods", "default", "owner");
        let mut owner = api.store().get(&key).unwrap();
        let stale = assignment_annotation(&owner).replace(&util::uid(&claim), "previous-uid");
        set_annotation(&mut owner, VOLUME_ASSIGNMENT, &stale);
        api.store().update(key.clone(), owner, None).unwrap();
        assert!(assignment_conflicts(&api.store().get(&key).unwrap(), "logs", &util::uid(&claim)));
        spec["priority"] = json!(10);
        api.create_object("", "pods", Some("default"), json!({"metadata": {"name": "high"}, "spec": spec}))?;
        assert!(matches!(schedule(&api, "default", "high")?, Outcome::Unschedulable));
        assert!(util::is_active(&api.store().get(&key).unwrap()));
        Ok(())
    }

    #[test]
    fn exclusive_volume_warns_the_conflicting_assigned_pod_without_granting_a_mount() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOncePod")?;
        bind(&api, &claim, pv)?;
        for name in ["owner", "contender"] {
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {
                    "nodeName": "node-a",
                    "containers": [{"name": "app", "image": "busybox",
                                    "volumeMounts": [{"name": "data", "mountPath": "/data"}]}],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }))?;
            reconcile_volume(&api, "disk")?;
        }
        reconcile_volume(&api, "disk")?;
        let owner = api.get_object("", "pods", "default", "owner").unwrap();
        let contender = api.get_object("", "pods", "default", "contender").unwrap();
        assert!(pod_protected(&owner));
        assert!(!pod_protected(&contender));
        let (events, _) = api.store().list("", "events", Some("default"));
        let mut warnings = events.iter().filter(|event| event["reason"] == "FailedMount");
        let warning = warnings.next().expect("a warning for the blocked Pod");
        assert!(warnings.next().is_none());
        let selector = crate::kube::selector::FieldSelector::parse(
            "involvedObject.kind=Pod,involvedObject.name=contender,involvedObject.namespace=default,reason=FailedMount",
        )?;
        assert!(selector.matches(warning));
        assert_eq!(warning["type"], "Warning");
        assert_eq!(warning["involvedObject"]["uid"], util::uid(&contender));
        assert!(s(warning, "/message").contains("volume uses the ReadWriteOncePod access mode and is already in use by another pod"));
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
        api.finish_pod_deletion("node-a", "default", "first", &util::uid(&first), false, false);
        reconcile_volume(&api, "disk")?;
        assert_eq!(owner(), util::uid(&first));
        assert!(pod_protected(&get("first")));
        assert!(!pod_protected(&get("second")));
        api.finish_pod_deletion("node-a", "default", "first", &util::uid(&first), true, false);
        reconcile_volume(&api, "disk")?;
        assert_eq!(owner(), util::uid(&second));
        assert!(!pod_protected(&get("first")));
        assert!(pod_protected(&get("second")));
        assert_eq!(get("first")["status"]["phase"], "Succeeded");
        Ok(())
    }

    #[test]
    fn retained_csi_volume_becomes_available_after_clearing_the_claim() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        pv["spec"]["persistentVolumeReclaimPolicy"] = json!("Retain");
        set_annotation(&mut pv, PRE_RESIZE_CAPACITY, "512Mi");
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &claim, pv)?;
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        let get = || api.get_object("", "persistentvolumes", "", "disk").unwrap();
        reconcile_volume(&api, "disk")?;
        let mut released = get();
        assert_eq!(released["status"]["phase"], "Released");
        assert_eq!(released["spec"]["claimRef"]["uid"], util::uid(&claim));
        released["spec"].as_object_mut().unwrap().remove("claimRef");
        api.update_object("", "persistentvolumes", released)?;
        reconcile_volume(&api, "disk")?;
        let available = get();
        assert_eq!(available["status"]["phase"], "Available");
        assert_eq!(available["metadata"]["annotations"][PRE_RESIZE_CAPACITY], "512Mi");
        assert!(!util::is_deleting(&available));
        reconcile_volume(&api, "disk")?;
        assert_eq!(get(), available);
        Ok(())
    }

    #[test]
    fn csi_reclaim_checks_persisted_released_policy_and_deletes_at_version() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        let mut pv = pv;
        pv["metadata"]["annotations"] = json!({"pv.kubernetes.io/provisioned-by": "test.csi"});
        pv["metadata"]["finalizers"] =
            json!(["external-provisioner.volume.kubernetes.io/finalizer"]);
        pv["spec"]["persistentVolumeReclaimPolicy"] = json!("Delete");
        let pv = api.update_object("", "persistentvolumes", pv)?;
        bind(&api, &claim, pv)?;
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        super::super::local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "data")
                .is_none()
        );

        // Changing policy to Retain keeps the Released PV intact.
        let mut retained = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        retained["spec"]["persistentVolumeReclaimPolicy"] = json!("Retain");
        api.update_object("", "persistentvolumes", retained)?;
        reconcile_volume(&api, "disk")?;
        let after_retain = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert_eq!(s(&after_retain, "/status/phase"), "Released");
        assert!(!util::is_deleting(&after_retain));

        // Switching back to Delete on the Released revision deletes at that revision.
        let mut deletable = after_retain;
        deletable["spec"]["persistentVolumeReclaimPolicy"] = json!("Delete");
        api.update_object("", "persistentvolumes", deletable)?;
        reconcile_volume(&api, "disk")?;
        let deleting = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(util::is_deleting(&deleting));
        Ok(())
    }

    #[test]
    fn deleting_claim_rejects_late_consumers_without_disrupting_existing_holder()
    -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteMany")?;
        bind(&api, &claim, pv)?;
        for node in ["node-a", "node-b"] {
            api.create_object("", "nodes", None, json!({"metadata": {"name": node}}))?;
            api.create_object(
                GROUP,
                "csinodes",
                None,
                json!({"metadata": {"name": node}, "spec": {"drivers": [{"name": "test.csi", "nodeID": node}]}}),
            )?;
        }
        // Existing holder assigned before claim deletion.
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "holder"},
                "spec": {
                    "nodeName": "node-a",
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        let deleting_claim = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        assert!(util::is_deleting(&deleting_claim));
        reconcile_volume(&api, "disk")?;
        let holder = api.get_object("", "pods", "default", "holder").unwrap();
        assert!(pod_protected(&holder));

        // Direct creation of a new assigned Pod targeting the deleting PVC is rejected.
        let err = api
            .create_object(
                "",
                "pods",
                Some("default"),
                json!({
                    "metadata": {"name": "late-direct"},
                    "spec": {
                        "nodeName": "node-b",
                        "containers": [{"name": "app", "image": "busybox"}],
                        "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                    }
                }),
            )
            .unwrap_err();
        assert!(err.message.contains("being deleted"), "{}", err.message);

        // Defense-in-depth: a pod inserted after deletion gets neither
        // protection nor an attachment, including one placed on the node
        // that already has the holder's attachment.
        let late_ts = util::parse_time(s(&deleting_claim, "/metadata/deletionTimestamp"))
            .unwrap()
            + chrono::Duration::seconds(5);
        let late_pod = |name, node| {
            json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": {
                    "name": name,
                    "namespace": "default",
                    "uid": format!("{name}-uid"),
                    "creationTimestamp": late_ts.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                },
                "spec": {
                    "nodeName": node,
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            })
        };
        for (name, node) in [("late-stored", "node-b"), ("late-same-node", "node-a")] {
            api.store()
                .create(
                    crate::kube::store::ObjectKey::new("", "pods", "default", name),
                    late_pod(name, node),
                )
                .unwrap();
        }
        reconcile_volume(&api, "disk")?;
        let holder = api.get_object("", "pods", "default", "holder").unwrap();
        let late = api.get_object("", "pods", "default", "late-stored").unwrap();
        let late_same = api.get_object("", "pods", "default", "late-same-node").unwrap();
        assert!(pod_protected(&holder));
        assert!(!pod_protected(&late));
        assert!(!pod_protected(&late_same));
        let attachments = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(attachments.len(), 1);
        assert_eq!(s(&attachments[0], "/spec/nodeName"), "node-a");
        Ok(())
    }

    #[tokio::test]
    async fn missing_or_replaced_pv_marks_completed_claim_lost_via_controller() -> anyhow::Result<()>
    {
        let api = std::sync::Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let claim_a = api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "claim-a"},
                "spec": {"storageClassName": "", "volumeName": "disk-a", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }),
        )?;
        let claim_b = api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "claim-b"},
                "spec": {"storageClassName": "", "volumeName": "disk-b", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }),
        )?;
        let pv_a = api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": "disk-a"},
                "spec": {
                    "hostPath": {"path": "/vol-a"},
                    "accessModes": ["ReadWriteOnce"],
                    "capacity": {"storage": "1Gi"},
                    "claimRef": {"namespace": "default", "name": "claim-a", "uid": util::uid(&claim_a)}
                }
            }),
        )?;
        let pv_b = api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": "disk-b"},
                "spec": {
                    "hostPath": {"path": "/vol-b"},
                    "accessModes": ["ReadWriteOnce"],
                    "capacity": {"storage": "1Gi"},
                    "claimRef": {"namespace": "default", "name": "claim-b", "uid": util::uid(&claim_b)}
                }
            }),
        )?;
        super::super::local_volume::bind(&api, &claim_a, pv_a)?;
        super::super::local_volume::bind(&api, &claim_b, pv_b)?;

        let manager = tokio::spawn(super::super::run(api.clone()));
        // Case 1: PV deleted -> claim-a becomes Lost.
        api.store().delete(&ObjectKey::new("", "persistentvolumes", "", "disk-a"), None).unwrap();
        // Case 2: PV replaced referencing another claim -> claim-b becomes Lost via PV event.
        api.store().delete(&ObjectKey::new("", "persistentvolumes", "", "disk-b"), None).unwrap();
        api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": "disk-b"},
                "spec": {
                    "hostPath": {"path": "/vol-b"},
                    "accessModes": ["ReadWriteOnce"],
                    "capacity": {"storage": "1Gi"},
                    "claimRef": {"namespace": "default", "name": "other-claim", "uid": "other-uid"}
                }
            }),
        )?;

        let mut both_lost = false;
        for _ in 0..40 {
            let a = api.get_object("", "persistentvolumeclaims", "default", "claim-a").unwrap();
            let b = api.get_object("", "persistentvolumeclaims", "default", "claim-b").unwrap();
            if s(&a, "/status/phase") == "Lost" && s(&b, "/status/phase") == "Lost" {
                both_lost = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        manager.abort();
        assert!(both_lost, "both missing-PV and replaced-PV claims should transition to Lost");
        Ok(())
    }

    #[tokio::test]
    async fn csi_pv_delete_and_claim_ref_move_mark_classless_binding_lost() -> anyhow::Result<()> {
        use super::super::{Kind, Manager, WorkKey};
        for delete in [true, false] {
            let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
            api.test_enable_csi();
            let api = std::sync::Arc::new(api);
            let (claim, mut pv) = claim_and_volume(&api, "ReadWriteOnce")?;
            // A manually created PV has no provisioner mark or StorageClass.
            pv["metadata"]["annotations"].as_object_mut().unwrap().clear();
            pv = api.update_object("", "persistentvolumes", pv)?;
            bind(&api, &claim, pv)?;
            let get_claim = || api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
            let bound = get_claim();
            assert_eq!(s(&bound, "/status/phase"), "Bound");
            assert!(!super::super::local_volume::is_managed_claim(&bound));
            assert!(s(&bound, "/spec/storageClassName").is_empty());
            assert!(s(&bound, "/metadata/annotations/volume.kubernetes.io~1storage-provisioner").is_empty());
            let volume_key = ObjectKey::new("", "persistentvolumes", "", "disk");
            let mut manager = Manager::new(api.clone());
            manager.resync();
            manager.queue.clear();
            let rv = api.store().current_rv();
            if delete {
                api.store().delete(&volume_key, None).unwrap();
            } else {
                let mut pv = api.store().get(&volume_key).unwrap();
                pv["spec"]["claimRef"] = json!({"name": "other", "namespace": "default", "uid": "other-uid"});
                api.update_object("", "persistentvolumes", pv)?;
            }
            let events = api.store().subscribe(Some(rv)).unwrap().backlog;
            let [event] = events.as_slice() else { panic!("expected only the PV change") };
            manager.observe(event);
            let key = WorkKey::new(Kind::CsiClaim, "default", "data");
            assert!(manager.queue.contains(&key));
            manager.reconcile(&key).await;
            assert_eq!(s(&get_claim(), "/status/phase"), "Lost");
            assert_eq!(s(&get_claim(), "/spec/volumeName"), "disk");
        }
        Ok(())
    }

    fn node_and_driver(api: &ApiState, name: &str) -> anyhow::Result<()> {
        api.create_object("", "nodes", None, json!({"metadata": {"name": name}}))?;
        api.create_object(
            GROUP,
            "csinodes",
            None,
            json!({"metadata": {"name": name}, "spec": {"drivers": [{"name": "test.csi", "nodeID": name}]}}),
        )?;
        Ok(())
    }

    #[test]
    fn claim_deletion_recovers_only_the_pod_assigned_before_it() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteMany")?;
        bind(&api, &claim, pv)?;
        let claim_uid = util::uid(&claim).to_string();
        for node in ["node-a", "node-b"] {
            node_and_driver(&api, node)?;
        }
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "holder"},
                "spec": {
                    "nodeName": "node-a",
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "pending"},
                "spec": {
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;
        let same_second = "2020-06-01T00:00:00Z";
        for name in ["holder", "pending"] {
            let mut pod = api.get_object("", "pods", "default", name).unwrap();
            pod["metadata"]["creationTimestamp"] = json!(same_second);
            api.store()
                .update(
                    crate::kube::store::ObjectKey::new("", "pods", "default", name),
                    pod,
                    None,
                )
                .unwrap();
        }
        let holder = api.get_object("", "pods", "default", "holder").unwrap();
        assert!(assignment_covers(&holder, "data", &claim_uid));
        assert!(
            assignment_annotation(&api.get_object("", "pods", "default", "pending").unwrap())
                .is_empty()
        );
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        let mut deleting = api
            .get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap();
        deleting["metadata"]["deletionTimestamp"] = json!(same_second);
        api.store()
            .update(
                crate::kube::store::ObjectKey::new("", "persistentvolumeclaims", "default", "data"),
                deleting,
                None,
            )
            .unwrap();
        // An older leader assigns the still-pending Pod after deletion, with
        // no assignment record and in the same second the claim was deleted.
        let mut late = api.get_object("", "pods", "default", "pending").unwrap();
        late["spec"]["nodeName"] = json!("node-b");
        api.store()
            .update(
                crate::kube::store::ObjectKey::new("", "pods", "default", "pending"),
                late,
                None,
            )
            .unwrap();
        reconcile_volume(&api, "disk")?;
        assert!(pod_protected(
            &api.get_object("", "pods", "default", "holder").unwrap()
        ));
        assert!(!pod_protected(
            &api.get_object("", "pods", "default", "pending").unwrap()
        ));
        let attachments = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(attachments.len(), 1);
        assert_eq!(s(&attachments[0], "/spec/nodeName"), "node-a");
        Ok(())
    }

    #[test]
    fn claim_ref_change_keeps_the_attachment_until_unpublish() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        node_and_driver(&api, "work")?;
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "consumer"},
                "spec": {
                    "nodeName": "work",
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;
        reconcile_volume(&api, "disk")?;
        let pv_uid =
            util::uid(&api.get_object("", "persistentvolumes", "", "disk").unwrap()).to_string();
        let attachment = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(attachment.len(), 1);
        assert_eq!(
            s(
                &attachment[0],
                "/metadata/annotations/storage.litek8s.dev~1pv-uid"
            ),
            pv_uid
        );
        // Persist the shape written by an older server after publication.
        let key = crate::kube::store::ObjectKey::new(GROUP, "volumeattachments", "", &util::name(&attachment[0]));
        let mut legacy = attachment[0].clone();
        legacy["metadata"]["annotations"].as_object_mut().unwrap().remove(ATTACHMENT_PODS);
        api.store().update(key, legacy, None).unwrap();
        let key = crate::kube::store::ObjectKey::new("", "pods", "default", "consumer");
        let mut legacy_pod = api.store().get(&key).unwrap();
        remove_assignment(&mut legacy_pod);
        api.store().update(key, legacy_pod, None).unwrap();
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        let mut moved = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        moved["spec"]["claimRef"] = json!({
            "namespace": "other", "name": "elsewhere", "uid": "other-uid"
        });
        api.update_object("", "persistentvolumes", moved)?;
        reconcile_volume(&api, "disk")?;
        let still = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(
            still.len(),
            1,
            "the published attachment stays with its holder"
        );
        assert!(pod_protected(
            &api.get_object("", "pods", "default", "consumer").unwrap()
        ));
        let volume = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert_eq!(s(&volume, "/status/phase"), "Bound");
        assert!(!util::is_deleting(&volume));

        let pod = api.get_object("", "pods", "default", "consumer").unwrap();
        util::write_status(&api, "", "pods", &pod, json!({"phase": "Succeeded"}))?;
        api.finish_pod_deletion("work", "default", "consumer", &util::uid(&pod), true, false);
        assert!(!pod_protected(
            &api.get_object("", "pods", "default", "consumer").unwrap()
        ));
        reconcile_volume(&api, "disk")?;
        assert!(
            api.store()
                .list(GROUP, "volumeattachments", None)
                .0
                .is_empty()
        );
        let held = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert_eq!(s(&held, "/status/phase"), "Bound");
        reconcile_volume(&api, "disk")?;
        let released = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(util::is_deleting(&released) || s(&released, "/status/phase") == "Released");
        Ok(())
    }

    #[test]
    fn migrating_a_shared_attachment_preserves_an_unstamped_terminating_holder() -> anyhow::Result<()> {
        use crate::kube::store::ObjectKey;

        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        node_and_driver(&api, "work")?;
        for name in ["a", "b"] {
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"nodeName": "work", "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]},
            }))?;
        }
        reconcile_volume(&api, "disk")?;
        let attachments = || api.store().list(GROUP, "volumeattachments", None).0;
        let mut legacy = attachments().pop().unwrap();
        let key = ObjectKey::new(GROUP, "volumeattachments", "", &util::name(&legacy));
        legacy["metadata"]["annotations"].as_object_mut().unwrap().remove(ATTACHMENT_PODS);
        api.store().update(key, legacy, None).unwrap();
        let key = ObjectKey::new("", "pods", "default", "a");
        let mut a = api.store().get(&key).unwrap();
        remove_assignment(&mut a);
        api.store().update(key, a.clone(), None).unwrap();
        api.delete_named("", "pods", "default", "a")?;

        reconcile_volume(&api, "disk")?;
        let have = attachments().pop().unwrap();
        assert!(recorded_pod_uids(&have).contains(&util::uid(&a).as_str()));
        let b = api.get_object("", "pods", "default", "b").unwrap();
        util::write_status(&api, "", "pods", &b, json!({"phase": "Succeeded"}))?;
        api.finish_pod_deletion("work", "default", "b", &util::uid(&b), true, false);
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;

        reconcile_volume(&api, "disk")?;
        assert_eq!(attachments().len(), 1);
        api.finish_pod_deletion("work", "default", "a", &util::uid(&a), true, false);
        reconcile_volume(&api, "disk")?;
        assert!(attachments().is_empty());
        Ok(())
    }

    #[test]
    fn no_attach_volume_keeps_its_publication_after_a_claim_ref_change() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        api.create_object(GROUP, "csidrivers", None, json!({
            "metadata": {"name": "test.csi"}, "spec": {"attachRequired": false},
        }))?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {"nodeName": "work", "containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]},
        }))?;
        reconcile_volume(&api, "disk")?;
        let get_volume = || api.get_object("", "persistentvolumes", "", "disk").unwrap();
        let mut moved = get_volume();
        assert!(publication_authorizes(&moved, &pod, &claim, "work"));
        assert!(api.store().list(GROUP, "volumeattachments", None).0.is_empty());
        // An older NoAttach publication did not leave a PV record.
        moved["metadata"]["annotations"].as_object_mut().unwrap().remove(PUBLICATIONS);
        api.delete_named(GROUP, "csidrivers", "", "test.csi")?;
        moved["spec"]["claimRef"] = json!({"namespace": "other", "name": "replaced", "uid": "other"});
        api.update_object("", "persistentvolumes", moved)?;
        reconcile_volume(&api, "disk")?;
        assert_eq!(s(&get_volume(), "/status/phase"), "Bound");
        assert!(legacy_publication_holder(&api, &get_volume()));
        let live = api.get_object("", "pods", "default", "consumer").unwrap();
        util::write_status(&api, "", "pods", &live, json!({"phase": "Succeeded"}))?;
        api.finish_pod_deletion("work", "default", "consumer", &util::uid(&pod), true, false);
        reconcile_volume(&api, "disk")?;
        assert_eq!(s(&get_volume(), "/status/phase"), "Released");
        Ok(())
    }

    #[tokio::test]
    async fn late_status_patch_cannot_mark_a_reattached_volume_ready() -> anyhow::Result<()> {
        use crate::kube::server::{Req, route};
        use std::sync::Arc;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let api = Arc::new(api);
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        node_and_driver(&api, "work")?;
        let start = |name: &str| -> anyhow::Result<Value> {
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"nodeName": "work", "containers": [{"name": "app", "image": "busybox",
                    "volumeMounts": [{"name": "disk", "mountPath": "/data"}]}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]}
            }))?;
            reconcile_volume(&api, "disk")?;
            let mut attachments = api.store().list(GROUP, "volumeattachments", None).0;
            assert_eq!(attachments.len(), 1);
            Ok(attachments.pop().unwrap())
        };
        let old = start("first")?;
        let pod = api.get_object("", "pods", "default", "first").unwrap();
        util::write_status(&api, "", "pods", &pod, json!({"phase": "Succeeded"}))?;
        api.finish_pod_deletion("work", "default", "first", &util::uid(&pod), true, false);
        reconcile_volume(&api, "disk")?;
        assert!(api.store().list(GROUP, "volumeattachments", None).0.is_empty());

        let new = start("second")?;
        assert_eq!(new["spec"], old["spec"]);
        assert_ne!(util::uid(&old), util::uid(&new));
        // A sidecar can address the old name without a UID or resourceVersion.
        let path = |obj: &Value| format!("/apis/storage.k8s.io/v1/volumeattachments/{}/status", util::name(obj));
        let patch = Req::for_test(hyper::Method::PATCH, "", "application/merge-patch+json",
            br#"{"status":{"attached":true}}"#);
        assert!(route(&api, &path(&old), &patch, None).await.unwrap_err().is_not_found());
        let current = || api.get_object(GROUP, "volumeattachments", "", &util::name(&new)).unwrap();
        assert_eq!(current(), new);
        assert!(route(&api, &path(&new), &patch, None).await?.status().is_success());
        assert_eq!(current()["status"]["attached"], true);
        Ok(())
    }

    #[test]
    fn same_name_replacement_keeps_the_published_attachment() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let (claim, pv) = claim_and_volume(&api, "ReadWriteOnce")?;
        bind(&api, &claim, pv)?;
        node_and_driver(&api, "work")?;
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "consumer"},
                "spec": {
                    "nodeName": "work",
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )?;
        reconcile_volume(&api, "disk")?;
        let published = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(published.len(), 1);
        let old_uid = s(
            &published[0],
            "/metadata/annotations/storage.litek8s.dev~1pv-uid",
        )
        .to_string();
        assert!(!old_uid.is_empty());
        let mut attached = published[0].clone();
        attached["status"] = json!({"attached": true, "attachmentMetadata": {"identity": "old"}});
        let attached = api.update_status(GROUP, "volumeattachments", attached)?;
        assert!(publish_authorized(
            &attached, &old_uid, "default", "data", &util::uid(&claim), "work", "test.csi",
        ));

        let mut replacement = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        replacement["metadata"]["uid"] = json!("replacement-uid");
        api.store()
            .update(
                crate::kube::store::ObjectKey::new("", "persistentvolumes", "", "disk"),
                replacement,
                None,
            )
            .unwrap();
        reconcile_volume(&api, "disk")?;
        let kept = api.store().list(GROUP, "volumeattachments", None).0;
        assert_eq!(kept.len(), 1);
        assert!(!publish_authorized(
            &kept[0], "replacement-uid", "default", "data", &util::uid(&claim), "work", "test.csi",
        ));
        assert_eq!(
            s(
                &kept[0],
                "/metadata/annotations/storage.litek8s.dev~1pv-uid"
            ),
            old_uid
        );
        assert!(pod_protected(
            &api.get_object("", "pods", "default", "consumer").unwrap()
        ));
        let volume = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert_eq!(util::uid(&volume), "replacement-uid");
        assert!(!util::is_deleting(&volume));

        let pod = api.get_object("", "pods", "default", "consumer").unwrap();
        util::write_status(&api, "", "pods", &pod, json!({"phase": "Succeeded"}))?;
        api.finish_pod_deletion("work", "default", "consumer", &util::uid(&pod), true, false);
        reconcile_volume(&api, "disk")?;
        assert!(
            api.store()
                .list(GROUP, "volumeattachments", None)
                .0
                .is_empty(),
            "unpublish lets the replacement drop the old attachment"
        );
        Ok(())
    }

}
