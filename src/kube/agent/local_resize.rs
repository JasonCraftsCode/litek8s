//! A local disk is expanded out of band. Only the node holding a writable
//! assigned mount can acknowledge the administrator's pending allocation.
use crate::kube::{
    controllers::{
        csi, local_volume,
        util::{self, s},
    },
    quantity,
    server::ApiState,
    store::{CommitFence, ObjectKey, RevisionGuard, resource_version},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) const RESOURCE: &str = "local-volume-expansion";

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Plan {
    claim_uid: String,
    pv_uid: String,
    path: String,
    bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Request {
    claim: String,
    completed: Option<Plan>,
}

fn allocation<'a>(claim: &'a Value, pv: &Value) -> Option<&'a Value> {
    use std::cmp::Ordering::*;
    let size = claim.pointer("/status/allocatedResources/storage")?;
    (s(claim, "/status/allocatedResourceStatuses/storage") == "NodeResizePending"
        && quantity::cmp_exact(claim.pointer("/status/capacity/storage")?, size) == Some(Less)
        && quantity::cmp_exact(claim.pointer("/spec/resources/requests/storage")?, size)
            == Some(Equal)
        && quantity::cmp_exact(pv.pointer("/spec/capacity/storage")?, size) == Some(Equal)
        && quantity::cmp_exact(size, &json!(quantity::positive_units(size)?)) == Some(Equal))
    .then_some(size)
}

// The hub supplies a live, assigned Pod and a fenced node session. Rebuild
// the same plan for the acknowledgement, including both object identities.
pub(super) fn handle(
    api: &ApiState,
    node: &str,
    namespace: &str,
    pod: &Value,
    query: &str,
    fence: &CommitFence,
) -> Option<Value> {
    let request: Request = serde_json::from_str(query).ok()?;
    if s(pod, "/metadata/namespace") != namespace || util::is_deleting(pod) {
        return None;
    }
    let claim = api.get_object("", "persistentvolumeclaims", namespace, &request.claim)?;
    let pv = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"))?;
    let class = csi::class(api, &claim)?;
    let worker = api.get_object("", "nodes", "", node)?;
    let mounts = super::volumes::mounted_volume_names(pod);
    if !pod["spec"]["volumes"].as_array()?.iter().any(|v| {
        mounts.contains(s(v, "/name"))
            && csi::claim_name(pod, v).as_deref() == Some(&request.claim)
            && v["persistentVolumeClaim"]["readOnly"] != true
    }) || !crate::kube::controllers::ephemeral_volume::allows(pod, &claim)
        || !local_volume::mountable(&pv, &claim)
        || !local_volume::backing(&pv)?.fits_node(&pv, &worker)
        || util::is_deleting(&claim)
        || util::is_deleting(&pv)
        || util::is_deleting(&worker)
        || local_volume::recorded_volume_uid(&claim).is_empty()
        || class["allowVolumeExpansion"] != true
        || class["provisioner"] != "kubernetes.io/no-provisioner"
        || !csi::supports_node_expansion(&claim)
        || !csi::supports_node_expansion(&pv)
        || !s(&pv, "/spec/local/path").starts_with("/dev/")
    {
        return None;
    }
    let Some(size) = allocation(&claim, &pv) else {
        return Some(Value::Null);
    };
    let plan = Plan {
        claim_uid: util::uid(&claim),
        pv_uid: util::uid(&pv),
        path: s(&pv, "/spec/local/path").into(),
        bytes: quantity::positive_units(size)? as u64,
    };
    let Some(completed) = request.completed else {
        return Some(json!(plan));
    };
    if completed != plan {
        return None;
    }
    let mut guarded = fence.clone();
    for (group, resource, ns, obj) in [
        ("", "pods", namespace, pod),
        ("", "persistentvolumes", "", &pv),
        ("storage.k8s.io", "storageclasses", "", &class),
        ("", "nodes", "", &worker),
    ] {
        guarded.guards.push(RevisionGuard {
            key: ObjectKey::new(group, resource, ns, &util::name(obj)),
            rv: resource_version(obj)?,
        });
    }
    let mut updated = claim.clone();
    super::csi::expansion::finish(&mut updated["status"], size);
    Some(json!(
        api.update_status_guarded("", "persistentvolumeclaims", updated, guarded)
            .is_ok()
    ))
}

#[cfg(target_os = "linux")]
pub(super) async fn reconcile<R: super::PodRuntime>(
    agent: &super::Agent<R>,
    pod: &Value,
    volumes: &std::collections::HashMap<String, super::volumes::Prepared>,
) -> bool {
    let mut retry = false;
    let (ns, name) = util::ns_name(pod);
    for (key, volume) in volumes {
        let super::volumes::Prepared::Media { publication, claim: Some(claim) } = volume else {
            continue;
        };
        if claim.read_only || !publication.growth_enabled() {
            continue;
        }
        let attempt = async {
            let link = agent
                .link()
                .ok_or_else(|| anyhow::anyhow!("node disconnected"))?;
            let mut request = Request {
                claim: claim.name.clone(),
                completed: None,
            };
            let Some(value) = link
                .get_for_pod(pod, RESOURCE, &ns, &serde_json::to_string(&request)?)
                .await?
            else {
                return Ok(false);
            };
            let Some(plan) = serde_json::from_value::<Option<Plan>>(value)? else {
                return Ok(false);
            };
            anyhow::ensure!(
                plan.pv_uid == claim.pv_uid
                    && plan.claim_uid == claim.claim_uid
                    && publication.identity().0 == std::path::Path::new(&plan.path),
                "stale local publication"
            );
            let mounted = publication.clone();
            tokio::task::spawn_blocking(move || mounted.grow(plan.bytes)).await??;
            request.completed = Some(plan);
            let completed = link
                .get_for_pod(pod, RESOURCE, &ns, &serde_json::to_string(&request)?)
                .await?;
            Ok::<bool, anyhow::Error>(completed == Some(json!(false)))
        }
        .await;
        match attempt {
            Ok(refresh) => retry |= refresh,
            Err(error) => {
                agent
                    .pod_event(
                        &ns,
                        &name,
                        &util::uid(pod),
                        "Warning",
                        "FileSystemResizeFailed",
                        format!("local volume {key}: {error}"),
                    )
                    .await;
                retry = true;
            }
        }
    }
    retry
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_resize_requires_the_same_larger_allocation_on_both_objects() {
        let mut claim = json!({"spec":{"resources":{"requests":{"storage":"30Mi"}}},
            "status":{"capacity":{"storage":"20Mi"},"allocatedResources":{"storage":"30Mi"},
            "allocatedResourceStatuses":{"storage":"NodeResizePending"}}});
        let pv = json!({"spec":{"capacity":{"storage":"31457280"}}});
        assert_eq!(allocation(&claim, &pv), Some(&json!("30Mi")));
        assert!(allocation(&claim, &json!({"spec":{"capacity":{"storage":"20Mi"}}})).is_none());
        claim["status"]["capacity"]["storage"] = json!("40Mi");
        assert!(allocation(&claim, &pv).is_none());
    }
}
