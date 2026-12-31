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
use super::{NodeVolumes, TIMEOUT, path_str, s, wire};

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Resize {
    claim_uid: String,
    pv_uid: String,
    bytes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    capacity: Option<Value>,
}

impl Resize {
    fn matches(&self, expected: &Self) -> bool {
        if self.claim_uid != expected.claim_uid || self.pv_uid != expected.pv_uid || self.bytes != expected.bytes {
            return false;
        }
        let Some(target) = &expected.capacity else { return false };
        // Older workers send whole bytes only. Accept them for an exact
        // byte count, since rounding can hide a change to the allocation.
        let legacy_count = json!(self.bytes);
        quantity::cmp_exact(self.capacity.as_ref().unwrap_or(&legacy_count), target)
            == Some(std::cmp::Ordering::Equal)
    }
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
    Failed(u32),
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

const ALLOCATED: &str = "/status/allocatedResources/storage";
/// gRPC `FAILED_PRECONDITION`. The volume is mounted, so kubelet stops
/// retrying this mount and lets the pod keep running.
const FAILED_PRECONDITION: u32 = 9;

struct Goal {
    bytes: i64,
    capacity: Value,
}

pub(in crate::kube::agent) fn node_resize_requested(claim: &Value) -> bool {
    match s(claim, RESIZE_STATUS) {
        PENDING | IN_PROGRESS => true,
        "" if claim.pointer(RESIZE_STATUS).is_none() && claim["status"]["allocatedResources"].is_null() => {
            util::condition(claim, FS_PENDING).is_some_and(|c| c["status"] == "True")
        }
        _ => false,
    }
}

/// Recovery follows `allocatedResources.storage`, including when that
/// allocation changes and the PV capacity does not. An older resizer that
/// only sets `FileSystemResizePending` still targets the PV.
fn target(claim: &Value, pv: &Value) -> Option<Goal> {
    use std::cmp::Ordering;

    let backend = pv.pointer(PV_SIZE)?;
    let filesystem = claim.pointer(CLAIM_SIZE)?;
    let capacity = if matches!(s(claim, RESIZE_STATUS), PENDING | IN_PROGRESS) {
        claim.pointer(ALLOCATED)?
    } else if node_resize_requested(claim) {
        backend
    } else {
        return None;
    };
    if quantity::cmp_exact(filesystem, capacity)? != Ordering::Less
        || quantity::cmp_exact(capacity, backend)? == Ordering::Greater
    {
        return None;
    }
    Some(Goal {
        bytes: quantity::positive_units(capacity)?,
        capacity: capacity.clone(),
    })
}

enum NodeExpandFailure {
    InUse,
    Infeasible(u32),
    Final(u32),
    Retry,
}

fn classify_node_expand(code: u32, recovery: bool) -> NodeExpandFailure {
    match code {
        FAILED_PRECONDITION => NodeExpandFailure::InUse,
        3 | 5 | 11 if recovery => NodeExpandFailure::Infeasible(code),
        // CSI final errors rule out a still-running operation. Cancellation,
        // timeout, resource exhaustion, abort and unavailability do not.
        2 | 6 | 7 | 12 | 13 | 15 | 16 if recovery => NodeExpandFailure::Final(code),
        _ => NodeExpandFailure::Retry,
    }
}

pub(in crate::kube::agent) fn is_report(query: &str) -> bool {
    serde_json::from_str::<Request<'_>>(query).is_ok_and(|request| request.report.is_some())
}

/// Recheck binding, node assignment and the requested size on every status
/// report. The claim resourceVersion also guards the final status write.
pub(in crate::kube::agent) fn handle(
    api: &ApiState,
    node: &str,
    namespace: &str,
    query: &str,
    fence: &crate::kube::store::CommitFence,
) -> Option<Value> {
    let request: Request<'_> = serde_json::from_str(query).ok()?;
    match handle_request(api, node, namespace, request, fence) {
        Ok(response) => Some(response),
        Err(error) => Some(json!({"error": error.to_string()})),
    }
}

fn handle_request(
    api: &ApiState,
    node: &str,
    namespace: &str,
    request: Request<'_>,
    fence: &crate::kube::store::CommitFence,
) -> Result<Value, ApiError> {
    let absent = if request.report.is_some() {
        json!(false)
    } else {
        Value::Null
    };
    let consumer = request.consumer;
    let Some((claim, pv, pod, exclusive)) = bound_filesystem(api, node, namespace, &consumer) else {
        return Ok(absent);
    };
    let Some(goal) = target(&claim, &pv) else {
        return Ok(absent);
    };
    let resize = Resize {
        claim_uid: util::uid(&claim),
        pv_uid: util::uid(&pv),
        bytes: goal.bytes,
        capacity: Some(goal.capacity.clone()),
    };
    let recovery = matches!(s(&claim, RESIZE_STATUS), PENDING | IN_PROGRESS);
    if let Some(report) = request.report {
        if !report.resize.matches(&resize) {
            return Ok(absent);
        }
        let mut status = claim["status"].clone();
        match report.outcome {
            Outcome::InProgress if recovery => {
                status["allocatedResourceStatuses"]["storage"] = json!(IN_PROGRESS);
            }
            Outcome::Complete => finish(&mut status, &goal.capacity),
            Outcome::Infeasible(code) | Outcome::Failed(code) if recovery => {
                let previous_error = util::condition_true(&claim, "NodeResizeError");
                let infeasible = match (report.outcome, classify_node_expand(code, recovery)) {
                    (Outcome::Infeasible(_), NodeExpandFailure::Infeasible(_)) => true,
                    (Outcome::Failed(_), NodeExpandFailure::Final(_)) if s(&claim, RESIZE_STATUS) == IN_PROGRESS => {
                        // A final error alone doesn't make this size infeasible.
                        // If the request changed and the old target failed again,
                        // let the resizer decide whether it can lower the allocation.
                        previous_error && claim.pointer("/spec/resources/requests/storage")
                            .and_then(|size| quantity::cmp_exact(size, &goal.capacity))
                            .is_some_and(|order| !order.is_eq())
                    }
                    _ => return Ok(absent),
                };
                if infeasible {
                    status["allocatedResourceStatuses"]["storage"] = json!("NodeResizeInfeasible");
                } else if previous_error {
                    return Ok(json!(true));
                }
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
        use crate::kube::store::{ObjectKey, RevisionGuard, resource_version};
        let Some(pod_revision) = resource_version(&pod) else { return Ok(absent) };
        let Some(pv_revision) = resource_version(&pv) else { return Ok(absent) };
        let mut updated = claim;
        updated["status"] = status;
        let mut fence = fence.clone();
        fence.guards.extend([
            RevisionGuard { key: ObjectKey::new("", "pods", namespace, consumer.pod), rv: pod_revision },
            RevisionGuard { key: ObjectKey::new("", "persistentvolumes", "", &util::name(&pv)), rv: pv_revision },
        ]);
        return match api.update_status_guarded("", "persistentvolumeclaims", updated, fence) {
            Ok(_) => Ok(json!(true)),
            Err(error) if error.is_conflict() => Ok(absent),
            Err(error) => Err(error),
        };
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
) -> Option<(Value, Value, Value, bool)> {
    let pod = api.get_object("", "pods", namespace, consumer.pod)?;
    if util::uid(&pod) != consumer.uid
        || s(&pod, "/spec/nodeName") != node
        || !util::is_active(&pod)
        || !csi::pod_protected(&pod)
        || !pod["spec"]["volumes"].as_array()?.iter().any(|volume| {
            csi::claim_name(&pod, volume).as_deref() == Some(consumer.claim)
                && volume["persistentVolumeClaim"]["readOnly"] != true
        })
    {
        return None;
    }
    let claim = api.get_object("", "persistentvolumeclaims", namespace, consumer.claim)?;
    if !crate::kube::controllers::ephemeral_volume::allows(&pod, &claim)
        || s(&claim, "/status/phase") != "Bound"
        || util::is_deleting(&claim)
        || !node_resize_requested(&claim)
    {
        return None;
    }
    let pv = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"))?;
    if !util::claim_bound_to_volume(&claim, &pv)
        || !csi::publication_authorizes(&pv, &pod, &claim, node)
        || util::is_deleting(&pv)
        || csi::driver(&pv).is_empty()
        // Single-node writer mounts can use a single claim-wide completion.
        || !csi::supports_node_expansion(&claim)
        || !csi::supports_node_expansion(&pv)
    {
        return None;
    }
    let exclusive = csi::read_write_once_pod(&claim) || csi::read_write_once_pod(&pv);
    if exclusive && csi::exclusive_consumer(&pv) != consumer.uid {
        return None;
    }
    Some((claim, pv, pod, exclusive))
}

pub(in crate::kube::agent) fn finish(status: &mut Value, capacity: &Value) {
    // The external resizer owns allocatedResources. The confirmed filesystem
    // size is the allocation the node actually expanded, not a larger PV.
    status["capacity"]["storage"] = capacity.clone();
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
            ..
        }) = volumes.get(s(volume, "/name"))
        else {
            continue;
        };
        let Some(claim) = csi::claim_name(pod, volume) else { continue };
        if !attempted.insert(claim.clone()) {
            continue;
        }
        let consumer = Consumer {
            pod: &name,
            uid,
            claim: &claim,
        };
        match csi.expand(agent, &namespace, consumer, path).await {
            Ok(Attempt::Settled) => {}
            Ok(Attempt::Refresh) => retry = true,
            Err(error) => {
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
    }
    retry
}

enum Attempt {
    Settled,
    Refresh,
}

impl NodeVolumes {
    pub(super) fn expansion_suppressed(&self, mount: &super::Mount) -> bool {
        self.expansion_blocked.lock().unwrap().get(&mount.driver).is_some_and(|ids| ids.contains(&mount.id))
    }

    pub(super) fn block_expansion(&self, mount: &super::Mount) {
        self.expansion_blocked.lock().unwrap().entry(mount.driver.clone()).or_default().insert(mount.id.clone());
    }

    pub(super) fn clear_expansion_block(&self, mount: &super::Mount, journal: &[super::Mount]) {
        if journal.iter().any(|entry| !entry.unpublished && entry.driver == mount.driver && entry.id == mount.id) {
            return;
        }
        let mut blocked = self.expansion_blocked.lock().unwrap();
        if let Some(ids) = blocked.get_mut(&mount.driver) {
            ids.remove(&mount.id);
            if ids.is_empty() {
                blocked.remove(&mount.driver);
            }
        }
    }

    pub(super) fn expansion_mount(&self, uid: &str, pv: &Value, path: &Path) -> Result<super::Mount> {
        let driver = csi::driver(pv);
        let handle = s(pv, "/spec/csi/volumeHandle");
        let pv_uid = s(pv, "/metadata/uid");
        let targets = self.persistent_targets(uid, s(pv, "/metadata/name"), Some(pv_uid), driver, handle, false);
        ensure!(
            targets.iter().any(|target| target == path),
            "CSI claim no longer refers to the published volume"
        );
        self.load()?
            .into_iter()
            .find(|mount| {
                mount.pod == uid
                    && Path::new(&mount.target) == path
                    && !mount.unpublished
                    && !mount.inline
                    && mount.block_pv.is_none()
                    && mount.driver == driver
                    && mount.id == handle
                    && mount.pv_uid.as_deref() == Some(pv_uid)
            })
            .context("CSI publish record for expansion is unavailable")
    }

    async fn expand<R: PodRuntime>(
        &self,
        agent: &Agent<R>,
        namespace: &str,
        consumer: Consumer<'_>,
        path: &Path,
    ) -> Result<Attempt> {
        if !self
            .enabled_by_server
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(Attempt::Settled);
        }
        let link = agent.link().context("not connected to the API server")?;
        // Serialize plan lookup, RPC, and acknowledgement across shared
        // publications so a later worker reads the current size.
        let operation = self.operations.lock().await;
        let mut request = Request {
            consumer,
            report: None,
        };
        let query = serde_json::to_string(&request)?;
        let Some(response) = link.get(RESOURCE, namespace, &query).await? else {
            // An older API server has no expansion endpoint.
            return Ok(Attempt::Settled);
        };
        check_response(&response)?;
        let Some(plan) = serde_json::from_value::<Option<Plan>>(response)? else {
            return Ok(Attempt::Settled);
        };
        let mount = self.expansion_mount(request.consumer.uid, &plan.pv, path)?;
        let driver = self
            .drivers
            .read()
            .await
            .get(&mount.driver)
            .cloned()
            .context("CSI driver is not registered on this node")?;
        ensure!(
            driver.expand,
            "CSI driver does not advertise node expansion"
        );
        if self.expansion_suppressed(&mount) {
            return Ok(Attempt::Settled);
        }
        let expand = wire::Expand {
            id: mount.id.clone(),
            path: path_str(path)?.into(),
            capacity: Some(wire::CapacityRange {
                required_bytes: plan.resize.bytes,
            }),
            staging: mount.staging.clone(),
            capability: Some(driver.volume_capability(&plan.pv, plan.exclusive)),
            secrets: plan.secrets,
        };
        request.report = Some(Report {
            resize: plan.resize,
            outcome: Outcome::InProgress,
        });
        if plan.recovery && !report(&link, namespace, &request).await? {
            return Ok(Attempt::Refresh);
        }

        #[cfg(target_os = "linux")]
        super::subpath::ensure_published(path).context("CSI filesystem for expansion is not mounted")?;
        let result = expand_volume(&driver, expand).await;
        let outcome = match result {
            Ok(()) => Outcome::Complete,
            Err(error) => {
                let Some(status) = error.downcast_ref::<GrpcStatus>() else {
                    return Err(error);
                };
                match classify_node_expand(status.code, plan.recovery) {
                    NodeExpandFailure::InUse => {
                        self.block_expansion(&mount);
                        drop(operation);
                        agent
                            .pod_event(
                                namespace,
                                request.consumer.pod,
                                request.consumer.uid,
                                "Warning",
                                "FileSystemResizeFailed",
                                format!(
                                    "PVC {}: CSI node expansion failed precondition for this attached volume",
                                    request.consumer.claim
                                ),
                            )
                            .await;
                        return Ok(Attempt::Settled);
                    }
                    NodeExpandFailure::Infeasible(code) => Outcome::Infeasible(code),
                    NodeExpandFailure::Final(code) => Outcome::Failed(code),
                    NodeExpandFailure::Retry => return Err(error),
                }
            }
        };
        request.report.as_mut().unwrap().outcome = outcome;
        let accepted = report(&link, namespace, &request).await?;
        drop(operation);
        if accepted {
            let (event_type, reason, message) = match outcome {
                Outcome::Complete => (
                    "Normal",
                    "FileSystemResizeSuccessful",
                    format!("Expanded the filesystem for PVC {}", request.consumer.claim),
                ),
                Outcome::Infeasible(code) | Outcome::Failed(code) => (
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
            Ok(if matches!(outcome, Outcome::Failed(_)) { Attempt::Refresh } else { Attempt::Settled })
        } else {
            Ok(Attempt::Refresh)
        }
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
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        api.create_object(
            csi::GROUP, "storageclasses", None,
            json!({
                "metadata": {"name": "expandable"},
                "provisioner": "test.csi", "allowVolumeExpansion": true,
            }),
        )?;
        let claim = api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "data"},
                "spec": {
                    "storageClassName": "expandable", "accessModes": ["ReadWriteOnce"],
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
                    "capacity": {"storage": "64Mi"}, "accessModes": ["ReadWriteOnce"], "storageClassName": "expandable",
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
        csi::reconcile_volume(&api, "disk")?;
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
            handle(&api, node, "default", &query, &Default::default()).unwrap()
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

        csi::reconcile_claim(&api, "default", "data", true)?;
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
    fn csi_expand_replacement_resumes_without_accepting_the_old_pods_report() -> Result<()> {
        let (api, pod) = setup()?;
        let request = |pod: &Value, report| {
            let uid = util::uid(pod);
            let query = serde_json::to_string(&Request {
                consumer: Consumer {
                    pod: "writer",
                    uid: &uid,
                    claim: "data",
                },
                report,
            })
            .unwrap();
            handle(&api, "node-a", "default", &query, &Default::default()).unwrap()
        };
        let mut pvc = claim(&api);
        pvc["spec"]["resources"]["requests"]["storage"] = json!("128Mi");
        api.update_object("", "persistentvolumeclaims", pvc)?;
        let mut pv = disk(&api);
        pv["spec"]["capacity"]["storage"] = json!("128Mi");
        api.update_object("", "persistentvolumes", pv)?;
        let mut pvc = claim(&api);
        pvc["status"]["allocatedResources"] = json!({"storage": "128Mi"});
        pvc["status"]["allocatedResourceStatuses"] = json!({"storage": PENDING});
        api.update_status("", "persistentvolumeclaims", pvc)?;
        let plan: Plan = serde_json::from_value(request(&pod, None))?;
        let report = |outcome| {
            Some(Report {
                resize: plan.resize.clone(),
                outcome,
            })
        };
        assert_eq!(request(&pod, report(Outcome::InProgress)), true);

        // Replace the writer on the same node with the same name and claim.
        // Only the Pod UID distinguishes a delayed completion from a new one.
        api.delete_named("", "pods", "default", "writer")?;
        api.finish_pod_deletion("node-a", "default", "writer", &util::uid(&pod), true, false);
        let replacement = api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "writer"}, "spec": pod["spec"]
            }),
        )?;
        assert_ne!(util::uid(&pod), util::uid(&replacement));
        csi::reconcile_volume(&api, "disk")?;
        let resumed: Plan = serde_json::from_value(request(&replacement, None))?;
        assert_eq!(resumed.resize, plan.resize);
        assert_eq!(request(&pod, report(Outcome::Complete)), false);
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "64Mi");
        assert_eq!(s(&claim(&api), RESIZE_STATUS), IN_PROGRESS);
        assert_eq!(request(&replacement, report(Outcome::Complete)), true);
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "128Mi");
        assert!(claim(&api).pointer(RESIZE_STATUS).is_none());
        Ok(())
    }

    #[test]
    fn csi_expand_final_error_hands_a_changed_request_back_to_the_resizer() -> Result<()> {
        let (api, pod) = setup()?;
        let uid = util::uid(&pod);
        let request = |report| {
            let query = json!({
                "consumer": {"pod": "writer", "uid": uid, "claim": "data"},
                "report": report,
            });
            handle(&api, "node-a", "default", &query.to_string(), &Default::default())
        };
        let mut pvc = claim(&api);
        pvc["spec"]["resources"]["requests"]["storage"] = json!("9Gi");
        api.update_object("", "persistentvolumeclaims", pvc)?;
        let mut pv = disk(&api);
        pv["spec"]["capacity"]["storage"] = json!("9Gi");
        api.update_object("", "persistentvolumes", pv)?;
        let mut pvc = claim(&api);
        pvc["status"]["allocatedResources"] = json!({"storage": "9Gi"});
        pvc["status"]["allocatedResourceStatuses"] = json!({"storage": IN_PROGRESS});
        api.update_status("", "persistentvolumeclaims", pvc)?;
        let plan = request(Value::Null).unwrap();
        let failed = |code| request(json!({"resize": plan["resize"], "outcome": {"failed": code}}));
        assert_eq!(failed(7), Some(json!(true)));
        assert!(util::condition_true(&claim(&api), "NodeResizeError"));
        assert_eq!(failed(7), Some(json!(true)));
        assert_eq!(s(&claim(&api), RESIZE_STATUS), IN_PROGRESS);

        let mut pvc = claim(&api);
        pvc["spec"]["resources"]["requests"]["storage"] = json!("5Gi");
        api.update_object("", "persistentvolumeclaims", pvc)?;
        assert_eq!(failed(14), Some(json!(false)));
        assert_eq!(s(&claim(&api), RESIZE_STATUS), IN_PROGRESS);
        assert_eq!(failed(7), Some(json!(true)));
        let mut pvc = claim(&api);
        assert_eq!(s(&pvc, RESIZE_STATUS), "NodeResizeInfeasible");
        assert_eq!(s(&pvc, ALLOCATED), "9Gi");
        assert_eq!(s(&pvc, CLAIM_SIZE), "64Mi");
        assert_eq!(request(Value::Null), Some(Value::Null));

        // Only the external resizer can authorize a smaller target.
        pvc["status"]["allocatedResources"]["storage"] = json!("5Gi");
        pvc["status"]["allocatedResourceStatuses"]["storage"] = json!(PENDING);
        api.update_status("", "persistentvolumeclaims", pvc)?;
        assert_eq!(failed(7), Some(json!(false)));
        let next = request(Value::Null).unwrap();
        assert_eq!(next["resize"]["capacity"], "5Gi");
        assert_eq!(request(json!({"resize": next["resize"], "outcome": "complete"})), Some(json!(true)));
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "5Gi");
        assert!(!util::condition_true(&claim(&api), "NodeResizeError"));
        Ok(())
    }

    #[test]
    fn csi_expand_legacy_and_recovery_targets() {
        let mut pv = json!({"spec": {"capacity": {"storage": "128Mi"}}});
        let mut claim = json!({"status": {
            "capacity": {"storage": "64Mi"},
            "conditions": [{"type": FS_PENDING, "status": "True"}],
        }});
        assert_eq!(target(&claim, &pv).map(|goal| goal.bytes), Some(128 * 1024 * 1024));
        claim["status"]["allocatedResourceStatuses"] = json!({"storage": ""});
        assert!(target(&claim, &pv).is_none());
        claim["status"].as_object_mut().unwrap().remove("allocatedResourceStatuses");
        claim["status"]["allocatedResources"] = json!({"storage": "96Mi"});
        assert!(!node_resize_requested(&claim));
        assert!(target(&claim, &pv).is_none());
        claim["status"]["allocatedResourceStatuses"]["storage"] = json!("NodeResizeInfeasible");
        assert_eq!(target(&claim, &pv).map(|goal| goal.bytes), None);
        claim["status"]["allocatedResourceStatuses"]["storage"] = json!(IN_PROGRESS);
        claim["status"]["allocatedResources"]["storage"] = json!("256Mi");
        assert_eq!(target(&claim, &pv).map(|goal| goal.bytes), None);
        pv["spec"]["capacity"]["storage"] = json!("256Mi");
        assert_eq!(target(&claim, &pv).map(|goal| goal.bytes), Some(256 * 1024 * 1024));
        claim["status"]["capacity"]["storage"] = json!("0.25Gi");
        assert_eq!(target(&claim, &pv).map(|goal| goal.bytes), None);
    }

    #[test]
    fn csi_expand_pins_recovery_to_allocated_size() -> Result<()> {
        let (api, pod) = setup()?;
        let uid = util::uid(&pod);
        let request = |outcome: Option<Report>| {
            let query = serde_json::to_string(&Request {
                consumer: Consumer { pod: "writer", uid: &uid, claim: "data" },
                report: outcome,
            }).unwrap();
            handle(&api, "node-a", "default", &query, &Default::default()).unwrap()
        };
        let mut pv = disk(&api);
        pv["spec"]["capacity"]["storage"] = json!("256Mi");
        api.update_object("", "persistentvolumes", pv)?;
        let mut pvc = claim(&api);
        pvc["status"]["allocatedResources"] = json!({"storage": "128Mi"});
        pvc["status"]["allocatedResourceStatuses"] = json!({"storage": PENDING});
        pvc["status"]["conditions"] = json!([{"type": FS_PENDING, "status": "True"}]);
        api.update_status("", "persistentvolumeclaims", pvc)?;

        let plan = serde_json::from_value::<Plan>(request(None)).unwrap();
        assert_eq!(plan.resize.bytes, 128 * 1024 * 1024);
        let stale_pv = Resize { bytes: 256 * 1024 * 1024, ..plan.resize.clone() };
        assert_eq!(request(Some(Report { resize: stale_pv, outcome: Outcome::Complete })), false);
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "64Mi");

        assert_eq!(request(Some(Report { resize: plan.resize.clone(), outcome: Outcome::InProgress })), true);
        let mut pvc = claim(&api);
        assert_eq!(s(&pvc, RESIZE_STATUS), IN_PROGRESS);
        pvc["status"]["allocatedResources"]["storage"] = json!("192Mi");
        assert!(node_resize_requested(&pvc));
        api.update_status("", "persistentvolumeclaims", pvc)?;
        assert_eq!(request(Some(Report { resize: plan.resize.clone(), outcome: Outcome::Complete })), false);
        assert_eq!(s(&claim(&api), CLAIM_SIZE), "64Mi");
        let resized = serde_json::from_value::<Plan>(request(None)).unwrap().resize;
        assert_eq!(resized.bytes, 192 * 1024 * 1024);
        assert_eq!(request(Some(Report { resize: resized, outcome: Outcome::Complete })), true);
        let status = claim(&api)["status"].clone();
        assert_eq!(status["capacity"]["storage"], "192Mi");
        assert_eq!(status["allocatedResources"]["storage"], "192Mi");
        assert!(status.get("allocatedResourceStatuses").is_none());
        Ok(())
    }

    #[test]
    fn csi_expand_rejects_a_stale_quantity_that_rounds_to_the_same_size() {
        let old = Resize {
            claim_uid: "claim".into(), pv_uid: "pv".into(),
            bytes: 2, capacity: Some(json!("1.2")),
        };
        let new = Resize { capacity: Some(json!("1.3")), ..old.clone() };
        assert!(!old.matches(&new));
        assert!(new.matches(&new));
        let legacy = Resize { capacity: None, ..old };
        assert!(!legacy.matches(&new));
        assert!(legacy.matches(&Resize { capacity: Some(json!("2.0")), ..legacy.clone() }));
    }

    #[test]
    fn csi_expand_status_conflict_requests_a_quiet_plan_refresh() -> Result<()> {
        use crate::kube::store::{Mutation, Replicator, StoreError};

        struct StatusConflict;
        impl Replicator for StatusConflict {
            fn replicate(&self, update: Mutation) -> Result<Value, StoreError> {
                assert_eq!(update.key.resource, "persistentvolumeclaims");
                assert!(update.expected_rv.is_some());
                Err(StoreError::Conflict)
            }
        }

        let (api, pod) = setup()?;
        let consumer = || Consumer { pod: "writer", uid: pod["metadata"]["uid"].as_str().unwrap(), claim: "data" };
        let query = |report| serde_json::to_string(&Request { consumer: consumer(), report }).unwrap();
        let mut pv = disk(&api);
        pv["spec"]["capacity"]["storage"] = json!("128Mi");
        api.update_object("", "persistentvolumes", pv)?;
        let mut pvc = claim(&api);
        pvc["status"]["allocatedResources"] = json!({"storage": "128Mi"});
        pvc["status"]["allocatedResourceStatuses"] = json!({"storage": IN_PROGRESS});
        api.update_status("", "persistentvolumeclaims", pvc)?;
        let plan: Plan = serde_json::from_value(handle(&api, "node-a", "default", &query(None), &Default::default()).unwrap())?;
        api.store().set_replicator(std::sync::Arc::new(StatusConflict));
        let report = query(Some(Report { resize: plan.resize, outcome: Outcome::Complete }));
        assert_eq!(handle(&api, "node-a", "default", &report, &Default::default()), Some(json!(false)));
        Ok(())
    }

    #[test]
    fn failed_precondition_suppresses_all_publications_until_the_last_unpublish() {
        assert!(matches!(classify_node_expand(FAILED_PRECONDITION, true), NodeExpandFailure::InUse));
        assert!(matches!(classify_node_expand(FAILED_PRECONDITION, false), NodeExpandFailure::InUse));
        assert!(matches!(classify_node_expand(3, true), NodeExpandFailure::Infeasible(3)));
        assert!(matches!(classify_node_expand(3, false), NodeExpandFailure::Retry));
        assert!(matches!(classify_node_expand(7, true), NodeExpandFailure::Final(7)));
        assert!(matches!(classify_node_expand(7, false), NodeExpandFailure::Retry));
        for code in [1, 4, 8, 10, 14] {
            assert!(matches!(classify_node_expand(code, true), NodeExpandFailure::Retry));
        }

        let dir = tempfile::tempdir().unwrap();
        let volumes = NodeVolumes::new(dir.path());
        let mount = super::super::Mount {
            pod: "pod".into(),
            driver: "test.csi".into(),
            id: "disk-id".into(),
            staging: String::new(),
            target: "/var/lib/kubelet/pods/pod/volumes/kubernetes.io~csi/disk/mount".into(),
            unpublished: false,
            block_pv: None,
            pv_uid: Some("pv-uid".into()),
            deferred_pv: None,
            mount_label: None,
            mount_capable: false,
            warning_label: None,
            inline: false,
        };
        let mut other = super::super::Mount { pod: "other".into(),
            target: "/var/lib/kubelet/pods/other/volumes/kubernetes.io~csi/disk/mount".into(),
            ..mount.clone() };
        let unrelated = super::super::Mount { driver: "other.csi".into(), ..other.clone() };
        assert!(!volumes.expansion_suppressed(&mount));
        volumes.block_expansion(&mount);
        assert!(volumes.expansion_suppressed(&mount));
        assert!(volumes.expansion_suppressed(&other));
        assert!(!volumes.expansion_suppressed(&unrelated));
        volumes.clear_expansion_block(&mount, std::slice::from_ref(&other));
        assert!(volumes.expansion_suppressed(&other));
        other.unpublished = true;
        volumes.clear_expansion_block(&mount, &[other, unrelated]);
        assert!(!volumes.expansion_suppressed(&mount));
    }
}
