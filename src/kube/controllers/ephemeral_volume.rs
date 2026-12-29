//! Generic ephemeral volumes are PVCs controlled by a single Pod.

use std::time::Duration;

use crate::kube::server::{ApiError, ApiState};
use crate::kube::store::{CommitFence, ObjectKey, RevisionGuard, resource_version};
use serde_json::{Value, json};

use super::util::{self, s};

pub(crate) fn name(pod: &Value, volume: &Value) -> Option<String> {
    let pod_name = s(pod, "/metadata/name");
    let volume_name = s(volume, "/name");
    (!pod_name.is_empty()
        && !volume_name.is_empty()
        && volume["ephemeral"]["volumeClaimTemplate"].is_object())
    .then(|| format!("{pod_name}-{volume_name}"))
}

/// A predictable name alone is insufficient after a Pod is replaced
/// or when an unrelated claim already occupies the generated name.
pub(crate) fn owned(pod: &Value, claim: &Value) -> bool {
    let uid = s(pod, "/metadata/uid");
    !uid.is_empty()
        && s(pod, "/metadata/namespace") == s(claim, "/metadata/namespace")
        && util::controlled_by(claim, uid)
}

pub(super) fn requested(pod: &Value) -> bool {
    pod["spec"]["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|v| !v["ephemeral"].is_null())
}

pub(crate) fn allows(pod: &Value, claim: &Value) -> bool {
    let claim_name = s(claim, "/metadata/name");
    let Some(volume) = claim_name
        .strip_prefix(s(pod, "/metadata/name"))
        .and_then(|suffix| suffix.strip_prefix('-'))
    else {
        return true;
    };
    !pod["spec"]["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|v| v["name"] == volume && !v["ephemeral"].is_null())
        || owned(pod, claim)
}

pub(super) fn reconcile(
    api: &ApiState,
    ns: &str,
    pod_name: &str,
) -> Result<super::Requeue, ApiError> {
    let Some(pod) = api
        .get_object("", "pods", ns, pod_name)
        .filter(util::is_active)
    else {
        return Ok(None);
    };
    let mut retry = None;
    for volume in pod["spec"]["volumes"].as_array().into_iter().flatten() {
        let Some(name) = name(&pod, volume) else {
            continue;
        };
        // Older releases could store malformed templates. Do not let
        // an upgrade turn those into new storage allocations.
        if crate::kube::validation::ephemeral_template(volume).is_err() {
            continue;
        }
        if let Some(claim) = api.get_object("", "persistentvolumeclaims", ns, &name) {
            if !owned(&pod, &claim) || util::is_deleting(&claim) {
                // A previous Pod with this name may still be unpublishing.
                // Its claim deletion event need not mention this Pod's UID.
                retry = Some(Duration::from_secs(10));
            }
            continue;
        }
        let template = &volume["ephemeral"]["volumeClaimTemplate"];
        let mut metadata = json!({"name":name,"ownerReferences":[util::owner_ref(&pod)]});
        for field in ["labels", "annotations"] {
            if let Some(values) = template["metadata"].get(field) {
                metadata[field] = values.clone();
            }
        }
        let claim = json!({"metadata":metadata,"spec":template["spec"]});
        // Use normal PVC admission and quota. Never create after deletion
        // or on behalf of a same-name replacement during admission.
        let fence = CommitFence {
            guard: Some(RevisionGuard {
                key: ObjectKey::new("", "pods", ns, pod_name),
                rv: resource_version(&pod).expect("stored Pod has a revision"),
            }),
            ..Default::default()
        };
        if let Err(err) =
            api.create_object_fenced("", "persistentvolumeclaims", Some(ns), claim, None, fence)
        {
            if err.is_already_exists() || err.is_conflict() {
                return Ok(Some(Duration::from_secs(1)));
            }
            util::record_event_counted(
                api,
                &pod,
                "Warning",
                "FailedBinding",
                &format!(
                    "Failed to create ephemeral volume claim {name:?}: {}",
                    err.message
                ),
                "ephemeral-volume-controller",
            );
            return Err(err);
        }
    }
    Ok(retry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::controllers::csi;

    #[test]
    fn generic_ephemeral_claim_respects_quota_and_drives_csi_attachment() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let ns = "default";
        api.create_object(
            "",
            "resourcequotas",
            Some(ns),
            json!({
                "metadata":{"name":"limit"}, "spec":{"hard":{"persistentvolumeclaims":"0"}}
            }),
        )?;
        api.create_object("", "pods", Some(ns), json!({
            "metadata":{"name":"job"},
            "spec":{"nodeName":"worker","containers":[{"name":"app","image":"busybox",
                "volumeMounts":[{"name":"data","mountPath":"/mnt"}]}],
                "volumes":[{"name":"data","ephemeral":{"volumeClaimTemplate":{"spec":{
                    "storageClassName":"","accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}
                }}}}]}
        }))?;
        let get = || api.get_object("", "persistentvolumeclaims", ns, "job-data");
        assert!(
            reconcile(&api, ns, "job")
                .unwrap_err()
                .message
                .contains("quota")
        );
        assert!(get().is_none());
        api.delete_named("", "resourcequotas", ns, "limit")?;
        reconcile(&api, ns, "job")?;
        api.create_object(csi::GROUP, "csinodes", None, json!({
            "metadata":{"name":"worker"}, "spec":{"drivers":[{"name":"test.csi","nodeID":"worker"}]}
        }))?;
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata":{"name":"disk"}, "spec":{"capacity":{"storage":"1Gi"},"accessModes":["ReadWriteOnce"],
                "csi":{"driver":"test.csi","volumeHandle":"test"}}
        }))?;
        csi::bind(&api, &get().unwrap(), pv)?;
        csi::reconcile_volume(&api, "disk")?;
        let pod = api.get_object("", "pods", ns, "job").unwrap();
        let pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(csi::publication_authorizes(
            &pv,
            &pod,
            &get().unwrap(),
            "worker"
        ));
        let attachments = api.store().list(csi::GROUP, "volumeattachments", None).0;
        assert_eq!(attachments.len(), 1);
        assert_eq!(
            attachments[0]["spec"]["source"]["persistentVolumeName"],
            "disk"
        );
        Ok(())
    }
}
