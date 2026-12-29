//! Report references to bound PVCs, independently of deletion protection.
//! An unscheduled Pod counts even though it cannot have mounted the volume.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::util::{self, s};
use super::{Requeue, ephemeral_volume};
use crate::kube::server::{ApiError, ApiState};

fn terminated(pod: &Value) -> bool {
    util::is_terminal(pod)
        || (util::is_deleting(pod)
            && ["initContainerStatuses", "containerStatuses", "ephemeralContainerStatuses"]
                .iter()
                .all(|key| {
                    pod["status"][*key].as_array().into_iter().flatten().all(|status| {
                        !status["state"]["terminated"].is_null() || !status["state"]["waiting"].is_null()
                    })
                }))
}

/// The work queue groups keys by kind and namespace. Decode the namespace's
/// Pods once per batch, discarding the snapshot before observing new events.
#[derive(Default)]
pub(super) struct Usage {
    namespace: String,
    claims: HashSet<String>,
    ephemeral: HashMap<String, Vec<String>>,
}

impl Usage {
    fn record(&mut self, pod: &Value) {
        if terminated(pod) {
            return;
        }
        for volume in pod["spec"]["volumes"].as_array().into_iter().flatten() {
            if let Some(name) = volume["persistentVolumeClaim"]["claimName"].as_str() {
                self.claims.insert(name.to_owned());
            } else if let Some(name) = ephemeral_volume::name(pod, volume) {
                // More than one (pod, volume) pair can generate the same name.
                let uid = util::uid(pod);
                if !uid.is_empty() {
                    self.ephemeral.entry(name).or_default().push(uid);
                }
            }
        }
    }

    fn used(&self, claim: &Value) -> bool {
        let name = s(claim, "/metadata/name");
        self.claims.contains(name)
            || self.ephemeral.get(name).is_some_and(|uids| {
                uids.iter().any(|uid| util::controlled_by(claim, uid))
            })
    }

    pub(super) fn reconcile(&mut self, api: &ApiState, ns: &str, name: &str) -> Result<Requeue, ApiError> {
        let Some(claim) = api.get_object("", "persistentvolumeclaims", ns, name) else {
            return Ok(None);
        };
        if s(&claim, "/status/phase") != "Bound" || util::is_deleting(&claim) {
            return Ok(None);
        }
        if self.namespace != ns {
            *self = Self { namespace: ns.to_owned(), ..Self::default() };
            for pod in api.store().values("", "pods", Some(ns)).0 {
                self.record(&pod);
            }
        }
        let used = self.used(&claim);
        let mut conditions = util::conditions_of(&claim);
        let existing = conditions.iter_mut().find(|c| c["type"] == "Unused");
        if existing.as_ref().is_some_and(|c| (c["status"] == "True") != used) {
            return Ok(None);
        }
        let (status, reason, message) = if used {
            ("False", "PodUsingPVC", "A pod is currently referencing this PVC")
        } else {
            ("True", "NoPodsUsingPVC", "No pods are currently referencing this PVC")
        };
        let condition = json!({
            "type":"Unused", "status":status, "reason":reason, "message":message,
            "lastTransitionTime":util::rfc3339(util::now())
        });
        match existing {
            Some(old) => *old = condition,
            None => conditions.push(condition),
        }
        let mut status = claim["status"].clone();
        status["conditions"] = Value::Array(conditions);
        util::write_status(api, "", "persistentvolumeclaims", &claim, status)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pvc_unused_terminating_pod_counts_until_all_containers_stop() {
        let mut pod = json!({
            "metadata":{"deletionTimestamp":"2026-01-01T00:00:00Z"},
            "status":{"phase":"Running"}
        });
        assert!(terminated(&pod));
        for key in ["initContainerStatuses", "containerStatuses", "ephemeralContainerStatuses"] {
            pod["status"][key] = json!([{"state":{"running":{}}}]);
            assert!(!terminated(&pod));
            pod["status"][key] = json!([{"state":{"waiting":{}}},{"state":{"terminated":{}}}]);
            assert!(terminated(&pod));
        }
        pod["metadata"] = json!({});
        assert!(!terminated(&pod));
        pod["status"]["phase"] = json!("Failed");
        assert!(terminated(&pod));
    }

    #[test]
    fn pvc_unused_ephemeral_claim_requires_matching_controller_uid() {
        let mut usage = Usage::default();
        usage.record(&json!({
            "metadata":{"name":"demo","uid":"current"},
            "spec":{"volumes":[{"name":"scratch","ephemeral":{"volumeClaimTemplate":{}}}]}
        }));
        let mut claim = json!({"metadata":{"name":"demo-scratch",
            "ownerReferences":[{"uid":"previous","controller":true}]}});
        assert!(!usage.used(&claim));
        claim["metadata"]["ownerReferences"][0]["uid"] = json!("current");
        assert!(usage.used(&claim));
    }
}
