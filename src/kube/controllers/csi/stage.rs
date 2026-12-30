//! A failed NodeUnstageVolume can outlive the Pod mount. For a driver
//! without attachments, retain the exact PV publication as a stage hold
//! until its node reports successful unstage or a local successor.
use super::*;
use crate::kube::store::{CommitFence, RevisionGuard, resource_version};
use serde::{Deserialize, Serialize};

pub(crate) const RESOURCE: &str = "csi-stage-cleanup";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Probe,
    Hold(String),
    Release(String),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Request {
    pub pod_uid: String,
    pub pv_uid: String,
    pub driver: String,
    pub handle: String,
    pub action: Action,
}

pub(in crate::kube::controllers) fn holds_claim(api: &ApiState, claim: &Value) -> bool {
    let name = s(claim, "/spec/volumeName");
    !name.is_empty()
        && api
            .get_object("", "persistentvolumes", "", name)
            .is_some_and(|pv| {
                parse_publications(&pv).iter().any(|p| {
                    p.unstaging
                        && p.pv_uid == s(&pv, "/metadata/uid")
                        && p.claim_uid == s(claim, "/metadata/uid")
                })
            })
}

pub(crate) fn report(
    api: &ApiState,
    node: &str,
    query: &str,
    fence: &CommitFence,
) -> Option<Value> {
    let request: Request = serde_json::from_str(query).ok()?;
    let find = |pv: &Value| s(pv, "/metadata/uid") == request.pv_uid;
    let mut pv = match &request.action {
        // Filesystem journals identify the PV by UID, including across
        // replacement. Only probe on the exceptional unstage failure path.
        Action::Probe => api
            .store()
            .values("", "persistentvolumes", None)
            .0
            .find(find)?,
        Action::Hold(name) | Action::Release(name) => {
            let Some(pv) = api
                .get_object("", "persistentvolumes", "", name)
                .filter(find)
            else {
                return Some(json!(matches!(request.action, Action::Release(_))));
            };
            pv
        }
    };
    let mut pubs = parse_publications(&pv);
    let index = pubs.iter().position(|p| {
        p.pod_uid == request.pod_uid && p.pv_uid == request.pv_uid && p.driver == request.driver
    });
    let Some(index) = index else {
        return Some(json!(matches!(request.action, Action::Release(_))));
    };
    let p = pubs[index].clone();
    if p.node != node
        || driver(&pv) != p.driver
        || s(&pv, "/spec/csi/volumeHandle") != request.handle
    {
        return None;
    }
    if matches!(request.action, Action::Release(_)) {
        // A lost response may leave only the local journal. Never
        // invalidate a newer consumer of this volume.
        // Also cancel a timed-out Hold that may still be in flight.
        if p.unstaging
            || api
                .get_object("", "pods", &p.pod_ns, &p.pod_name)
                .is_some_and(|pod| util::is_deleting(&pod) && util::uid(&pod) == p.pod_uid)
        {
            pubs.remove(index);
            write_publications(&mut pv, &pubs);
            api.update_object_fenced("", "persistentvolumes", pv, fence.clone())
                .ok()?;
        } else {
            return None;
        }
        return Some(json!(true));
    }
    let pod = api.get_object("", "pods", &p.pod_ns, &p.pod_name)?;
    let csi_driver = api.get_object(GROUP, "csidrivers", "", &p.driver)?;
    if !util::is_deleting(&pod)
        || !pod_protected(&pod)
        || util::uid(&pod) != p.pod_uid
        || s(&pod, "/spec/nodeName") != node
        || !super::super::local_volume::has_finalizer(&pv, VOLUME_PROTECTION)
        || csi_driver["spec"]["attachRequired"] != false
        || api.store().any(GROUP, "volumeattachments", None, |a| {
            s(a, "/spec/source/persistentVolumeName") == s(&pv, "/metadata/name")
        })
    {
        return None;
    }
    let claim = api.get_object("", "persistentvolumeclaims", &p.claim_ns, &p.claim_name)?;
    if !claim_protected(&claim)
        || util::uid(&claim) != p.claim_uid
        || !util::claim_bound_to_volume(&claim, &pv)
    {
        return None;
    }
    if matches!(request.action, Action::Probe) {
        return Some(json!(util::name(&pv)));
    }
    if !p.unstaging {
        let mut guarded = fence.clone();
        guarded.guards.extend([
            RevisionGuard {
                key: ObjectKey::new(GROUP, "csidrivers", "", &p.driver),
                rv: resource_version(&csi_driver)?,
            },
            RevisionGuard {
                key: ObjectKey::new("", "pods", &p.pod_ns, &p.pod_name),
                rv: resource_version(&pod)?,
            },
            RevisionGuard {
                key: ObjectKey::new("", "persistentvolumeclaims", &p.claim_ns, &p.claim_name),
                rv: resource_version(&claim)?,
            },
        ]);
        pubs[index].unstaging = true;
        write_publications(&mut pv, &pubs);
        api.update_object_fenced("", "persistentvolumes", pv, guarded)
            .ok()?;
    }
    // The hold must commit first. Repeating either half after a crash
    // is safe, including if an unrelated Pod finalizer is still present.
    api.finish_pod_deletion_fenced(node, &p.pod_ns, &p.pod_name, &p.pod_uid, true, false, fence);
    Some(json!(true))
}
