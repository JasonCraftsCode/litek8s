//! The external resizer grows the backend and marks the claim ready for the
//! node. Only the node with a published filesystem can complete that resize.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::kube::controllers::{csi, util};
use crate::kube::grpc::GrpcStatus;
use crate::kube::quantity;
use crate::kube::server::{ApiError, ApiState};

use super::super::{Agent, PodRuntime, volumes::Prepared};
use super::{NodeVolumes, TIMEOUT, mounted, path_str, s, wire};

pub(in crate::kube::agent) const RESOURCE: &str = "csi-volume-expansion";
const PV_SIZE: &str = "/spec/capacity/storage";
const CLAIM_SIZE: &str = "/status/capacity/storage";
const RESIZE_STATUS: &str = "/status/allocatedResourceStatuses/storage";
const PENDING: &str = "NodeResizePending";
const IN_PROGRESS: &str = "NodeResizeInProgress";
const FS_PENDING: &str = "FileSystemResizePending";

#[derive(Serialize, Deserialize)]
struct Consumer<'a> {
    pod: &'a str,
    uid: &'a str,
    claim: &'a str,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Resize {
    claim_uid: String,
    pv_uid: String,
    bytes: i64,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    resize: Resize,
    pv: Value,
    exclusive: bool,
    recovery: bool,
    secrets: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    InProgress,
    Complete,
    Infeasible(u32),
}

#[derive(Serialize, Deserialize)]
struct Report {
    resize: Resize,
    outcome: Outcome,
}

#[derive(Serialize, Deserialize)]
struct Request<'a> {
    #[serde(borrow)]
    consumer: Consumer<'a>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    report: Option<Report>,
}

fn bytes(value: &Value, field: &str) -> Option<i64> {
    let milli = value.pointer(field).and_then(quantity::milli_of)?;
    if milli <= 0 {
        return None;
    }
    i64::try_from(milli / 1000 + i128::from(milli % 1000 != 0)).ok()
}

pub(in crate::kube::agent) fn node_pending(claim: &Value) -> bool {
    match s(claim, RESIZE_STATUS) {
        PENDING => true,
        "" => util::condition(claim, FS_PENDING).is_some_and(|c| c["status"] == "True"),
        _ => false,
    }
}

fn target(claim: &Value, pv: &Value) -> Option<i64> {
    let backend = bytes(pv, PV_SIZE)?;
    let filesystem = bytes(claim, CLAIM_SIZE)?;
    ((node_pending(claim) || s(claim, RESIZE_STATUS) == IN_PROGRESS)
        && backend > filesystem
        && bytes(claim, "/status/allocatedResources/storage").is_none_or(|size| size <= backend))
    .then_some(backend)
}

/// Recheck binding, node assignment and the requested size on every status
/// report. The claim resourceVersion also guards the final status write.
pub(in crate::kube::agent) fn handle(
    api: &ApiState,
    node: &str,
    namespace: &str,
    query: &str,
) -> Option<Value> {
    let request: Request<'_> = serde_json::from_str(query).ok()?;
    match handle_request(api, node, namespace, request) {
        Ok(response) => Some(response),
        Err(error) => Some(json!({"error": error.to_string()})),
    }
}

fn handle_request(
    api: &ApiState,
    node: &str,
    namespace: &str,
    request: Request<'_>,
) -> Result<Value, ApiError> {
    let absent = if request.report.is_some() {
        json!(false)
    } else {
        Value::Null
    };
    let consumer = request.consumer;
    let Some((claim, pv, exclusive)) = bound_filesystem(api, node, namespace, &consumer) else {
        return Ok(absent);
    };
    let Some(bytes) = target(&claim, &pv) else {
        return Ok(absent);
    };
    let resize = Resize {
        claim_uid: util::uid(&claim),
        pv_uid: util::uid(&pv),
        bytes,
    };
    let recovery = matches!(s(&claim, RESIZE_STATUS), PENDING | IN_PROGRESS);
    if let Some(report) = request.report {
        if report.resize != resize {
            return Ok(absent);
        }
        let mut status = claim["status"].clone();
        match report.outcome {
            Outcome::InProgress if recovery => {
                status["allocatedResourceStatuses"]["storage"] = json!(IN_PROGRESS);
            }
            Outcome::Complete => finish(&mut status, &pv),
            Outcome::Infeasible(code @ (3 | 5 | 11)) if recovery => {
                status["allocatedResourceStatuses"]["storage"] = json!("NodeResizeInfeasible");
                let mut conditions = util::conditions_of(&claim);
                conditions.retain(|c| c["type"] != "NodeResizeError");
                conditions.push(json!({
                    "type": "NodeResizeError", "status": "True",
                    "lastTransitionTime": util::rfc3339(util::now()),
                    "message": format!("CSI NodeExpandVolume returned gRPC status {code}"),
                }));
                status["conditions"] = json!(conditions);
            }
            _ => return Ok(absent),
        }
        util::write_status(api, "", "persistentvolumeclaims", &claim, status)?;
        return Ok(json!(true));
    }

    let mut secrets = BTreeMap::new();
    if let Some(reference) = pv.pointer("/spec/csi/nodeExpandSecretRef") {
        let data = super::server::secret(api, reference).ok_or_else(|| {
            ApiError::bad_request("referenced CSI node expansion secret is unavailable or invalid")
        })?;
        secrets = super::string_map(Some(&Value::Object(data)));
    }
    Ok(json!(Plan {
        resize,
        pv,
        exclusive,
        recovery,
        secrets
    }))
}

fn bound_filesystem(
    api: &ApiState,
    node: &str,
    namespace: &str,
    consumer: &Consumer<'_>,
) -> Option<(Value, Value, bool)> {
    let pod = api.get_object("", "pods", namespace, consumer.pod)?;
    if util::uid(&pod) != consumer.uid
        || s(&pod, "/spec/nodeName") != node
        || !util::is_active(&pod)
        || !csi::pod_protected(&pod)
        || !pod["spec"]["volumes"].as_array()?.iter().any(|volume| {
            s(volume, "/persistentVolumeClaim/claimName") == consumer.claim
                && volume["persistentVolumeClaim"]["readOnly"] != true
        })
    {
        return None;
    }
    let claim = api.get_object("", "persistentvolumeclaims", namespace, consumer.claim)?;
    if s(&claim, "/status/phase") != "Bound"
        || util::is_deleting(&claim)
        || s(&claim, "/spec/volumeMode") == "Block"
        || !(node_pending(&claim) || s(&claim, RESIZE_STATUS) == IN_PROGRESS)
    {
        return None;
    }
    let pv = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"))?;
    let reference = &pv["spec"]["claimRef"];
    if s(reference, "/namespace") != namespace
        || s(reference, "/name") != consumer.claim
        || s(reference, "/uid") != util::uid(&claim)
        || util::is_deleting(&pv)
        || s(&pv, "/spec/volumeMode") == "Block"
        || pv["spec"]["csi"]["readOnly"] == true
        || csi::driver(&pv).is_empty()
        // Single-node writer mounts can use a single claim-wide completion.
        || ![&claim, &pv].iter().all(|object| {
            object["spec"]["accessModes"].as_array().is_some_and(|modes| {
                !modes.is_empty()
                    && modes.iter().all(|mode| matches!(mode.as_str(), Some("ReadWriteOnce" | "ReadWriteOncePod")))
            })
        })
    {
        return None;
    }
    let exclusive = csi::read_write_once_pod(&claim) || csi::read_write_once_pod(&pv);
    if exclusive && csi::exclusive_consumer(&pv) != consumer.uid {
        return None;
    }
    Some((claim, pv, exclusive))
}

fn finish(status: &mut Value, pv: &Value) {
    status["capacity"]["storage"] = pv["spec"]["capacity"]["storage"].clone();
    if let Some(statuses) = status
        .get_mut("allocatedResourceStatuses")
        .and_then(Value::as_object_mut)
    {
        statuses.remove("storage");
        if statuses.is_empty() {
            status
                .as_object_mut()
                .unwrap()
                .remove("allocatedResourceStatuses");
        }
    }
    if let Some(conditions) = status.get_mut("conditions").and_then(Value::as_array_mut) {
        conditions.retain(|c| {
            !matches!(
                s(c, "/type"),
                FS_PENDING | "Resizing" | "ControllerResizeError" | "NodeResizeError"
            )
        });
        if conditions.is_empty() {
            status.as_object_mut().unwrap().remove("conditions");
        }
    }
}

pub(in crate::kube::agent) async fn reconcile<R: PodRuntime>(
    agent: &Agent<R>,
    pod: &Value,
    volumes: &HashMap<String, Prepared>,
) -> bool {
    let Some(csi) = &agent.csi else { return false };
    let mut attempted = HashSet::new();
    let (namespace, name) = util::ns_name(pod);
    let uid = s(pod, "/metadata/uid");
    let mut retry = false;
    for volume in pod["spec"]["volumes"].as_array().into_iter().flatten() {
        let Some(Prepared::Csi {
            path,
            read_only: false,
        }) = volumes.get(s(volume, "/name"))
        else {
            continue;
        };
        let claim = s(volume, "/persistentVolumeClaim/claimName");
        if !attempted.insert(claim) {
            continue;
        }
        let consumer = Consumer {
            pod: &name,
            uid,
            claim,
        };
        if let Err(error) = csi.expand(agent, &namespace, consumer, path).await {
            retry = true;
            agent
                .pod_event(
                    &namespace,
                    &name,
                    uid,
                    "Warning",
                    "FileSystemResizeFailed",
                    format!("PVC {claim}: {error}"),
                )
                .await;
        }
    }
    retry
}

impl NodeVolumes {
    async fn expand<R: PodRuntime>(
        &self,
        agent: &Agent<R>,
        namespace: &str,
        consumer: Consumer<'_>,
        path: &Path,
    ) -> Result<()> {
        if !self
            .enabled_by_server
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
        let link = agent.link().context("not connected to the API server")?;
        let mut request = Request {
            consumer,
            report: None,
        };
        let query = serde_json::to_string(&request)?;
        let Some(response) = link.get(RESOURCE, namespace, &query).await? else {
            // An older API server has no expansion endpoint.
            return Ok(());
        };
        check_response(&response)?;
        let Some(plan) = serde_json::from_value::<Option<Plan>>(response)? else {
            return Ok(());
        };
        let driver_name = csi::driver(&plan.pv);
        ensure!(
            path.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                == Some(s(&plan.pv, "/metadata/name")),
            "CSI claim no longer refers to the published volume"
        );
        let driver = self
            .drivers
            .read()
            .await
            .get(driver_name)
            .cloned()
            .context("CSI driver is not registered on this node")?;
        ensure!(
            driver.expand,
            "CSI driver does not advertise node expansion"
        );
        let operation = self.operations.lock().await;
        let mount = self
            .load()?
            .into_iter()
            .find(|m| {
                m.pod == request.consumer.uid
                    && Path::new(&m.target) == path
                    && !m.unpublished
                    && m.driver == driver_name
                    && m.id == s(&plan.pv, "/spec/csi/volumeHandle")
            })
            .context("CSI publish record for expansion is unavailable")?;
        ensure!(
            mounted(path)?,
            "CSI filesystem for expansion is not mounted"
        );
        let expand = wire::Expand {
            id: mount.id,
            path: path_str(path)?.into(),
            capacity: Some(wire::CapacityRange {
                required_bytes: plan.resize.bytes,
            }),
            staging: mount.staging,
            capability: Some(driver.volume_capability(&plan.pv, plan.exclusive)),
            secrets: plan.secrets,
        };
        request.report = Some(Report {
            resize: plan.resize,
            outcome: Outcome::InProgress,
        });
        if plan.recovery && !report(&link, namespace, &request).await? {
            return Ok(());
        }

        let result = expand_volume(&driver, expand).await;
        drop(operation);
        let outcome = match result {
            Ok(()) => Outcome::Complete,
            Err(error) => {
                if let Some(status) = error.downcast_ref::<GrpcStatus>()
                    && matches!(status.code, 3 | 5 | 11)
                    && plan.recovery
                {
                    Outcome::Infeasible(status.code)
                } else {
                    return Err(error);
                }
            }
        };
        request.report.as_mut().unwrap().outcome = outcome;
        if report(&link, namespace, &request).await? {
            let (event_type, reason, message) = match outcome {
                Outcome::Complete => (
                    "Normal",
                    "FileSystemResizeSuccessful",
                    format!("Expanded the filesystem for PVC {}", request.consumer.claim),
                ),
                Outcome::Infeasible(code) => (
                    "Warning",
                    "FileSystemResizeFailed",
                    format!(
                        "PVC {}: CSI node expansion returned gRPC status {code}",
                        request.consumer.claim
                    ),
                ),
                Outcome::InProgress => unreachable!(),
            };
            agent
                .pod_event(
                    namespace,
                    request.consumer.pod,
                    request.consumer.uid,
                    event_type,
                    reason,
                    message,
                )
                .await;
        }
        Ok(())
    }
}

async fn report(link: &super::super::Link, namespace: &str, request: &Request<'_>) -> Result<bool> {
    let response = link
        .get(RESOURCE, namespace, &serde_json::to_string(request)?)
        .await?;
    let response = response.context("CSI expansion status endpoint is unavailable")?;
    check_response(&response)?;
    Ok(response == true)
}

fn check_response(response: &Value) -> Result<()> {
    if let Some(error) = response["error"].as_str() {
        anyhow::bail!("{error}");
    }
    Ok(())
}

async fn expand_volume(driver: &super::Driver, request: wire::Expand) -> Result<()> {
    use prost::Message;
    let wanted = request.capacity.as_ref().unwrap().required_bytes;
    let data = driver
        .client
        .unary(
            "/csi.v1.Node/NodeExpandVolume",
            request.encode_to_vec(),
            TIMEOUT,
        )
        .await
        .map_err(|error| {
            // The response text may contain secrets or mount options.
            if let Some(status) = error.downcast_ref::<GrpcStatus>() {
                GrpcStatus {
                    code: status.code,
                    message: "CSI NodeExpandVolume failed".into(),
                }
                .into()
            } else {
                anyhow::anyhow!("CSI NodeExpandVolume did not answer")
            }
        })?;
    let response = wire::Expanded::decode(data)?;
    ensure!(
        response.capacity_bytes == 0 || response.capacity_bytes >= wanted,
        "CSI driver reported a smaller capacity than requested"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(api: &ApiState) -> Value {
        api.get_object("", "persistentvolumeclaims", "default", "data")
            .unwrap()
    }

    fn disk(api: &ApiState) -> Value {
        api.get_object("", "persistentvolumes", "", "disk").unwrap()
    }

    fn setup() -> Result<(ApiState, Value)> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let claim = api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "data"},
                "spec": {
                    "storageClassName": "", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "64Mi"}},
                },
            }),
        )?;
        let pv = api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": "disk"},
                "spec": {
                    "capacity": {"storage": "64Mi"}, "accessModes": ["ReadWriteOnce"],
                    "csi": {"driver": "test.csi", "volumeHandle": "disk-id"},
                },
            }),
        )?;
        csi::bind(&api, &claim, pv)?;
        let pod = api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "writer", "finalizers": [csi::POD_PROTECTION]},
                "spec": {
                    "nodeName": "node-a",
                    "containers": [{"name": "writer", "image": "busybox"}],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}],
                },
            }),
        )?;
        Ok((api, pod))
    }

    #[test]
    fn csi_expand_binds_once_and_records_only_confirmed_capacity() -> Result<()> {
        let (api, pod) = setup()?;
        let uid = util::uid(&pod);
        let consume = |outcome| Request {
            consumer: Consumer {
                pod: "writer",
                uid: &uid,
                claim: "data",
            },
            report: outcome,
        };
        let request = |node, outcome| {
            let query = serde_json::to_string(&consume(outcome)).unwrap();
            handle(&api, node, "default", &query).unwrap()
        };
        let mark = |resize, outcome| Some(Report { resize, outcome });
        let mut pv = disk(&api);
        pv["spec"]["capacity"]["storage"] = json!("128Mi");
        api.update_object("", "persistentvolumes", pv)?;
        let mut pvc = claim(&api);
        pvc["spec"]["resources"]["requests"]["storage"] = json!("128Mi");
        api.update_object("", "persistentvolumeclaims", pvc)?;

        assert!(request("node-a", None).is_null());
        let mut pvc = claim(&api);
        pvc["status"]["allocatedResourceStatuses"] =
            json!({"storage": "ControllerResizeInProgress"});
        api.update_status("", "persistentvolumeclaims", pvc)?;
        assert!(request("node-a", None).is_null());
        let mut pvc = claim(&api);
        pvc["status"]["allocatedResources"] = json!({"storage": "128Mi"});
        pvc["status"]["allocatedResourceStatuses"] =
            json!({"storage": PENDING, "example.com/other": "kept"});
        pvc["status"]["conditions"] = json!([
            {"type": FS_PENDING, "status": "True"},
            {"type": "Unrelated", "status": "True"},
        ]);
        api.update_status("", "persistentvolumeclaims", pvc)?;

        csi::reconcile_claim(&api, "default", "data")?;
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "64Mi");
        assert_eq!(s(&claim(&api), RESIZE_STATUS), PENDING);
        assert!(request("node-b", None).is_null());
        let resize = || {
            serde_json::from_value::<Plan>(request("node-a", None))
                .unwrap()
                .resize
        };
        assert_eq!(resize().bytes, 128 * 1024 * 1024);
        assert_eq!(request("node-a", mark(resize(), Outcome::InProgress)), true);
        // Interrupted before completion. The replacement connection gets
        // the same plan and the PVC still reports the old filesystem size.
        assert_eq!(s(&claim(&api), RESIZE_STATUS), IN_PROGRESS);
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "64Mi");
        let mut stale = resize();
        stale.pv_uid = "previous-pv".into();
        assert_eq!(request("node-a", mark(stale, Outcome::Complete)), false);
        assert_eq!(request("node-b", mark(resize(), Outcome::Complete)), false);
        let done = resize();
        assert_eq!(request("node-a", mark(resize(), Outcome::Complete)), true);
        assert_eq!(request("node-a", mark(done, Outcome::Complete)), false);
        let status = claim(&api)["status"].clone();
        assert_eq!(status["capacity"]["storage"], "128Mi");
        assert_eq!(status["allocatedResources"]["storage"], "128Mi");
        assert_eq!(
            status["allocatedResourceStatuses"],
            json!({"example.com/other": "kept"})
        );
        assert_eq!(
            status["conditions"],
            json!([{"type": "Unrelated", "status": "True"}])
        );
        Ok(())
    }

    #[test]
    fn csi_expand_legacy_and_recovery_targets() {
        let mut pv = json!({"spec": {"capacity": {"storage": "128Mi"}}});
        let mut claim = json!({"status": {
            "capacity": {"storage": "64Mi"},
            "conditions": [{"type": FS_PENDING, "status": "True"}],
        }});
        assert_eq!(target(&claim, &pv), Some(128 * 1024 * 1024));
        claim["status"]["allocatedResourceStatuses"]["storage"] = json!("NodeResizeInfeasible");
        assert_eq!(target(&claim, &pv), None);
        claim["status"]["allocatedResourceStatuses"]["storage"] = json!(IN_PROGRESS);
        claim["status"]["allocatedResources"]["storage"] = json!("256Mi");
        assert_eq!(target(&claim, &pv), None);
        pv["spec"]["capacity"]["storage"] = json!("256Mi");
        assert_eq!(target(&claim, &pv), Some(256 * 1024 * 1024));
        claim["status"]["capacity"]["storage"] = json!("0.25Gi");
        assert_eq!(target(&claim, &pv), None);
    }
}
