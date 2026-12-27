//! Leader-side worker preflight for an independent fleet manager. A response
//! describes the observed state only. It grants no host or Kubernetes rights
//! and never cordons, evicts, deletes or issues an enrollment credential.
use hyper::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::controllers::util::{self, s};
use super::server::{ApiError, ApiState};

pub(super) const PATH: &str = "/apis/fleet.litek8s.dev/v1alpha1/nodeassessments";
const MACHINE: &str = "fleet.litek8s.dev/machine-id";

#[derive(Deserialize, Serialize, PartialEq)]
enum Action {
    Join,
    Leave,
    Maintenance,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    operation_id: String,
    generation: u64,
    cluster_id: String,
    machine_id: String,
    node_name: String,
    expected_node_uid: Option<String>,
    action: Action,
    role: String,
    #[serde(skip_serializing)]
    acknowledge: Option<String>,
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "ServiceUnavailable",
        "retry against the current cluster leader",
    )
}

pub(super) fn assess(api: &ApiState, input: Value) -> Result<Value, ApiError> {
    let request: Request =
        serde_json::from_value(input).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if request.generation == 0
        || ![
            &request.operation_id,
            &request.cluster_id,
            &request.machine_id,
        ]
        .into_iter()
        .all(|id| valid_id(id))
        || !super::cel::lib::is_dns1123_subdomain(&request.node_name).is_empty()
        || request
            .expected_node_uid
            .as_deref()
            .is_some_and(|id| !valid_id(id))
        || (request.action == Action::Join) == request.expected_node_uid.is_some()
    {
        return Err(ApiError::bad_request(
            "invalid operation, generation, cluster, machine or expected Node identity",
        ));
    }
    if !api.leads() || !api.storage_ready() {
        return Err(unavailable());
    }
    let epoch = api.leader_epoch();
    let cluster = api
        .get_object("", "namespaces", "", "kube-system")
        .ok_or_else(unavailable)?;
    let id = util::uid(&cluster);
    if id.is_empty() {
        return Err(unavailable());
    }
    let mut result = json!({"request":request,"clusterId":id,"leaderEpoch":epoch,"preview":true});
    let (decision, code, message) = evaluate(api, &request, &id, &mut result);
    if !api.leads() || api.leader_epoch() != epoch || !api.storage_ready() {
        return Err(unavailable());
    }
    result["decision"] = json!(decision);
    result["reason"] = json!(code);
    result["message"] = json!(message);
    Ok(result)
}

type Decision = (&'static str, &'static str, &'static str);

fn evaluate(api: &ApiState, plan: &Request, cluster: &str, result: &mut Value) -> Decision {
    if plan.cluster_id != cluster {
        return (
            "Refuse",
            "ClusterChanged",
            "Refresh the cluster inventory and submit a new plan.",
        );
    }
    if plan.role != "worker" {
        return (
            "Refuse",
            "UnsupportedRole",
            "Control-plane changes require a separate quorum and backup procedure.",
        );
    }
    let mut others = Vec::new();
    let mut target = None;
    for node in api.store().values("", "nodes", None).0 {
        let name = util::name(&node);
        if name == plan.node_name {
            target = Some(node);
            continue;
        }
        if node["metadata"]["annotations"][MACHINE] == plan.machine_id {
            return (
                "Refuse",
                "AlreadyRegistered",
                "Reconcile the existing registration for this machine first.",
            );
        }
        if util::condition_true(&node, "Ready")
            && !util::is_deleting(&node)
            && node["spec"]["unschedulable"] != true
            && node["metadata"]["annotations"][crate::cluster::ANNOTATION_ROLE] == "agent"
            && !node["spec"]["taints"].as_array().is_some_and(|taints| {
                taints
                    .iter()
                    .any(|t| matches!(t["effect"].as_str(), Some("NoSchedule" | "NoExecute")))
            })
        {
            others.push(util::uid(&node));
        }
    }
    if plan.action == Action::Join {
        return if target.is_some() {
            (
                "Refuse",
                "NameInUse",
                "Resolve the existing Node registration before joining.",
            )
        } else {
            (
                "Accept",
                "NameAvailable",
                "Recheck before requesting scoped enrollment. Verify the new Node UID and readiness after joining.",
            )
        };
    }
    let Some(node) = target else {
        return (
            "Refuse",
            "UnknownNode",
            "Refresh inventory. A missing Node does not confirm release.",
        );
    };
    if plan.expected_node_uid.as_deref() != Some(&util::uid(&node))
        || node["metadata"]["annotations"][MACHINE] != plan.machine_id
    {
        return (
            "Refuse",
            "IdentityChanged",
            "Verify the registered machine ID and Node UID.",
        );
    }
    let annotations = &node["metadata"]["annotations"];
    let labels = &node["metadata"]["labels"];
    if annotations[crate::cluster::ANNOTATION_ROLE] != "agent"
        || labels
            .get("node-role.kubernetes.io/control-plane")
            .is_some()
        || labels.get("node-role.kubernetes.io/master").is_some()
    {
        return (
            "Refuse",
            "NotManagedWorker",
            "Verify the managed worker role before requesting maintenance.",
        );
    }
    if util::is_deleting(&node) || !util::condition_true(&node, "Ready") {
        return (
            "Defer",
            "NodeUnavailable",
            "Wait for a fresh Ready registration or reconcile the interrupted operation.",
        );
    }
    let mut pods = Vec::new();
    for pod in api.store().values("", "pods", None).0 {
        if s(&pod, "/spec/nodeName") != plan.node_name || util::is_terminal(&pod) {
            continue;
        }
        let (ns, name) = util::ns_name(&pod);
        result["affected"] = json!({"namespace":ns,"pod":name,"uid":util::uid(&pod)});
        if util::is_deleting(&pod) {
            return (
                "Defer",
                "TerminatingPod",
                "Wait for termination and volume cleanup.",
            );
        }
        if pod["spec"]["volumes"].as_array().is_some_and(|volumes| {
            volumes.iter().any(|v| {
                [
                    "hostPath",
                    "persistentVolumeClaim",
                    "ephemeral",
                    "csi",
                    "emptyDir",
                ]
                .iter()
                .any(|field| !v[*field].is_null())
            })
        }) {
            return (
                "Defer",
                "WorkloadData",
                "Confirm storage relocation and writer fencing before draining this Pod.",
            );
        }
        if api.check_disruption_budgets(&ns, &pod, true).is_err() {
            return (
                "Defer",
                "DisruptionBudget",
                "Restore disruption capacity and request another assessment.",
            );
        }
        if !matches!(
            util::controller_of(&pod).as_ref().map(|(k, _)| k.as_str()),
            Some("ReplicaSet" | "ReplicationController" | "DaemonSet" | "StatefulSet" | "Job")
        ) {
            return (
                "Defer",
                "UnmanagedPod",
                "Arrange a replacement for this Pod before draining.",
            );
        }
        if others.is_empty() {
            return (
                "Defer",
                "NoReplacementWorker",
                "Provide a Ready replacement worker before draining.",
            );
        }
        pods.push(util::uid(&pod));
    }
    result.as_object_mut().unwrap().remove("affected");
    result["pods"] = json!(pods.len());
    result["otherReadyWorkers"] = json!(others.len());
    if others.len() < 2 {
        // Scope acknowledgement to the operation, generation, participating
        // identities and workload impact. It can never override a blocker.
        let token = hex::encode(Sha256::digest(
            serde_json::to_vec(&(&plan, others, pods)).unwrap(),
        ));
        if plan.acknowledge.as_deref() != Some(&token) {
            result["warningId"] = json!(token);
            return (
                "Warn",
                "ReducedCapacity",
                "Fewer than two other managed workers are Ready. Add capacity or acknowledge this warning.",
            );
        }
    }
    (
        "Accept",
        "DrainPreview",
        "Cordon and drain through the cluster API. Confirm replacement readiness before stopping the agent.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::ObjectKey;

    #[test]
    fn plans_are_bound_to_worker_and_cluster_and_never_evict() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let cluster = util::uid(&api.get_object("", "namespaces", "", "kube-system").unwrap());
        let mut request = json!({"clusterId":cluster,"machineId":"box-1","operationId":"move-42",
            "generation":1,"role":"worker","nodeName":"edge","action":"Join"});
        let check = |plan: &Value| assess(&api, plan.clone()).unwrap();
        assert_eq!(check(&request)["decision"], "Accept");
        let node = api
            .store()
            .create(
                ObjectKey::new("", "nodes", "", "edge"),
                json!({
            "metadata":{"name":"edge","uid":"node-1","annotations":{
                "cluster.litek8s.dev/role":"agent","fleet.litek8s.dev/machine-id":"box-1"}},
            "status":{"conditions":[{"type":"Ready","status":"True"}]}}),
            )
            .unwrap();
        assert_eq!(check(&request)["reason"], "NameInUse");
        request["action"] = json!("Leave");
        request["expectedNodeUid"] = json!("stale");
        assert_eq!(check(&request)["decision"], "Refuse");
        request["expectedNodeUid"] = json!(util::uid(&node));
        let warning = check(&request);
        assert_eq!(warning["decision"], "Warn");
        request["acknowledge"] = warning["warningId"].clone();
        assert_eq!(check(&request)["decision"], "Accept");
        request["generation"] = json!(2);
        assert_eq!(check(&request)["decision"], "Warn");
        request["generation"] = json!(1);
        api.store().create(ObjectKey::new("", "pods", "default", "web"),
            json!({"metadata":{"name":"web","namespace":"default","uid":"pod-1","labels":{"app":"web"}},
                   "spec":{"nodeName":"edge"},"status":{"conditions":[{"type":"Ready","status":"True"}]}})).unwrap();
        api.store()
            .create(
                ObjectKey::new("policy", "poddisruptionbudgets", "default", "web"),
                json!({"metadata":{"name":"web","namespace":"default","generation":1},
                   "spec":{"selector":{"matchLabels":{"app":"web"}}},
                   "status":{"disruptionsAllowed":0,"observedGeneration":1}}),
            )
            .unwrap();
        let revision = api.store().current_rv();
        let blocked = check(&request);
        assert_eq!(blocked["decision"], "Defer");
        assert_eq!(blocked["reason"], "DisruptionBudget");
        assert_eq!(blocked["affected"]["pod"], "web");
        request["clusterId"] = json!("someone-else");
        assert_eq!(check(&request)["reason"], "ClusterChanged");
        assert_eq!(api.store().current_rv(), revision);
    }
}
