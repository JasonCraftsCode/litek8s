//! The scheduler: bind each pending pod to a Node (`spec.nodeName`).
//!
//! Filters: node Ready and schedulable, taints tolerated, `nodeSelector` and
//! required node affinity, cpu/memory/pod-count requests fitting allocatable,
//! bound volume placement, required inter-pod affinity and anti-affinity, and
//! hard topology spread. Rank candidates by their combined preference score,
//! then by owner replica count, requested CPU load, and total Pod count.
//! WaitForFirstConsumer claims are provisioned on the selected node.

mod affinity;
mod topology;

use std::cmp::Ordering;
use std::collections::HashMap;

use hyper::StatusCode;
use serde_json::{Value, json};

use super::local_volume;
use super::util::{self, s};
use crate::integrations::Scheduler;
use crate::kube::{defaults::DEFAULT_SCHEDULER, quantity};
use crate::kube::server::{ApiError, ApiState};

pub(super) const UNSCHEDULABLE_TAINT: &str = "node.kubernetes.io/unschedulable";

pub(crate) enum Outcome {
    Done,
    Unschedulable,
    PlacementBlocked { topology: bool, affinity: bool },
}

type PodsByNode<'a> = HashMap<&'a str, Vec<&'a Value>>;

#[derive(Default)]
struct PodPlacements<'a> {
    assigned: PodsByNode<'a>,
    nominations: PodsByNode<'a>,
}

fn owns(api: &ApiState, pod_spec: &Value) -> bool {
    api.integrations().scheduler == Scheduler::Builtin
        && matches!(s(pod_spec, "/schedulerName"), "" | DEFAULT_SCHEDULER)
}

pub(super) fn needs_scheduling(api: &ApiState, pod: &Value) -> bool {
    owns(api, &pod["spec"])
        && s(pod, "/spec/nodeName").is_empty()
        && util::is_active(pod)
        && pod["spec"]["schedulingGates"].as_array().is_none_or(Vec::is_empty)
}

pub(super) fn nominated_node<'a>(api: &ApiState, pod: &'a Value) -> Option<&'a str> {
    let node = s(pod, "/status/nominatedNodeName");
    (!node.is_empty() && needs_scheduling(api, pod)).then_some(node)
}

fn is_daemon_pod(pod: &Value) -> bool {
    pod.pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .and_then(|refs| refs.iter().find(|owner| owner["controller"] == true))
        .is_some_and(|owner| owner["kind"] == "DaemonSet"
            && s(owner, "/apiVersion").split_once('/').is_some_and(|(group, _)| group == "apps"))
}

/// Requests of extended resources (anything but cpu, memory, storage and
/// hugepages), in milli-units: (name, amount).
pub(crate) fn extended_requests(spec: &Value) -> Vec<(String, i128)> {
    fn requests(container: &Value) -> impl Iterator<Item = (&str, i128)> {
        let requests = container.pointer("/resources/requests").and_then(Value::as_object);
        let limits = container.pointer("/resources/limits").and_then(Value::as_object);
        requests.into_iter().flatten()
            .chain(limits.into_iter().flatten().filter(move |(name, _)| requests.is_none_or(|r| !r.contains_key(*name))))
            .filter(|(name, _)| !matches!(name.as_str(), "cpu" | "memory" | "ephemeral-storage") && !name.starts_with("hugepages-"))
            .map(|(name, value)| (name.as_str(), quantity::milli_of(value).unwrap_or(0)))
            .filter(|(_, amount)| *amount > 0)
    }

    let mut out: Vec<(String, i128)> = Vec::new();
    for c in spec.get("containers").and_then(Value::as_array).into_iter().flatten() {
        for (k, q) in requests(c) {
            match out.iter_mut().find(|(n, _)| n == k) {
                Some((_, total)) => *total += q,
                None => out.push((k.to_string(), q)),
            }
        }
    }
    let mut init = std::collections::BTreeMap::<&str, (i128, i128)>::new();
    for c in spec.get("initContainers").and_then(Value::as_array).into_iter().flatten() {
        let sidecar = c["restartPolicy"] == "Always";
        for (name, amount) in requests(c) {
            let (ongoing, peak) = init.entry(name).or_default();
            *peak = (*peak).max(*ongoing + amount);
            if sidecar {
                *ongoing += amount;
            }
        }
    }
    for (name, (ongoing, peak)) in init {
        match out.iter_mut().find(|(n, _)| n == name) {
            Some((_, app)) => *app = (*app + ongoing).max(peak),
            None => out.push((name.to_string(), peak)),
        }
    }
    out
}

fn extended_resource_used<'a>(pods: impl Iterator<Item = &'a Value>, resource: &str) -> i128 {
    pods.flat_map(|p| extended_requests(p.get("spec").unwrap_or(&Value::Null)))
        .filter(|(name, _)| name == resource)
        .map(|(_, amount)| amount)
        .sum()
}

/// Requested (milli-cpu, memory bytes), with restartable init containers
/// continuing to use resources after the next init container starts.
pub(crate) fn pod_requests(spec: &Value) -> (i128, i128) {
    pod_requests_with(spec, |_, container, res| spec_request(container, res))
}

fn spec_request(container: &Value, res: &str) -> i128 {
    let resources = &container["resources"];
    resources["requests"].get(res).or_else(|| resources["limits"].get(res))
        .and_then(quantity::milli_of).unwrap_or(0)
}

fn pod_requests_with(spec: &Value, req: impl Fn(&str, &Value, &str) -> i128) -> (i128, i128) {
    let peak = |res| {
        let mut sidecars = 0;
        let mut init_peak = 0;
        for c in spec["initContainers"].as_array().into_iter().flatten() {
            let amount = req("initContainerStatuses", c, res);
            init_peak = init_peak.max(sidecars + amount);
            if c["restartPolicy"] == "Always" {
                sidecars += amount;
            }
        }
        let apps: i128 = spec["containers"].as_array().into_iter().flatten()
            .map(|c| req("containerStatuses", c, res)).sum();
        init_peak.max(apps + sidecars) + spec["overhead"].get(res).and_then(quantity::milli_of).unwrap_or(0)
    };
    (peak("cpu"), (peak("memory") + 999).div_euclid(1000))
}

/// The scheduler reserves the greatest of desired, granted and actuated
/// requests per container. The resize allocator compares against other Pods'
/// grants and cgroups so two pending increases don't block each other forever.
fn accounted_pod_requests(pod: &Value, include_desired: bool) -> (i128, i128) {
    pod_requests_with(&pod["spec"], |statuses, c, res| {
        let desired = spec_request(c, res);
        let Some(status) = crate::kube::resize::status_for(pod, statuses, &c["name"]) else {
            return desired;
        };
        let allocated = status.get("allocatedResources").map(|requests| {
            requests.get(res).and_then(quantity::milli_of).unwrap_or(0)
        }).unwrap_or(desired);
        let actual = if status.pointer("/state/running").is_some() {
            status["resources"]["requests"].get(res).and_then(quantity::milli_of).unwrap_or(0)
        } else {
            0
        };
        let held = allocated.max(actual);
        if include_desired { held.max(desired) } else { held }
    })
}

pub(crate) fn allocated_pod_requests(pod: &Value) -> (i128, i128) {
    accounted_pod_requests(pod, false)
}

/// Whether toleration `t` tolerates `taint`.
pub(crate) fn toleration_matches(t: &Value, taint: &Value) -> bool {
    let t_effect = s(t, "/effect");
    if !t_effect.is_empty() && t_effect != s(taint, "/effect") {
        return false;
    }
    let t_key = s(t, "/key");
    match s(t, "/operator") {
        "Exists" => t_key.is_empty() || t_key == s(taint, "/key"),
        _ => t_key == s(taint, "/key") && s(t, "/value") == s(taint, "/value"),
    }
}

fn tolerates(spec: &Value, taint: &Value) -> bool {
    spec.get("tolerations").and_then(Value::as_array).is_some_and(|ts| ts.iter().any(|t| toleration_matches(t, taint)))
}

/// NoExecute taints: evict pods on `node` that do not tolerate one (now, or
/// once their `tolerationSeconds` since the taint was added have passed).
pub(crate) fn evict_for_taints(api: &ApiState, node_name: &str) -> Result<super::Requeue, ApiError> {
    let Some(node) = api.get_object("", "nodes", "", node_name) else { return Ok(None) };
    let taints: Vec<Value> = node
        .pointer("/spec/taints")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|t| s(t, "/effect") == "NoExecute")
        .cloned()
        .collect();
    if taints.is_empty() {
        return Ok(None);
    }
    let now = util::now();
    let mut requeue: Option<std::time::Duration> = None;
    let (pods, _) = api.store().list("", "pods", None);
    for pod in pods.iter().filter(|p| s(p, "/spec/nodeName") == node_name && util::is_active(p)) {
        let spec = pod.get("spec").cloned().unwrap_or_default();
        let mut evict_in: Option<i64> = None;
        for taint in &taints {
            // The shortest limit among the matching tolerations; none set:
            // tolerated forever.
            let matching: Vec<&Value> = spec.get("tolerations").and_then(Value::as_array).into_iter().flatten().filter(|t| toleration_matches(t, taint)).collect();
            let wait = if matching.is_empty() {
                0
            } else {
                // Kubernetes's getMinTolerationTime: the minimum of the limits set.
                match matching.iter().filter_map(|t| t.get("tolerationSeconds").and_then(Value::as_i64)).min() {
                    None => continue,
                    Some(secs) => {
                        let added = s(taint, "/timeAdded");
                        let since = util::parse_time(added).map(|t| (now - t).num_seconds()).unwrap_or(0);
                        (secs - since).max(0)
                    }
                }
            };
            evict_in = Some(evict_in.map_or(wait, |w| w.min(wait)));
        }
        match evict_in {
            Some(0) => {
                let mut status = pod.get("status").cloned().unwrap_or_else(|| json!({}));
                let mut conditions = util::conditions_of(pod);
                util::set_condition(&mut conditions, "DisruptionTarget", "True", "DeletionByTaintManager", "Taint manager: deleting due to NoExecute taint");
                status["conditions"] = json!(conditions);
                let _ = util::write_status(api, "", "pods", pod, status);
                util::record_event(api, pod, "Normal", "TaintManagerEviction", &format!("Marking for deletion Pod {}", util::name(pod)), "taint-eviction-controller");
                let (ns, name) = util::ns_name(pod);
                let _ = api.delete_named("", "pods", &ns, &name);
            }
            Some(secs) => {
                let d = std::time::Duration::from_secs(secs as u64);
                requeue = Some(requeue.map_or(d, |r| r.min(d)));
            }
            None => {}
        }
    }
    Ok(requeue)
}

fn expression_matches(expr: &Value, value: Option<&str>) -> bool {
    let values: Vec<&str> = expr
        .get("values")
        .and_then(Value::as_array)
        .map(|vs| vs.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let num = |v: Option<&str>| v.and_then(|v| v.parse::<i64>().ok());
    match s(expr, "/operator") {
        "In" => value.is_some_and(|v| values.contains(&v)),
        "NotIn" => !value.is_some_and(|v| values.contains(&v)),
        "Exists" => value.is_some(),
        "DoesNotExist" => value.is_none(),
        "Gt" => num(value).zip(num(values.first().copied())).is_some_and(|(a, b)| a > b),
        "Lt" => num(value).zip(num(values.first().copied())).is_some_and(|(a, b)| a < b),
        _ => false,
    }
}

fn node_affinity_matches(spec: &Value, node: &Value) -> bool {
    spec.pointer("/affinity/nodeAffinity/requiredDuringSchedulingIgnoredDuringExecution")
        .filter(|required| !required.is_null())
        .is_none_or(|required| node_selector_matches(required, node))
}

pub(super) fn node_selector_matches(selector: &Value, node: &Value) -> bool {
    let Some(terms) = selector.get("nodeSelectorTerms").and_then(Value::as_array) else {
        return false;
    };
    let labels = node.pointer("/metadata/labels");
    let node_name = s(node, "/metadata/name");
    // Terms are ORed; expressions within a term are ANDed.
    terms.iter().any(|term| {
        let expressions = term.get("matchExpressions").and_then(Value::as_array);
        let fields = term.get("matchFields").and_then(Value::as_array);
        let exprs_ok = expressions
            .into_iter()
            .flatten()
            .all(|e| expression_matches(e, labels.and_then(|l| l.get(s(e, "/key"))).and_then(Value::as_str)));
        let fields_ok = fields
            .into_iter()
            .flatten()
            .all(|e| s(e, "/key") == "metadata.name" && expression_matches(e, Some(node_name)));
        let empty = expressions.is_none_or(Vec::is_empty) && fields.is_none_or(Vec::is_empty);
        !empty && exprs_ok && fields_ok
    })
}

fn node_selector_and_affinity_match(spec: &Value, node: &Value) -> bool {
    if let Some(selector) = spec.get("nodeSelector").and_then(Value::as_object) {
        let labels = node.pointer("/metadata/labels");
        if !selector.iter().all(|(key, value)| labels.and_then(|l| l.get(key)) == Some(value)) {
            return false;
        }
    }
    node_affinity_matches(spec, node)
}

const SCHEDULING_TAINTS: &[&str] = &["NoSchedule", "NoExecute"];

fn untolerated_taint<'a>(spec: &Value, node: &'a Value, effects: &[&str]) -> Option<&'a Value> {
    node.pointer("/spec/taints").and_then(Value::as_array)?.iter().find(|taint| {
        effects.contains(&s(taint, "/effect")) && !tolerates(spec, taint)
    })
}

/// Whether a pod spec may run on `node`, ignoring resources. With
/// `daemon`, readiness is expressed through taints (DaemonSet semantics).
pub(crate) fn node_fits_constraints(spec: &Value, node: &Value, daemon: bool) -> Result<(), String> {
    fits(spec, node, daemon, SCHEDULING_TAINTS)
}

/// Whether a daemon pod already on `node` may stay: only NoExecute taints
/// count (a NoSchedule taint, e.g. unreachable, keeps new pods away but
/// leaves running ones alone).
pub(crate) fn node_keeps_daemon_pod(spec: &Value, node: &Value) -> bool {
    fits(spec, node, true, &["NoExecute"]).is_ok()
}

fn fits(spec: &Value, node: &Value, daemon: bool, effects: &[&str]) -> Result<(), String> {
    if !daemon && !util::condition_true(node, "Ready") {
        return Err("node is not ready".into());
    }
    // A cordon has the effect of a NoSchedule taint, including for daemon
    // placement. Retention only considers NoExecute.
    if effects.contains(&"NoSchedule")
        && node.pointer("/spec/unschedulable").and_then(Value::as_bool) == Some(true)
        && !tolerates(spec, &json!({"key": UNSCHEDULABLE_TAINT, "effect": "NoSchedule"}))
    {
        return Err("node is unschedulable".into());
    }
    if let Some(taint) = untolerated_taint(spec, node, effects) {
        return Err(format!("node had untolerated taint {{{}: {}}}", s(taint, "/key"), s(taint, "/value")));
    }
    if !node_selector_and_affinity_match(spec, node) {
        return Err("node didn't match Pod's node affinity/selector".into());
    }
    Ok(())
}

pub(crate) fn volume_fits_node(pv: &Value, node: &Value) -> bool {
    volume_node_selector(pv).is_none_or(|required| node_selector_matches(required, node))
}

pub(crate) fn volume_node_selector(pv: &Value) -> Option<&Value> {
    pv.pointer("/spec/nodeAffinity/required").filter(|required| !required.is_null())
}

fn storage_topology_fits(class: &Value, node: &Value) -> bool {
    let terms = class.pointer("/allowedTopologies").and_then(Value::as_array);
    terms.is_none_or(|terms| terms.is_empty() || terms.iter().any(|term| {
        term.pointer("/matchLabelExpressions").and_then(Value::as_array).is_some_and(|expressions| {
            expressions.iter().all(|expression| {
                let labels = util::labels_of(node);
                labels.get(s(expression, "/key")).is_some_and(|actual| {
                    expression.pointer("/values").and_then(Value::as_array).is_some_and(|values| values.contains(actual))
                })
            })
        })
    }))
}

fn supports_local_provisioning(class: &Value, pvc: &Value) -> bool {
    s(class, "/provisioner") == local_volume::PROVISIONER
        && local_volume::volume_mode(pvc) == "Filesystem"
}

fn local_provisioning_fits_node(class: &Value, node: &Value) -> bool {
    // The generated PV uses the physical owner as its hostname affinity.
    s(node, "/metadata/labels/kubernetes.io~1hostname") == s(node, "/metadata/name")
        && storage_topology_fits(class, node)
}

pub(crate) fn schedule(api: &ApiState, ns: &str, name: &str) -> Result<Outcome, ApiError> {
    let Some(pod) = api.get_object("", "pods", ns, name) else {
        return Ok(Outcome::Done);
    };
    if !needs_scheduling(api, &pod) {
        return Ok(Outcome::Done);
    }
    use super::dra;
    let (pod, dra_claims) = if dra::has_claims(&pod) {
        if !api.integrations().enable_dra {
            return blocked_by_prerequisite(api, &pod, "Dynamic Resource Allocation is disabled");
        }
        let pod = match dra::resolve_templates(api, &pod)? {
            Ok(pod) => pod,
            Err(reason) => return blocked_by_prerequisite(api, &pod, &reason),
        };
        let claims = match dra::Claims::load(api, &pod) {
            Ok(claims) => claims,
            Err(reason) => {
                dra::unreserve_pending(api, &pod)?;
                return blocked_by_prerequisite(api, &pod, &reason);
            }
        };
        (pod, Some(claims))
    } else {
        (pod, None)
    };
    let spec = pod.get("spec").cloned().unwrap_or_else(|| json!({}));
    let daemon = is_daemon_pod(&pod);

    // Claims: all must exist; bound ones pin the node.
    let mut unbound = Vec::new();
    let mut local_volumes = Vec::new();
    let mut delayed = Vec::new();
    let mut seen_claims = std::collections::HashSet::new();
    let mut external_waiting = Vec::new();
    let mut external_bound = Vec::new();
    for volume in spec.get("volumes").and_then(Value::as_array).into_iter().flatten() {
        let claim = s(volume, "/persistentVolumeClaim/claimName");
        if claim.is_empty() || !seen_claims.insert(claim) {
            continue;
        }
        let Some(mut pvc) = api.get_object("", "persistentvolumeclaims", ns, claim) else {
            return blocked_by_prerequisite(api, &pod, &format!("persistentvolumeclaim \"{claim}\" not found"));
        };
        if util::is_deleting(&pvc) {
            return blocked_by_prerequisite(api, &pod, "persistentvolumeclaim is being deleted");
        }
        let pv_name = s(&pvc, "/spec/volumeName");
        if pv_name.is_empty() && local_volume::binding_completed(&pvc) {
            return blocked_by_prerequisite(api, &pod, "bound persistentvolumeclaim has lost its volume reference");
        }
        let mut pv = (!pv_name.is_empty()).then(|| api.get_object("", "persistentvolumes", "", pv_name)).flatten();
        if !pv_name.is_empty() && pv.is_none() {
            return blocked_by_prerequisite(api, &pod, &format!("persistentvolume {pv_name:?} not found"));
        }
        // A named PV determines the backing even if its class has changed.
        let class = if pv.is_none() { super::csi::class(api, &pvc) } else { None };
        if api.integrations().enable_csi {
            let external = pv.as_ref().is_some_and(|pv| !super::csi::driver(pv).is_empty())
                || class.as_ref().is_some_and(super::csi::external_class);
            if external && (super::csi::read_write_once_pod(&pvc) || pv.as_ref().is_some_and(super::csi::read_write_once_pod))
                && api.store().list("", "pods", Some(ns)).0.iter().any(|other| {
                    super::csi::uses_volume(other, claim) && util::uid(other) != util::uid(&pod)
                })
            {
                return blocked_by_prerequisite(api, &pod, "ReadWriteOncePod persistentvolumeclaim is in use");
            }
            if let Some(pv) = pv.as_ref().filter(|p| !super::csi::driver(p).is_empty()) {
                if !util::claim_bound_to_volume(&pvc, pv)
                    || super::csi::volume_mode(&pvc) != super::csi::volume_mode(pv)
                    || s(pv, "/status/phase") != "Bound"
                {
                    return blocked_by_prerequisite(api, &pod, "pod has an unbound CSI persistentvolumeclaim");
                }
                external_bound.push(pv.clone());
                continue;
            }
            if let Some(class) = class.as_ref().filter(|class| super::csi::external_class(class)) {
                if s(class, "/volumeBindingMode") != "WaitForFirstConsumer" {
                    return blocked_by_prerequisite(api, &pod, "pod has an unbound immediate persistentvolumeclaim");
                }
                external_waiting.push((pvc, class.clone()));
                continue;
            }
        }
        if !local_volume::binding_completed(&pvc) && crate::kube::defaults::snapshot_source(&pvc).is_some() {
            return blocked_by_prerequisite(api, &pod, "snapshot restore requires a CSI provisioner");
        }
        if super::csi::volume_mode(&pvc) == "Block" {
            return blocked_by_prerequisite(api, &pod, "raw block volumes require a CSI driver");
        }
        if pv.is_none() && let Some(reserved) = local_volume::reserved_volume(api, &pvc) {
            let name = util::name(&reserved);
            local_volume::bind(api, &pvc, reserved)?;
            let Some(current) = api.get_object("", "persistentvolumeclaims", ns, claim)
                .filter(|current| s(current, "/spec/volumeName") == name && !util::is_deleting(current)) else {
                return blocked_by_prerequisite(api, &pod, "persistentvolumeclaim has an incompatible volume reservation");
            };
            pvc = current;
            pv = api.get_object("", "persistentvolumes", "", &name);
            if pv.is_none() {
                return blocked_by_prerequisite(api, &pod, &format!("persistentvolume {name:?} not found"));
            }
        }
        if let Some(pv) = pv {
            match local_volume::backing(&pv) {
                None => return blocked_by_prerequisite(api, &pod, "persistentvolume has unsupported backing"),
                Some(local_volume::Backing::UnselectedLocal) => {
                    return blocked_by_prerequisite(api, &pod, "persistentvolume is waiting for local backing selection");
                }
                Some(_) => {}
            }
            if !local_volume::bound_to(&pv, &pvc) {
                return blocked_by_prerequisite(api, &pod, "pod has an unbound local persistentvolumeclaim");
            }
            local_volumes.push(pv);
        } else {
            if class.as_ref().is_some_and(local_volume::delayed_class) {
                delayed.push(pvc);
                continue;
            }
            if api.integrations().local_provisioner == crate::integrations::LocalProvisioner::Disabled {
                return blocked_by_prerequisite(api, &pod, "pod has an unbound persistentvolumeclaim and local provisioning is disabled");
            }
            let Some(class) = class else {
                let class_name = s(&pvc, "/spec/storageClassName");
                let message = if class_name.is_empty() {
                    "pod has an unbound persistentvolumeclaim with no storage class".to_owned()
                } else {
                    format!("storageclass {class_name:?} not found")
                };
                return blocked_by_prerequisite(api, &pod, &message);
            };
            if !supports_local_provisioning(&class, &pvc) {
                return blocked_by_prerequisite(api, &pod, "pod has an unbound local persistentvolumeclaim");
            }
            if let Some(existing) = api.get_object("", "persistentvolumes", "", &format!("pvc-{}", util::uid(&pvc))) {
                if !local_volume::provisioned_for(&existing, &pvc) {
                    return blocked_by_prerequisite(api, &pod, "existing persistentvolume does not belong to this claim");
                }
                local_volumes.push(existing);
            }
            unbound.push((pvc, class));
        }
    }

    let delayed = local_volume::DelayedVolumes::new(api, delayed);
    let (nodes, _) = api.store().list("", "nodes", None);
    let (pods, _) = api.store().list("", "pods", None);
    // Reuse the same resource reservations for placement and preemption.
    let mut placements = PodPlacements::default();
    let incoming_priority = priority(&pod);
    let incoming_uid = s(&pod, "/metadata/uid");
    for peer in &pods {
        let node = s(peer, "/spec/nodeName");
        if !node.is_empty() {
            placements.assigned.entry(node).or_default().push(peer);
        } else if let Some(nominated_node) = nominated_node(api, peer)
            && priority(peer) >= incoming_priority
            && s(peer, "/metadata/uid") != incoming_uid
        {
            placements.nominations.entry(nominated_node).or_default().push(peer);
        }
    }
    let spread = topology::Spread::new(&pod, &nodes, &pods);
    let hard_spread = spread.as_ref().filter(|spread| spread.has_hard());
    let soft_spread = spread.as_ref().filter(|spread| spread.has_soft());
    let mut topology_blocked = false;
    let mut candidates = Vec::new();
    let mut affinity = affinity::Cycle::new(api, &pod, &nodes, &placements.assigned);
    let mut affinity_blocked = false;
    let has_affinity_scores = affinity.has_scores();
    let score_preferences = soft_spread.is_some() || has_affinity_scores;
    let (want_cpu, want_mem) = pod_requests(&spec);
    let want_ext = extended_requests(&spec);
    let mut reasons: Vec<String> = Vec::new();
    let owner = controller_uid(&pod);
    struct Placement<'a> {
        score: (usize, f64, usize),
        node: &'a Value,
        claims: Vec<Value>,
    }
    let mut best: Option<Placement> = None;
    let volume_constraints = |node: &Value| {
        let node_name = util::name(node);
        if local_volumes.iter().any(|pv| local_volume::backing(pv).is_none_or(|source| !source.fits_node(pv, node))) {
            return Err("node(s) had volume node affinity conflict");
        }
        if delayed.plan(node).is_none() {
            return Err("node(s) did not find available persistent volumes to bind");
        }
        if unbound.iter().any(|(_, class)| !local_provisioning_fits_node(class, node)) {
            return Err("node did not support local provisioning topology");
        }
        if external_bound.iter().any(|pv| !volume_fits_node(pv, node) || !super::csi::driver_on_node(api, &node_name, super::csi::driver(pv))) {
            return Err("node did not support the bound CSI volume's topology or driver");
        }
        if external_waiting.iter().any(|(claim, class)| {
            let selected = super::csi::selected_node(claim);
            (!selected.is_empty() && selected != node_name)
                || !storage_topology_fits(class, node)
                || !super::csi::driver_on_node(api, &node_name, s(class, "/provisioner"))
        }) {
            return Err("node did not support delayed CSI provisioning");
        }
        Ok(())
    };
    for node in &nodes {
        let node_name = s(node, "/metadata/name");
        if crate::kube::podsecurity::requires_guard(&pod) && !crate::kube::podsecurity::node_has_guard(node) {
            reasons.push("node did not report the required workload guard".into());
            continue;
        }
        if let Err(reason) = volume_constraints(node) {
            reasons.push(reason.into());
            continue;
        }
        if let Err(reason) = node_fits_constraints(&spec, node, daemon) {
            reasons.push(reason);
            continue;
        }
        let spread_result = hard_spread.map_or(Ok(()), |spread| spread.filter(node, &[]));
        let affinity_result = affinity.filter(node);
        if let Err(reason) = spread_result {
            reasons.push(reason.into());
            topology_blocked |= reason == topology::SKEW;
        }
        if let Err(reason) = affinity_result {
            reasons.push(reason.into());
            affinity_blocked = true;
        }
        if spread_result.is_err() || affinity_result.is_err() {
            continue;
        }
        let alloc = |res: &str| node.pointer("/status/allocatable").and_then(|m| m.get(res)).and_then(quantity::milli_of);
        let assigned = || placements.assigned.get(node_name).into_iter().flatten().copied();
        let nominations = || placements.nominations.get(node_name).into_iter().flatten().copied();
        let on_node: Vec<&Value> = assigned()
            .filter(|p| util::is_active(p))
            .collect();
        let (used_cpu, used_mem) = on_node.iter()
            .map(|p| accounted_pod_requests(p, true))
            .fold((0, 0), |(a, b), (c, d)| (a + c, b + d));
        let (reserved_cpu, reserved_mem, reserved_pods) = nominations()
            .map(|p| pod_requests(p.get("spec").unwrap_or(&Value::Null)))
            .fold((0, 0, 0), |(cpu, mem, count), (c, m)| (cpu + c, mem + m, count + 1));
        if let Some(max_pods) = alloc("pods") {
            if (on_node.len() as i128 + reserved_pods + 1) * 1000 > max_pods {
                reasons.push("Too many pods".into());
                continue;
            }
        }
        let cpu_cap = alloc("cpu");
        if cpu_cap.is_some_and(|cap| used_cpu + reserved_cpu + want_cpu > cap) {
            reasons.push("Insufficient cpu".into());
            continue;
        }
        if alloc("memory").is_some_and(|cap| (used_mem + reserved_mem + want_mem) * 1000 > cap) {
            reasons.push("Insufficient memory".into());
            continue;
        }
        // Extended resources (device plugins, fake test resources): what the
        // node advertises, absent meaning none. A terminating container can
        // keep its devices until the agent acknowledges teardown.
        let short = want_ext.iter().find(|(res, want)| {
            let used = extended_resource_used(
                assigned().filter(|p| !util::is_terminal(p)).chain(nominations()),
                res,
            );
            used + want > alloc(res).unwrap_or(0)
        });
        if let Some((res, _)) = short {
            reasons.push(format!("Insufficient {res}"));
            continue;
        }
        let load = cpu_cap.map(|cap| (used_cpu + want_cpu) as f64 / cap.max(1) as f64).unwrap_or(0.0);
        let siblings = owner.as_ref().map_or(0, |o| on_node.iter().filter(|p| controller_uid(p).as_ref() == Some(o)).count());
        let score = (siblings, load, on_node.len());
        // Every feasible node is checked. A selector conversion or evaluation
        // failure aborts the cycle, including when another node already fits.
        let plan = match dra_claims.as_ref().map(|claims| claims.on_node(node)) {
            None => Vec::new(),
            Some(Ok(plan)) => plan,
            Some(Err(dra::AllocationError::Unschedulable(reason))) => {
                reasons.push(reason);
                continue;
            }
            Some(Err(dra::AllocationError::Failed(reason))) => {
                return Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", reason));
            }
        };
        if score_preferences {
            candidates.push(Placement { score, node, claims: plan });
        } else if best.as_ref().is_none_or(|placement| score < placement.score) {
            best = Some(Placement { score, node, claims: plan });
        }
    }
    if candidates.len() > 1 {
        let candidate_nodes = || candidates.iter().map(|placement| placement.node);
        let spread_scores = soft_spread
            .map(|spread| spread.scores(&nodes, candidate_nodes()))
            .unwrap_or_default();
        let affinity_scores = if has_affinity_scores {
            affinity.scores(candidate_nodes())
        } else {
            Vec::new()
        };
        // The affinity scores are already weighted. Kubernetes gives both
        // plugins a default weight of two.
        const SPREAD_WEIGHT: i64 = 2;
        let preference = |index| {
            SPREAD_WEIGHT * spread_scores.get(index).copied().unwrap_or(0)
                + affinity_scores.get(index).copied().unwrap_or(0)
        };
        best = candidates.into_iter().enumerate()
            .min_by(|(i, a), (j, b)| {
                preference(*j).cmp(&preference(*i))
                    .then_with(|| a.score.partial_cmp(&b.score).unwrap_or(Ordering::Equal))
            })
            .map(|(_, candidate)| candidate);
    } else if score_preferences {
        best = candidates.pop();
    }
    let Some(Placement { node, claims: dra_plan, .. }) = best else {
        reasons.sort();
        reasons.dedup();
        let message = format!("0/{} nodes are available: {}.", nodes.len(), reasons.join(", "));
        let updated = if dra_claims.is_some() {
            dra::unreserve_pending(api, &pod)?;
            set_nomination(api, &pod, "")?
        } else {
            preempt(api, &pod, &nodes, &placements, |node| volume_constraints(node).is_ok(),
                Some(&mut affinity), hard_spread)?
        };
        let outcome = unschedulable(api, updated.as_ref().unwrap_or(&pod), &message)?;
        return Ok(if topology_blocked || affinity_blocked {
            Outcome::PlacementBlocked { topology: topology_blocked, affinity: affinity_blocked }
        } else {
            outcome
        });
    };
    let selected_node = node;
    let node = s(node, "/metadata/name");

    if !external_waiting.is_empty() {
        let selected = api.get_object("", "nodes", "", node);
        for (claim, _) in &external_waiting {
            if let Some(pv) = super::csi::matching_volume(api, claim, selected.as_ref()) {
                super::csi::bind(api, claim, pv)?;
            } else {
                super::csi::choose_node(api, claim, node)?;
            }
        }
        return blocked_by_prerequisite(api, &pod, "waiting for CSI volume binding");
    }
    if !delayed.bind_on_node(api, selected_node)? {
        return blocked_by_prerequisite(api, &pod, "waiting for local volume binding");
    }
    for (pvc, _) in unbound {
        if !provision(api, &pvc, node)? {
            return blocked_by_prerequisite(api, &pod, "pod has an unbound local persistentvolumeclaim");
        }
    }
    let mut pod = pod;
    if !dra_plan.is_empty() {
        dra::reserve(api, &pod, dra_plan)?;
        dra::protect_pod(&mut pod);
    }
    let bound = api.bind_scheduled_pod(pod, node)?;
    util::record_event(api, &bound, "Normal", "Scheduled", &format!("Successfully assigned {ns}/{name} to {node}"), "default-scheduler");
    set_scheduled(api, bound, "True", "", "")?;
    Ok(Outcome::Done)
}

/// The uid of the pod's controlling owner (its ReplicaSet, StatefulSet...).
fn controller_uid(pod: &Value) -> Option<String> {
    pod.pointer("/metadata/ownerReferences")?
        .as_array()?
        .iter()
        .find(|r| r.get("controller").and_then(Value::as_bool) == Some(true))
        .and_then(|r| r.get("uid").and_then(Value::as_str))
        .map(str::to_string)
}

fn unschedulable(api: &ApiState, pod: &Value, message: &str) -> Result<Outcome, ApiError> {
    let first = util::condition(pod, "PodScheduled").is_none_or(|c| s(c, "/message") != message);
    set_scheduled(api, pod.clone(), "False", "Unschedulable", message)?;
    if first {
        util::record_event(api, pod, "Warning", "FailedScheduling", message, "default-scheduler");
    }
    Ok(Outcome::Unschedulable)
}

fn blocked_by_prerequisite(api: &ApiState, pod: &Value, message: &str) -> Result<Outcome, ApiError> {
    let updated = set_nomination(api, pod, "")?;
    unschedulable(api, updated.as_ref().unwrap_or(pod), message)
}

fn priority(pod: &Value) -> i64 {
    util::i(pod, "/spec/priority").unwrap_or(0)
}

/// Preemption: on a node where evicting lower-priority pods makes room,
/// evict the fewest (lowest priority first) and nominate the node. Return
/// the updated Pod when the nomination changes.
fn preempt<'a>(
    api: &ApiState,
    pod: &Value,
    nodes: &'a [Value],
    placements: &PodPlacements<'a>,
    volume_fits: impl Fn(&Value) -> bool,
    mut affinity: Option<&mut affinity::Cycle<'a>>,
    spread: Option<&topology::Spread<'_>>,
) -> Result<Option<Value>, ApiError> {
    if s(pod, "/spec/preemptionPolicy") == "Never" {
        return set_nomination(api, pod, "");
    }
    let spec = pod.get("spec").cloned().unwrap_or_else(|| json!({}));
    let daemon = is_daemon_pod(pod);
    let mine = priority(pod);
    let eligible_node = |node: &Value| {
        (!crate::kube::podsecurity::requires_guard(pod) || crate::kube::podsecurity::node_has_guard(node))
            && volume_fits(node)
            && node_fits_constraints(&spec, node, daemon).is_ok()
            && spread.is_none_or(|spread| spread.has_hard_labels(node))
    };
    let nominated = s(pod, "/status/nominatedNodeName");
    // A nomination delays a new attempt while the previous victims drain.
    if let Some(peers) = placements.assigned.get(nominated)
        && nodes.iter().any(|node| s(node, "/metadata/name") == nominated && eligible_node(node))
        && peers.iter().any(|peer| {
            priority(peer) < mine
                && !util::is_terminal(peer)
                && util::is_deleting(peer)
                && util::condition(peer, "DisruptionTarget").is_some_and(|condition| {
                    s(condition, "/status") == "True" && s(condition, "/reason") == "PreemptionByScheduler"
                })
        })
    {
        return Ok(None);
    }
    let (want_cpu, want_mem) = pod_requests(&spec);

    let want_ext = extended_requests(&spec);
    let check_affinity = affinity.as_ref().is_some_and(|cycle| cycle.has_hard_rules());
    let mut best: Option<(String, Vec<&Value>)> = None;
    for node in nodes {
        if !eligible_node(node) {
            continue;
        }
        if affinity.as_ref().is_some_and(|cycle| cycle.filter(node) == Err(affinity::REQUIRED)) {
            continue;
        }
        let node_name = util::name(node);
        let alloc = |res: &str| node.pointer("/status/allocatable").and_then(|m| m.get(res)).and_then(quantity::milli_of);
        // Succeeded and Failed Pods are not victims. Hard affinity still
        // considers a nonterminal Pod that is already deleting, because that
        // Pod remains an affinity peer.
        let assigned = || placements.assigned.get(node_name.as_str()).into_iter().flatten().copied();
        let nominations = || placements.nominations.get(node_name.as_str()).into_iter().flatten().copied();
        let mut on_node: Vec<&Value> = assigned()
            .filter(|p| !util::is_terminal(p) && (check_affinity || !util::is_deleting(p)))
            .collect();
        // Terminating Pods keep exclusive extended resources while the runtime drains.
        let draining = assigned()
            .filter(|p| util::is_deleting(p) && !util::is_terminal(p));
        let fits = |on: &[&'a Value], victims: &[&Value]| {
            let active = || on.iter().copied().filter(|p| util::is_active(p)).chain(nominations());
            let (cpu, mem, count) = active().map(|p| accounted_pod_requests(p, true))
                .fold((0, 0, 0), |(a, b, n), (c, d)| (a + c, b + d, n + 1));
            alloc("pods").is_none_or(|m| (count + 1) * 1000 <= m)
                && alloc("cpu").is_none_or(|c| cpu + want_cpu <= c)
                && alloc("memory").is_none_or(|m| (mem + want_mem) * 1000 <= m)
                && want_ext.iter().all(|(res, want)| {
                    let used = extended_resource_used(active(), res) + extended_resource_used(draining.clone(), res);
                    used + want <= alloc(res).unwrap_or(0)
                })
                && spread.is_none_or(|spread| spread.filter(node, victims).is_ok())
        };
        on_node.sort_by_key(|p| priority(p));
        let mut victims = Vec::new();
        if let Some(affinity) = affinity.as_deref_mut().filter(|_| check_affinity) {
            let mut kept = on_node.split_off(on_node.partition_point(|p| priority(p) < mine));
            victims = on_node;
            // Simulate the same lower-priority removals for both hard filters.
            for peer in &victims {
                affinity.adjust(node, peer, -1);
            }
            if fits(&kept, &victims) && affinity.filter(node).is_ok() {
                for index in (0..victims.len()).rev() {
                    let peer = victims.remove(index);
                    affinity.adjust(node, peer, 1);
                    kept.push(peer);
                    if !fits(&kept, &victims) || affinity.filter(node).is_err() {
                        kept.pop();
                        affinity.adjust(node, peer, -1);
                        victims.insert(index, peer);
                    }
                }
                for peer in &victims {
                    affinity.adjust(node, peer, 1);
                }
            } else {
                for peer in &victims {
                    affinity.adjust(node, peer, 1);
                }
                continue;
            }
        } else {
            let mut kept = on_node;
            while !fits(&kept, &victims) {
                let Some(pos) = kept.iter().position(|p| priority(p) < mine) else { break };
                victims.push(kept.remove(pos));
            }
            if !fits(&kept, &victims) {
                continue;
            }
            if spread.is_some() {
                // Keep any Pod whose removal can be undone without violating skew.
                for index in (0..victims.len()).rev() {
                    let peer = victims.remove(index);
                    kept.push(peer);
                    if !fits(&kept, &victims) {
                        kept.pop();
                        victims.insert(index, peer);
                    }
                }
            }
        }
        if !victims.is_empty() && best.as_ref().is_none_or(|(_, v)| victims.len() < v.len()) {
            best = Some((node_name, victims));
        }
    }
    // A completed search with no candidate clears any existing nomination.
    let (node, victims) = best.unwrap_or_default();
    let (ns, name) = util::ns_name(pod);
    let still_pending = || api.get_object("", "pods", &ns, &name).is_some_and(|current| {
        s(&current, "/metadata/uid") == s(pod, "/metadata/uid")
            && s(&current, "/metadata/resourceVersion") == s(pod, "/metadata/resourceVersion")
            && needs_scheduling(api, &current)
    });
    for victim in victims {
        if !still_pending() {
            return Ok(None);
        }
        let mut status = victim.get("status").cloned().unwrap_or_else(|| json!({}));
        let mut conditions = util::conditions_of(victim);
        util::set_condition(&mut conditions, "DisruptionTarget", "True", "PreemptionByScheduler",
            "default-scheduler: preempting to accommodate a higher priority pod");
        status["conditions"] = json!(conditions);
        // A 404 from either write can be an admission denial. Retry against
        // fresh scheduling state before nominating this node.
        util::write_status(api, "", "pods", victim, status)?;
        let (vns, vname) = util::ns_name(victim);
        api.delete_named_with_uid("", "pods", &vns, &vname, Some(s(victim, "/metadata/uid")))?;
        util::record_event(api, victim, "Normal", "Preempted", &format!("Preempted by pod {}", util::uid(pod)), "default-scheduler");
    }
    set_nomination(api, pod, &node)
}

fn set_nomination(api: &ApiState, pod: &Value, node: &str) -> Result<Option<Value>, ApiError> {
    if node == s(pod, "/status/nominatedNodeName") {
        return Ok(None);
    }
    // The original resourceVersion guards the nomination against replacement
    // and against changes made after this scheduling snapshot was taken.
    let mut updated = pod.clone();
    updated["status"]["nominatedNodeName"] = json!(node);
    api.update_status("", "pods", updated).map(Some)
}

fn set_scheduled(api: &ApiState, mut pod: Value, status: &str, reason: &str, message: &str) -> Result<(), ApiError> {
    for _ in 0..5 {
        let mut conditions = util::conditions_of(&pod);
        let existing = util::condition(&pod, "PodScheduled");
        if existing.is_some_and(|c| s(c, "/status") == status && s(c, "/reason") == reason && s(c, "/message") == message) {
            return Ok(());
        }
        let transition = existing.filter(|c| s(c, "/status") == status)
            .and_then(|c| c["lastTransitionTime"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| util::rfc3339(util::now()));
        conditions.retain(|c| c["type"] != "PodScheduled");
        let mut condition = json!({"type": "PodScheduled", "status": status, "lastProbeTime": null, "lastTransitionTime": transition});
        if !reason.is_empty() {
            condition["reason"] = json!(reason);
            condition["message"] = json!(message);
        }
        conditions.insert(0, condition);
        let mut status_obj = pod.get("status").cloned().unwrap_or_else(|| json!({}));
        status_obj["conditions"] = json!(conditions);
        match util::write_status(api, "", "pods", &pod, status_obj) {
            Ok(()) => return Ok(()),
            Err(e) if e.is_conflict() => {
                let (ns, name) = util::ns_name(&pod);
                match api.get_object("", "pods", &ns, &name) {
                    Some(fresh) if util::uid(&fresh) == util::uid(&pod)
                        && owns(api, &fresh["spec"]) && util::is_active(&fresh)
                        && s(&fresh, "/spec/nodeName") == s(&pod, "/spec/nodeName") => pod = fresh,
                    _ => return Ok(()),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Create a node-local PersistentVolume for `pvc` on `node` and bind both.
fn provision(api: &ApiState, pvc: &Value, node: &str) -> Result<bool, ApiError> {
    let (ns, claim) = util::ns_name(pvc);
    if api.integrations().local_provisioner == crate::integrations::LocalProvisioner::Disabled {
        return Ok(false);
    }
    let Some(storage_class) = super::csi::class(api, pvc) else {
        return Ok(false);
    };
    if !supports_local_provisioning(&storage_class, pvc)
        || !api.get_object("", "nodes", "", node).is_some_and(|node| local_provisioning_fits_node(&storage_class, &node))
    {
        return Ok(false);
    }
    // A PV reservation may have arrived since node selection.
    let pv_name = format!("pvc-{}", util::uid(pvc));
    if local_volume::reserved_volume(api, pvc).is_some_and(|pv| util::name(&pv) != pv_name) {
        return Ok(false);
    }
    let class = s(pvc, "/spec/storageClassName");
    let storage = pvc.pointer("/spec/resources/requests/storage").cloned().unwrap_or_else(|| json!("1Gi"));
    let access_modes = pvc.pointer("/spec/accessModes").cloned().unwrap_or_else(|| json!(["ReadWriteOnce"]));
    let reclaim = storage_class.get("reclaimPolicy").and_then(Value::as_str).unwrap_or("Delete");
    let pv = if let Some(pv) = api.get_object("", "persistentvolumes", "", &pv_name) {
        pv
    } else {
        let pv = json!({
            "apiVersion": "v1",
            "kind": "PersistentVolume",
            "metadata": {
                "name": pv_name,
                "annotations": {"pv.kubernetes.io/provisioned-by": super::local_volume::PROVISIONER},
            },
            "spec": {
                "capacity": {"storage": storage},
                "accessModes": access_modes,
                "persistentVolumeReclaimPolicy": reclaim,
                "storageClassName": class,
                "volumeMode": pvc.pointer("/spec/volumeMode").cloned().unwrap_or_else(|| json!("Filesystem")),
                "claimRef": {
                    "apiVersion": "v1",
                    "kind": "PersistentVolumeClaim",
                    "namespace": ns,
                    "name": claim,
                    "uid": util::uid(pvc),
                },
                "local": {"path": format!("/var/lib/litek8s/volumes/{pv_name}")},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": [node]},
                ]}]}},
            },
        });
        api.create_object("", "persistentvolumes", None, pv)?
    };
    if !local_volume::provisioned_for(&pv, pvc) {
        return Err(ApiError::bad_request("existing persistentvolume does not belong to this claim"));
    }
    if local_volume::managed_node(&pv) != Some(node) {
        return Ok(false);
    }
    let volume_name = util::name(&pv);
    local_volume::bind(api, pvc, pv)?;
    let bound = api.get_object("", "persistentvolumeclaims", &ns, &claim)
        .zip(api.get_object("", "persistentvolumes", "", &volume_name))
        .is_some_and(|(claim, pv)| local_volume::bound_to(&pv, &claim) && !util::is_deleting(&claim)
            && local_volume::managed_node(&pv) == Some(node));
    Ok(bound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::controllers::{Kind, Manager, WorkKey};
    use std::sync::Arc;

    #[test]
    fn local_provisioner_leaves_a_csi_storage_class_to_its_driver() {
        let api = new_api();
        api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "external"}, "provisioner": "fixture.csi.example", "volumeBindingMode": "WaitForFirstConsumer"
        })).unwrap();
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data"},
            "spec": {"storageClassName": "external", "accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}
        })).unwrap();
        provision(&api, &claim, "n1").unwrap();
        assert!(api.store().list("", "persistentvolumes", None).0.is_empty());
        assert_eq!(api.get_object("", "persistentvolumeclaims", "default", "data").unwrap(), claim);
    }

    fn node(name: &str) -> Value {
        json!({"apiVersion": "v1", "kind": "Node", "metadata": {"name": name, "labels": {"kubernetes.io/hostname": name}},
            "status": {"allocatable": {"cpu": "2", "memory": "1Gi", "pods": "110"}, "conditions": [{"type": "Ready", "status": "True"}]}})
    }

    #[test]
    fn spreads_replicas_of_one_owner() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        for n in ["a", "b", "c"] {
            let created = api.create_object("", "nodes", None, node(n)).unwrap();
            util::write_status(&api, "", "nodes", &created, node(n)["status"].clone()).unwrap();
        }
        let owner = json!([{"apiVersion": "apps/v1", "kind": "ReplicaSet", "name": "rs", "uid": "rs-uid", "controller": true}]);
        for i in 0..6 {
            let pod = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": format!("p{i}"), "ownerReferences": owner},
                "spec": {"containers": [{"name": "c", "image": "x"}]}});
            api.create_object("", "pods", Some("default"), pod).unwrap();
            schedule(&api, "default", &format!("p{i}")).unwrap();
        }
        let (pods, _) = api.store().list("", "pods", None);
        let mut per_node = std::collections::BTreeMap::new();
        for p in &pods {
            *per_node.entry(s(p, "/spec/nodeName").to_string()).or_insert(0) += 1;
        }
        assert_eq!(per_node.into_iter().collect::<Vec<_>>(), vec![("a".to_string(), 2), ("b".to_string(), 2), ("c".to_string(), 2)]);
    }

    fn new_api() -> ApiState {
        ApiState::open(None, "127.0.0.1:0".into(), false).unwrap()
    }

    fn add_node(api: &ApiState, n: Value) {
        let created = api.create_object("", "nodes", None, n.clone()).unwrap();
        util::write_status(api, "", "nodes", &created, n["status"].clone()).unwrap();
    }

    fn add_pod(api: &ApiState, name: &str, spec: Value) {
        api.create_object("", "pods", Some("default"), json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name}, "spec": spec})).unwrap();
    }

    fn zoned_node(name: &str, zone: &str) -> Value {
        let mut n = node(name);
        n["metadata"]["labels"] = json!({"topology.kubernetes.io/zone": zone});
        n
    }

    fn add_spread_pod(api: &ApiState, name: &str, spec: Value) {
        api.create_object("", "pods", Some("default"), json!({"apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": name, "labels": {"app": "spread"}}, "spec": spec})).unwrap();
    }

    fn spread_rule(action: &str) -> Value {
        json!({"whenUnsatisfiable": action, "topologyKey": "topology.kubernetes.io/zone", "maxSkew": 1,
            "labelSelector": {"matchLabels": {"app": "spread"}}})
    }

    #[test]
    fn hard_spread_distinguishes_domains_and_leaves_excess_replicas_pending() {
        let api = new_api();
        for (name, zone) in [("a", "east"), ("a2", "east"), ("b", "west"), ("c", "central")] {
            add_node(&api, zoned_node(name, zone));
        }
        add_node(&api, node("unlabeled"));
        let mut rule = spread_rule("DoNotSchedule");
        rule["minDomains"] = json!(4);
        for name in ["p1", "p2", "p3", "p4"] {
            add_spread_pod(&api, name, json!({"containers": [container("100m", "1Mi")], "topologySpreadConstraints": [rule]}));
            schedule(&api, "default", name).unwrap();
        }
        assert_eq!([node_of(&api, "p1"), node_of(&api, "p2"), node_of(&api, "p3")], ["a", "b", "c"]);
        assert_eq!(node_of(&api, "p4"), "");
        let message = scheduled_message(&api, "p4");
        assert!(message.contains("pod topology spread constraints (missing required label)"), "{message}");
        assert_eq!(s(&get_pod(&api, "p4").unwrap(), "/status/phase"), "Pending");
    }

    #[test]
    fn hard_spread_honors_node_inclusion_policies_independently() {
        let api = new_api();
        let mut a = zoned_node("a", "east");
        a["metadata"]["labels"]["pool"] = json!("chosen");
        add_node(&api, a);
        let mut b = zoned_node("b", "west");
        b["metadata"]["labels"]["pool"] = json!("chosen");
        b["spec"]["taints"] = json!([{"key": "reserved", "effect": "NoSchedule"}]);
        add_node(&api, b);
        add_node(&api, zoned_node("c", "central"));
        add_spread_pod(&api, "peer", json!({"nodeName": "a", "containers": [container("100m", "1Mi")]}));

        let mut spread_spec = json!({"containers": [container("100m", "1Mi")], "nodeSelector": {"pool": "chosen"},
            "topologySpreadConstraints": [spread_rule("DoNotSchedule")]});
        // Ignoring taints includes the empty west domain, which blocks east.
        add_spread_pod(&api, "default-policy", spread_spec.clone());
        schedule(&api, "default", "default-policy").unwrap();
        assert_eq!(node_of(&api, "default-policy"), "");
        assert!(scheduled_message(&api, "default-policy").contains("topology spread"));

        let rule = &mut spread_spec["topologySpreadConstraints"][0];
        rule["nodeTaintsPolicy"] = json!("Honor");
        rule["nodeAffinityPolicy"] = json!("Ignore");
        add_spread_pod(&api, "ignore-affinity", spread_spec.clone());
        schedule(&api, "default", "ignore-affinity").unwrap();
        assert_eq!(node_of(&api, "ignore-affinity"), "");
        assert!(scheduled_message(&api, "ignore-affinity").contains("topology spread"));

        spread_spec["topologySpreadConstraints"][0]["nodeAffinityPolicy"] = json!("Honor");
        add_spread_pod(&api, "honor-both", spread_spec);
        schedule(&api, "default", "honor-both").unwrap();
        assert_eq!(node_of(&api, "honor-both"), "a");
    }

    #[test]
    fn soft_spread_counts_peers_in_a_feasible_zone_on_other_nodes() {
        let api = new_api();
        add_node(&api, zoned_node("a", "east"));
        let mut peer_node = zoned_node("cordoned", "east");
        peer_node["spec"]["unschedulable"] = json!(true);
        add_node(&api, peer_node);
        add_node(&api, zoned_node("b", "west"));
        add_node(&api, node("unlabeled"));

        add_pod(&api, "load", json!({"nodeName": "b", "containers": [container("1", "1Mi")]}));
        add_spread_pod(&api, "peer", json!({"nodeName": "cordoned", "containers": [container("100m", "1Mi")]}));
        add_spread_pod(&api, "incoming", json!({"containers": [container("100m", "1Mi")],
            "topologySpreadConstraints": [spread_rule("ScheduleAnyway")]}));
        schedule(&api, "default", "incoming").unwrap();
        assert_eq!(node_of(&api, "incoming"), "b");
    }

    #[test]
    fn hard_spread_releases_capacity_when_a_peer_finishes() {
        for phase in ["Succeeded", "Failed"] {
            let api = new_api();
            add_node(&api, zoned_node("a", "east"));
            add_spread_pod(&api, "peer", json!({"nodeName": "a", "containers": [container("100m", "1Mi")]}));
            let mut rule = spread_rule("DoNotSchedule");
            rule["minDomains"] = json!(2);
            add_spread_pod(&api, "waiting", json!({"containers": [container("100m", "1Mi")],
                "topologySpreadConstraints": [rule]}));
            schedule(&api, "default", "waiting").unwrap();
            assert_eq!(node_of(&api, "waiting"), "");
            assert!(scheduled_message(&api, "waiting").contains("topology spread"));

            let mut peer = get_pod(&api, "peer").unwrap();
            peer["status"]["phase"] = json!(phase);
            api.update_status("", "pods", peer).unwrap();
            schedule(&api, "default", "waiting").unwrap();
            assert_eq!(node_of(&api, "waiting"), "a");
            assert_eq!(util::phase(&get_pod(&api, "peer").unwrap()), phase);
        }
    }

    #[test]
    fn preemption_only_evicts_pods_when_remaining_resources_and_spread_fit() {
        let api = new_api();
        add_node(&api, zoned_node("a", "east"));
        add_pod(&api, "nonmatching", json!({"nodeName": "a", "priority": 0, "containers": [container("500m", "1Mi")]}));
        add_spread_pod(&api, "matching", json!({"nodeName": "a", "priority": 5, "containers": [container("100m", "1Mi")]}));

        let mut rule = spread_rule("DoNotSchedule");
        rule["minDomains"] = json!(2);
        add_spread_pod(&api, "lower", json!({"priority": 3, "containers": [container("1800m", "1Mi")],
            "topologySpreadConstraints": [rule]}));
        schedule(&api, "default", "lower").unwrap();
        assert_eq!(node_of(&api, "lower"), "");
        assert!(!evicted(&api, "nonmatching"));
        assert!(!evicted(&api, "matching"));

        add_spread_pod(&api, "higher", json!({"priority": 10, "containers": [container("100m", "1Mi")],
            "topologySpreadConstraints": [rule]}));
        schedule(&api, "default", "higher").unwrap();
        assert!(evicted(&api, "matching"));
        assert!(!evicted(&api, "nonmatching"));
        schedule(&api, "default", "higher").unwrap();
        assert_eq!(node_of(&api, "higher"), "a");
    }

    #[test]
    fn topology_preemption_retries_after_a_nominated_victim_drains() {
        let api = new_api();
        add_node(&api, zoned_node("a", "east"));
        let victim = json!({"nodeName": "a", "priority": 5, "containers": [container("100m", "1Mi")]});
        add_spread_pod(&api, "victim", victim.clone());
        let mut held = get_pod(&api, "victim").unwrap();
        held["metadata"]["finalizers"] = json!(["example.com/draining"]);
        api.update_object("", "pods", held).unwrap();

        let mut rule = spread_rule("DoNotSchedule");
        rule["minDomains"] = json!(2);
        add_spread_pod(&api, "higher", json!({"priority": 10, "containers": [container("100m", "1Mi")],
            "topologySpreadConstraints": [rule]}));
        schedule(&api, "default", "higher").unwrap();
        let mut held = get_pod(&api, "victim").unwrap();
        assert!(util::is_deleting(&held));
        assert_eq!(s(&get_pod(&api, "higher").unwrap(), "/status/nominatedNodeName"), "a");

        add_spread_pod(&api, "replacement", victim);
        schedule(&api, "default", "higher").unwrap();
        assert!(!evicted(&api, "replacement"));
        assert_eq!(node_of(&api, "higher"), "");
        assert_eq!(s(&get_pod(&api, "higher").unwrap(), "/status/nominatedNodeName"), "a");

        held["metadata"]["finalizers"] = json!([]);
        api.update_object("", "pods", held).unwrap();
        assert!(get_pod(&api, "victim").is_none());
        schedule(&api, "default", "higher").unwrap();
        assert!(evicted(&api, "replacement"));
        schedule(&api, "default", "higher").unwrap();
        assert_eq!(node_of(&api, "higher"), "a");
    }

    fn container(cpu: &str, mem: &str) -> Value {
        json!({"name": "c", "image": "x", "resources": {"requests": {"cpu": cpu, "memory": mem}}})
    }

    fn get_pod(api: &ApiState, name: &str) -> Option<Value> {
        api.get_object("", "pods", "default", name)
    }

    fn node_of(api: &ApiState, name: &str) -> String {
        s(&get_pod(api, name).unwrap(), "/spec/nodeName").to_string()
    }

    fn scheduled_message(api: &ApiState, name: &str) -> String {
        let pod = get_pod(api, name).unwrap();
        let c = util::condition(&pod, "PodScheduled").unwrap();
        assert_eq!(s(c, "/status"), "False");
        assert_eq!(s(c, "/reason"), "Unschedulable");
        s(c, "/message").to_string()
    }

    fn events(api: &ApiState, reason: &str) -> Vec<Value> {
        let (evs, _) = api.store().list("", "events", None);
        evs.into_iter().filter(|e| s(e, "/reason") == reason).collect()
    }

    fn evicted(api: &ApiState, name: &str) -> bool {
        get_pod(api, name).is_none_or(|p| util::is_deleting(&p))
    }

    #[test]
    fn pod_requests_sum_containers_or_take_the_largest_init_container() {
        let spec = json!({"containers": [container("100m", "64Mi"), {"name": "l", "resources": {"limits": {"cpu": "200m"}}}, {"name": "none"}]});
        assert_eq!(pod_requests(&spec), (300, 64 * 1024 * 1024));
        let spec = json!({"containers": [container("100m", "64Mi")],
            "initContainers": [container("1", "1Mi"), container("500m", "1Mi")]});
        assert_eq!(pod_requests(&spec), (1000, 64 * 1024 * 1024));
        assert_eq!(pod_requests(&json!({})), (0, 0));
    }

    #[test]
    fn extended_requests_skip_standard_resources_and_sum_per_name() {
        let spec = json!({"containers": [
            {"name": "a", "resources": {"requests": {"cpu": "1", "memory": "1Gi", "ephemeral-storage": "1Gi", "hugepages-2Mi": "2Mi", "example.com/gpu": "1"}}},
            {"name": "b", "resources": {"limits": {"example.com/gpu": "2", "example.com/fpga": "1"}}},
            {"name": "c"},
        ]});
        assert_eq!(extended_requests(&spec), vec![("example.com/gpu".to_string(), 3000), ("example.com/fpga".to_string(), 1000)]);
        assert!(extended_requests(&json!({})).is_empty());
    }

    #[test]
    fn device_plugin_requests_account_for_init_containers_and_sidecars() {
        let spec = json!({
            "initContainers": [
                {"resources": {"limits": {"example.com/gpu": "4", "example.com/init-only": "1"}}},
                {"restartPolicy": "Always", "resources": {"limits": {"example.com/gpu": "2"}}},
                {"resources": {"limits": {"example.com/gpu": "3"}}},
                {"restartPolicy": "Always", "resources": {"limits": {"example.com/gpu": "1"}}}
            ],
            "containers": [
                {"resources": {"requests": {"cpu": "1"}, "limits": {"example.com/gpu": "3"}}}
            ]
        });
        assert_eq!(extended_requests(&spec), vec![("example.com/gpu".into(), 6000), ("example.com/init-only".into(), 1000)]);
        let mut init_peak = spec;
        init_peak["initContainers"][2]["resources"]["limits"]["example.com/gpu"] = json!("5");
        assert_eq!(extended_requests(&init_peak)[0].1, 7000);
    }

    #[test]
    fn toleration_matches_by_operator_key_value_and_effect() {
        let taint = json!({"key": "k", "value": "v", "effect": "NoSchedule"});
        assert!(toleration_matches(&json!({"operator": "Exists"}), &taint));
        assert!(toleration_matches(&json!({"key": "k", "operator": "Exists"}), &taint));
        assert!(!toleration_matches(&json!({"key": "other", "operator": "Exists"}), &taint));
        assert!(toleration_matches(&json!({"key": "k", "operator": "Equal", "value": "v"}), &taint));
        assert!(toleration_matches(&json!({"key": "k", "value": "v"}), &taint));
        assert!(!toleration_matches(&json!({"key": "k", "operator": "Equal", "value": "w"}), &taint));
        assert!(toleration_matches(&json!({"key": "k", "value": "v", "effect": "NoSchedule"}), &taint));
        assert!(!toleration_matches(&json!({"key": "k", "value": "v", "effect": "NoExecute"}), &taint));
        assert!(!toleration_matches(&json!({"operator": "Exists", "effect": "NoExecute"}), &taint));
    }

    fn labelled(labels: Value) -> Value {
        let mut n = node("n1");
        n["metadata"]["labels"] = labels;
        n
    }

    fn affinity(term: Value) -> Value {
        json!({"affinity": {"nodeAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": {"nodeSelectorTerms": [term]}}}})
    }

    #[test]
    fn required_node_affinity_operators() {
        let n = labelled(json!({"zone": "a", "cores": "8"}));
        let ok = |expr: Value| node_fits_constraints(&affinity(json!({"matchExpressions": [expr]})), &n, false).is_ok();
        assert!(ok(json!({"key": "zone", "operator": "In", "values": ["a", "b"]})));
        assert!(!ok(json!({"key": "zone", "operator": "In", "values": ["b"]})));
        assert!(!ok(json!({"key": "missing", "operator": "In", "values": ["a"]})));
        assert!(ok(json!({"key": "zone", "operator": "NotIn", "values": ["b"]})));
        assert!(!ok(json!({"key": "zone", "operator": "NotIn", "values": ["a"]})));
        assert!(ok(json!({"key": "missing", "operator": "NotIn", "values": ["a"]})));
        assert!(ok(json!({"key": "zone", "operator": "Exists"})));
        assert!(!ok(json!({"key": "missing", "operator": "Exists"})));
        assert!(ok(json!({"key": "missing", "operator": "DoesNotExist"})));
        assert!(!ok(json!({"key": "zone", "operator": "DoesNotExist"})));
        assert!(ok(json!({"key": "cores", "operator": "Gt", "values": ["4"]})));
        assert!(!ok(json!({"key": "cores", "operator": "Gt", "values": ["8"]})));
        assert!(!ok(json!({"key": "zone", "operator": "Gt", "values": ["1"]})));
        assert!(ok(json!({"key": "cores", "operator": "Lt", "values": ["16"]})));
        assert!(!ok(json!({"key": "cores", "operator": "Lt", "values": ["8"]})));
        assert!(!ok(json!({"key": "zone", "operator": "Bogus", "values": ["a"]})));
    }

    #[test]
    fn node_affinity_terms_are_ored_and_match_fields_by_name() {
        let n = labelled(json!({"zone": "a"}));
        let fields = |op: &str, name: &str| affinity(json!({"matchFields": [{"key": "metadata.name", "operator": op, "values": [name]}]}));
        assert!(node_fits_constraints(&fields("In", "n1"), &n, false).is_ok());
        assert!(node_fits_constraints(&fields("In", "n2"), &n, false).is_err());
        assert!(node_fits_constraints(&fields("NotIn", "n2"), &n, false).is_ok());
        let other_key = affinity(json!({"matchFields": [{"key": "metadata.uid", "operator": "In", "values": ["n1"]}]}));
        assert!(node_fits_constraints(&other_key, &n, false).is_err());
        let both = affinity(json!({"matchExpressions": [{"key": "zone", "operator": "In", "values": ["a"]}],
            "matchFields": [{"key": "metadata.name", "operator": "In", "values": ["n2"]}]}));
        assert!(node_fits_constraints(&both, &n, false).is_err());
        assert!(node_fits_constraints(&affinity(json!({})), &n, false).is_err());
        let ored = json!({"affinity": {"nodeAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": {"nodeSelectorTerms": [
            {"matchExpressions": [{"key": "zone", "operator": "In", "values": ["b"]}]},
            {"matchExpressions": [{"key": "zone", "operator": "In", "values": ["a"]}]},
        ]}}}});
        assert!(node_fits_constraints(&ored, &n, false).is_ok());
    }

    #[test]
    fn node_fits_constraints_checks_readiness_cordon_taints_and_selector() {
        let mut n = labelled(json!({"disk": "ssd"}));
        assert!(node_fits_constraints(&json!({"nodeSelector": {"disk": "ssd"}}), &n, false).is_ok());
        assert_eq!(node_fits_constraints(&json!({"nodeSelector": {"disk": "hdd"}}), &n, false).unwrap_err(), "node didn't match Pod's node affinity/selector");
        n["spec"] = json!({"unschedulable": true});
        assert_eq!(node_fits_constraints(&json!({}), &n, false).unwrap_err(), "node is unschedulable");
        let tolerates_cordon = json!({"tolerations": [{"key": UNSCHEDULABLE_TAINT, "operator": "Exists", "effect": "NoSchedule"}]});
        assert!(node_fits_constraints(&tolerates_cordon, &n, false).is_ok());
        let wrong_effect = json!({"tolerations": [{"key": UNSCHEDULABLE_TAINT, "operator": "Exists", "effect": "NoExecute"}]});
        assert_eq!(node_fits_constraints(&wrong_effect, &n, false).unwrap_err(), "node is unschedulable");
        assert!(node_fits_constraints(&tolerates_cordon, &n, true).is_ok());
        n["status"]["conditions"] = json!([{"type": "Ready", "status": "False"}]);
        assert_eq!(node_fits_constraints(&json!({}), &n, false).unwrap_err(), "node is not ready");
        assert!(node_fits_constraints(&tolerates_cordon, &n, true).is_ok());
        n["spec"] = json!({"taints": [{"key": "dedicated", "value": "db", "effect": "NoSchedule"}, {"key": "soft", "effect": "PreferNoSchedule"}]});
        assert_eq!(node_fits_constraints(&json!({}), &n, true).unwrap_err(), "node had untolerated taint {dedicated: db}");
        let tolerating = json!({"tolerations": [{"key": "dedicated", "operator": "Equal", "value": "db", "effect": "NoSchedule"}]});
        assert!(node_fits_constraints(&tolerating, &n, true).is_ok());
    }

    #[test]
    fn running_daemon_pods_stay_unless_a_no_execute_taint_is_untolerated() {
        let mut n = node("n1");
        n["spec"] = json!({"unschedulable": true, "taints": [{"key": "node.kubernetes.io/unreachable", "effect": "NoSchedule"}]});
        n["status"]["conditions"] = json!([{"type": "Ready", "status": "Unknown"}]);
        assert!(node_keeps_daemon_pod(&json!({}), &n));
        assert!(node_fits_constraints(&json!({}), &n, true).is_err());
        n["spec"]["taints"] = json!([{"key": "node.kubernetes.io/unreachable", "effect": "NoExecute"}]);
        assert!(!node_keeps_daemon_pod(&json!({}), &n));
        assert!(node_keeps_daemon_pod(&json!({"tolerations": [{"key": "node.kubernetes.io/unreachable", "operator": "Exists"}]}), &n));
    }

    #[test]
    fn schedule_skips_missing_and_bound_pods() {
        let api = new_api();
        add_node(&api, node("a"));
        assert!(matches!(schedule(&api, "default", "nope").unwrap(), Outcome::Done));
        add_pod(&api, "bound", json!({"nodeName": "elsewhere", "containers": [{"name": "c", "image": "x"}]}));
        assert!(matches!(schedule(&api, "default", "bound").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "bound"), "elsewhere");
        assert!(events(&api, "Scheduled").is_empty());
    }

    #[test]
    fn stale_scheduling_status_cannot_touch_a_replacement_pod() {
        let api = new_api();
        let spec = json!({"containers": [{"name": "c", "image": "x"}]});
        add_pod(&api, "reused", spec.clone());
        let stale = get_pod(&api, "reused").unwrap();
        api.delete_named("", "pods", "default", "reused").unwrap();
        let mut alternate = spec;
        alternate["schedulerName"] = json!("alternate");
        add_pod(&api, "reused", alternate);
        let replacement = get_pod(&api, "reused").unwrap();
        assert_ne!(util::uid(&stale), util::uid(&replacement));
        set_scheduled(&api, stale, "False", "Unschedulable", "old attempt").unwrap();
        assert_eq!(get_pod(&api, "reused"), Some(replacement));
    }

    #[test]
    fn external_scheduler_pods_are_skipped_before_any_scheduling_side_effect() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "alternate", json!({"schedulerName": "alternate", "containers": [{"name": "c", "image": "x"}],
            "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "missing"}}]}));
        let before = get_pod(&api, "alternate").unwrap();
        assert!(matches!(schedule(&api, "default", "alternate").unwrap(), Outcome::Done));
        assert_eq!(get_pod(&api, "alternate").unwrap(), before);
        assert!(events(&api, "Scheduled").is_empty());
        assert!(events(&api, "FailedScheduling").is_empty());
    }

    #[test]
    fn scheduling_gates_block_until_removed_then_report_the_scheduling_result() {
        let api = new_api();
        add_pod(&api, "gated", json!({
            "containers": [{"name": "c", "image": "x"}],
            "schedulingGates": [{"name": "foo"}, {"name": "bar"}]
        }));
        let mut pod = get_pod(&api, "gated").unwrap();
        let gated = util::condition(&pod, "PodScheduled").unwrap().clone();
        assert_eq!(gated["status"], "False");
        assert_eq!(gated["reason"], "SchedulingGated");
        pod["spec"]["schedulingGates"] = json!([{"name": "bar"}]);
        let mut pod = api.update_object("", "pods", pod).unwrap();
        schedule(&api, "default", "gated").unwrap();
        assert_eq!(get_pod(&api, "gated").unwrap(), pod);
        assert_eq!(util::condition(&pod, "PodScheduled"), Some(&gated));
        assert!(events(&api, "FailedScheduling").is_empty());

        // The last gate opens, but no node is ready. The reason changes
        // while PodScheduled remains False.
        let earlier = "2020-01-01T00:00:00Z";
        pod["status"]["conditions"][0]["lastTransitionTime"] = json!(earlier);
        let mut pod = api.update_status("", "pods", pod).unwrap();
        pod["spec"].as_object_mut().unwrap().remove("schedulingGates");
        api.update_object("", "pods", pod).unwrap();
        schedule(&api, "default", "gated").unwrap();
        let pending = get_pod(&api, "gated").unwrap();
        let condition = util::condition(&pending, "PodScheduled").unwrap();
        assert_eq!(condition["status"], "False");
        assert_eq!(condition["reason"], "Unschedulable");
        assert_eq!(condition["lastTransitionTime"], earlier);

        add_node(&api, node("worker"));
        schedule(&api, "default", "gated").unwrap();
        let bound = get_pod(&api, "gated").unwrap();
        assert_eq!(bound["spec"]["nodeName"], "worker");
        assert!(util::condition_true(&bound, "PodScheduled"));
        let scheduled = util::condition(&bound, "PodScheduled").unwrap();
        assert!(scheduled.get("reason").is_none());
        assert_ne!(scheduled["lastTransitionTime"], earlier);
    }

    #[test]
    fn schedule_binds_and_records_the_scheduled_condition_and_event() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "p", json!({"containers": [{"name": "c", "image": "x"}]}));
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "p"), "a");
        let pod = get_pod(&api, "p").unwrap();
        assert!(util::condition_true(&pod, "PodScheduled"));
        let evs = events(&api, "Scheduled");
        assert_eq!(evs.len(), 1);
        assert_eq!(s(&evs[0], "/message"), "Successfully assigned default/p to a");
    }

    #[test]
    fn schedule_filters_unready_cordoned_tainted_and_unselected_nodes() {
        let api = new_api();
        let mut unready = node("unready");
        unready["status"]["conditions"] = json!([{"type": "Ready", "status": "False"}]);
        add_node(&api, unready);
        let mut cordoned = node("cordoned");
        cordoned["spec"] = json!({"unschedulable": true});
        add_node(&api, cordoned);
        let mut tainted = node("tainted");
        tainted["spec"] = json!({"taints": [{"key": "gpu", "value": "true", "effect": "NoSchedule"}]});
        tainted["metadata"]["labels"] = json!({"kind": "gpu"});
        add_node(&api, tainted);
        let mut plain = node("plain");
        plain["metadata"]["labels"] = json!({"kind": "cpu"});
        add_node(&api, plain);

        add_pod(&api, "any", json!({"containers": [{"name": "c", "image": "x"}]}));
        schedule(&api, "default", "any").unwrap();
        assert_eq!(node_of(&api, "any"), "plain");

        add_pod(&api, "gpu", json!({"nodeSelector": {"kind": "gpu"}, "containers": [{"name": "c", "image": "x"}]}));
        assert!(matches!(schedule(&api, "default", "gpu").unwrap(), Outcome::Unschedulable));
        assert_eq!(
            scheduled_message(&api, "gpu"),
            "0/4 nodes are available: node didn't match Pod's node affinity/selector, node had untolerated taint {gpu: true}, node is not ready, node is unschedulable."
        );

        add_pod(&api, "gpu-ok", json!({"nodeSelector": {"kind": "gpu"}, "tolerations": [{"key": "gpu", "operator": "Exists", "effect": "NoSchedule"}],
            "containers": [{"name": "c", "image": "x"}]}));
        schedule(&api, "default", "gpu-ok").unwrap();
        assert_eq!(node_of(&api, "gpu-ok"), "tainted");
    }

    #[test]
    fn unschedulable_records_one_event_per_message() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "big", json!({"containers": [container("4", "1Mi")]}));
        assert!(matches!(schedule(&api, "default", "big").unwrap(), Outcome::Unschedulable));
        assert!(matches!(schedule(&api, "default", "big").unwrap(), Outcome::Unschedulable));
        assert_eq!(scheduled_message(&api, "big"), "0/1 nodes are available: Insufficient cpu.");
        let evs = events(&api, "FailedScheduling");
        assert_eq!(evs.len(), 1);
        assert_eq!(s(&evs[0], "/type"), "Warning");
        assert_eq!(node_of(&api, "big"), "");
    }

    #[test]
    fn terminating_pods_hold_extended_resources_until_teardown_acknowledgment() {
        let api = new_api();
        let mut n = node("a");
        n["status"]["allocatable"]["example.com/gpu"] = json!("1");
        add_node(&api, n);
        add_pod(&api, "holder", json!({"nodeName": "a", "containers": [
            {"name": "app", "image": "x", "resources": {"limits": {"example.com/gpu": "1"}}},
        ]}));
        let holder = api.delete_named("", "pods", "default", "holder").unwrap();
        assert!(util::is_deleting(&holder));
        add_pod(&api, "waiting", json!({"priority": 10, "containers": [
            {"name": "app", "image": "x", "resources": {"limits": {"example.com/gpu": "1"}}},
        ]}));
        assert!(matches!(schedule(&api, "default", "waiting").unwrap(), Outcome::Unschedulable));
        assert!(scheduled_message(&api, "waiting").contains("Insufficient example.com/gpu"));
        assert!(events(&api, "Preempted").is_empty());

        // A Pod that explicitly requests zero devices can still fit.
        add_pod(&api, "zero", json!({"containers": [
            {"name": "app", "image": "x", "resources": {"limits": {"example.com/gpu": "0"}}},
        ]}));
        schedule(&api, "default", "zero").unwrap();
        assert_eq!(node_of(&api, "zero"), "a");

        api.finish_pod_deletion("a", "default", "holder", &util::uid(&holder), false, false);
        assert!(get_pod(&api, "holder").is_none());
        schedule(&api, "default", "waiting").unwrap();
        assert_eq!(node_of(&api, "waiting"), "a");
    }

    #[test]
    fn schedule_checks_cpu_memory_pods_and_extended_resources() {
        let api = new_api();
        let mut small = node("small");
        small["status"]["allocatable"] = json!({"cpu": "1", "memory": "256Mi", "pods": "2", "example.com/gpu": "1"});
        add_node(&api, small);
        add_pod(&api, "running", json!({"nodeName": "small", "containers": [container("500m", "128Mi")]}));

        add_pod(&api, "cpu", json!({"containers": [container("600m", "1Mi")]}));
        schedule(&api, "default", "cpu").unwrap();
        assert_eq!(scheduled_message(&api, "cpu"), "0/1 nodes are available: Insufficient cpu.");

        add_pod(&api, "mem", json!({"containers": [container("100m", "200Mi")]}));
        schedule(&api, "default", "mem").unwrap();
        assert_eq!(scheduled_message(&api, "mem"), "0/1 nodes are available: Insufficient memory.");

        let mut init = container("800m", "1Mi");
        init["name"] = json!("init");
        add_pod(&api, "init", json!({"initContainers": [init], "containers": [container("100m", "1Mi")]}));
        schedule(&api, "default", "init").unwrap();
        assert_eq!(scheduled_message(&api, "init"), "0/1 nodes are available: Insufficient cpu.");

        let gpu = |n: &str| json!({"name": "c", "image": "x", "resources": {"limits": {"example.com/gpu": n}}});
        add_pod(&api, "gpu2", json!({"containers": [gpu("2")]}));
        schedule(&api, "default", "gpu2").unwrap();
        assert_eq!(scheduled_message(&api, "gpu2"), "0/1 nodes are available: Insufficient example.com/gpu.");
        add_pod(&api, "fpga", json!({"containers": [{"name": "c", "image": "x", "resources": {"limits": {"example.com/fpga": "1"}}}]}));
        schedule(&api, "default", "fpga").unwrap();
        assert_eq!(scheduled_message(&api, "fpga"), "0/1 nodes are available: Insufficient example.com/fpga.");

        add_pod(&api, "gpu1", json!({"containers": [gpu("1")]}));
        schedule(&api, "default", "gpu1").unwrap();
        assert_eq!(node_of(&api, "gpu1"), "small");

        add_pod(&api, "third", json!({"containers": [{"name": "c", "image": "x"}]}));
        schedule(&api, "default", "third").unwrap();
        assert_eq!(scheduled_message(&api, "third"), "0/1 nodes are available: Too many pods.");
    }

    #[test]
    fn finished_pods_do_not_count_against_a_node() {
        let api = new_api();
        let mut n = node("a");
        n["status"]["allocatable"]["cpu"] = json!("1");
        add_node(&api, n);
        add_pod(&api, "done", json!({"nodeName": "a", "containers": [container("1", "1Mi")]}));
        let done = get_pod(&api, "done").unwrap();
        util::write_status(&api, "", "pods", &done, json!({"phase": "Succeeded"})).unwrap();
        add_pod(&api, "p", json!({"containers": [container("1", "1Mi")]}));
        schedule(&api, "default", "p").unwrap();
        assert_eq!(node_of(&api, "p"), "a");
    }

    #[test]
    fn picks_the_least_loaded_node_then_the_one_with_fewer_pods() {
        let api = new_api();
        for n in ["a", "b"] {
            add_node(&api, node(n));
        }
        add_pod(&api, "heavy", json!({"nodeName": "a", "containers": [container("1", "1Mi")]}));
        add_pod(&api, "light1", json!({"nodeName": "b", "containers": [container("100m", "1Mi")]}));
        add_pod(&api, "light2", json!({"nodeName": "b", "containers": [container("100m", "1Mi")]}));
        add_pod(&api, "p", json!({"containers": [container("100m", "1Mi")]}));
        schedule(&api, "default", "p").unwrap();
        assert_eq!(node_of(&api, "p"), "b");

        let api = new_api();
        for n in ["a", "b"] {
            add_node(&api, node(n));
        }
        add_pod(&api, "x1", json!({"nodeName": "a", "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "x2", json!({"nodeName": "a", "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "y1", json!({"nodeName": "b", "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "p", json!({"containers": [{"name": "c", "image": "x"}]}));
        schedule(&api, "default", "p").unwrap();
        assert_eq!(node_of(&api, "p"), "b");
    }

    #[test]
    fn missing_claim_keeps_the_pod_pending() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "p", json!({"containers": [{"name": "c", "image": "x"}],
            "volumes": [{"name": "empty", "emptyDir": {}}, {"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]}));
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Unschedulable));
        assert_eq!(scheduled_message(&api, "p"), "persistentvolumeclaim \"data\" not found");
    }

    fn pvc(name: &str, class: &str, volume: &str) -> Value {
        let mut spec = json!({"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "2Gi"}}});
        if !class.is_empty() {
            spec["storageClassName"] = json!(class);
        }
        if !volume.is_empty() {
            spec["volumeName"] = json!(volume);
        }
        json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": name}, "spec": spec})
    }

    fn claim_pod(claim: &str) -> Value {
        json!({"containers": [{"name": "c", "image": "x"}], "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": claim}}]})
    }

    fn reserve_test_volume(api: &ApiState, claim_name: &str, class: &str, mut pv: Value) -> Value {
        let pv_name = util::name(&pv);
        let mut claim = pvc(claim_name, class, &pv_name);
        claim["metadata"]["annotations"] = json!({"pv.kubernetes.io/bind-completed": "yes"});
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), claim).unwrap();
        pv["spec"]["claimRef"] = json!({"namespace": "default", "name": claim_name, "uid": util::uid(&claim)});
        api.create_object("", "persistentvolumes", None, pv).unwrap();
        claim
    }

    #[test]
    fn locally_provisioned_volumes_require_the_physical_node_and_hostname() {
        let api = new_api();
        add_node(&api, node("a"));
        let b = node("b");
        add_node(&api, b.clone());
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "local-path", "")).unwrap();
        let mut consumer = claim_pod("data");
        consumer["nodeSelector"] = json!({"kubernetes.io/hostname": "b"});
        add_pod(&api, "consumer", consumer);
        assert!(matches!(schedule(&api, "default", "consumer").unwrap(), Outcome::Done),
            "{}", scheduled_message(&api, "consumer"));
        assert_eq!(node_of(&api, "consumer"), "b");

        let name = format!("pvc-{}", util::uid(&claim));
        let volume = api.get_object("", "persistentvolumes", "", &name).unwrap();
        assert!(volume_fits_node(&volume, &b));
        assert!(!volume_fits_node(&volume, &node("a")));
        assert_eq!(crate::volume::pv_node(&volume).as_deref(), Some("b"));

        let mut renamed_hostname = api.get_object("", "nodes", "", "b").unwrap();
        renamed_hostname["metadata"]["labels"]["kubernetes.io/hostname"] = json!("worker-b");
        api.update_object("", "nodes", renamed_hostname).unwrap();
        add_pod(&api, "restarted", claim_pod("data"));
        assert!(matches!(schedule(&api, "default", "restarted").unwrap(), Outcome::Unschedulable));
        assert!(scheduled_message(&api, "restarted").contains("volume node affinity conflict"));

        let moved = crate::volume::moved_pv(&volume, "a");
        assert!(volume_fits_node(&moved, &node("a")));
        assert!(!volume_fits_node(&moved, &b));
    }

    #[test]
    fn terminating_claims_cannot_get_new_consumers() {
        let api = new_api();
        add_node(&api, node("a"));
        let mut claim = reserve_test_volume(&api, "data", "", json!({
            "metadata": {"name": "disk"}, "spec": {"hostPath": {"path": "/data"}}
        }));
        claim["metadata"]["finalizers"] = json!(["kubernetes.io/pvc-protection"]);
        let claim = api.update_object("", "persistentvolumeclaims", claim).unwrap();
        util::write_status(&api, "", "persistentvolumeclaims", &claim, json!({"phase": "Bound"})).unwrap();
        api.delete_named("", "persistentvolumeclaims", "default", "data").unwrap();
        add_pod(&api, "p", claim_pod("data"));
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Unschedulable));
        assert!(node_of(&api, "p").is_empty());
        assert!(scheduled_message(&api, "p").contains("being deleted"));
    }

    #[test]
    fn a_named_volume_must_finish_binding_to_the_claim_before_scheduling() {
        let api = new_api();
        add_node(&api, node("a"));
        api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "external"}, "provisioner": "fixture.csi.example", "volumeBindingMode": "WaitForFirstConsumer"
        })).unwrap();
        let claim = reserve_test_volume(&api, "data", "external", json!({"metadata": {"name": "disk"},
            "spec": {"hostPath": {"path": "/x"}, "storageClassName": "external"}}));
        add_pod(&api, "p", claim_pod("data"));

        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Unschedulable));
        let mut pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        pv["spec"]["claimRef"]["uid"] = json!("old-claim");
        let mut pv = api.update_object("", "persistentvolumes", pv).unwrap();
        util::write_status(&api, "", "persistentvolumeclaims", &claim, json!({"phase": "Bound"})).unwrap();
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Unschedulable));
        assert!(node_of(&api, "p").is_empty());

        pv["spec"]["claimRef"]["uid"] = json!(util::uid(&claim));
        api.update_object("", "persistentvolumes", pv).unwrap();
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "p"), "a");
    }

    #[test]
    fn a_claim_bound_to_a_local_volume_pins_the_node() {
        let api = new_api();
        add_node(&api, node("a"));
        let mut b = node("b");
        b["metadata"]["labels"]["zone"] = json!("z");
        add_node(&api, b);
        let pv = json!({"apiVersion": "v1", "kind": "PersistentVolume", "metadata": {"name": "pv-b"},
            "spec": {"capacity": {"storage": "2Gi"}, "accessModes": ["ReadWriteOnce"], "storageClassName": "local-path", "local": {"path": "/x"},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "zone", "operator": "In", "values": ["z"]},
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["b"]},
                ]}]}}}});
        api.create_object("", "persistentvolumes", None, pv).unwrap();
        api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "local-path", "pv-b")).unwrap();
        local_volume::reconcile_claim(&api, "default", "data").unwrap();
        add_pod(&api, "p", claim_pod("data"));
        schedule(&api, "default", "p").unwrap();
        assert_eq!(node_of(&api, "p"), "b");

        let mut cordoned = api.get_object("", "nodes", "", "b").unwrap();
        cordoned["spec"] = json!({"unschedulable": true});
        api.update_object("", "nodes", cordoned).unwrap();
        add_pod(&api, "q", claim_pod("data"));
        schedule(&api, "default", "q").unwrap();
        assert_eq!(scheduled_message(&api, "q"), "0/2 nodes are available: node is unschedulable, node(s) had volume node affinity conflict.");
    }

    #[test]
    fn unsupported_persistent_volume_source_stays_pending() {
        let api = new_api();
        add_node(&api, node("a"));
        let pv = json!({"apiVersion": "v1", "kind": "PersistentVolume", "metadata": {"name": "nfs"},
            "spec": {"capacity": {"storage": "2Gi"}, "accessModes": ["ReadWriteMany"], "nfs": {"server": "s", "path": "/"}}});
        api.create_object("", "persistentvolumes", None, pv).unwrap();
        api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "", "nfs")).unwrap();
        add_pod(&api, "p", claim_pod("data"));
        local_volume::reconcile_claim(&api, "default", "data").unwrap();
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Unschedulable));
        assert_eq!(scheduled_message(&api, "p"), "persistentvolume has unsupported backing");
        assert_eq!(s(&api.get_object("", "persistentvolumeclaims", "default", "data").unwrap(), "/status/phase"), "Pending");
    }

    #[test]
    fn wait_for_first_consumer_claims_are_provisioned_on_the_chosen_node() {
        let api = new_api();
        let mut n = node("a");
        n["status"]["conditions"] = json!([{"type": "Ready", "status": "False"}]);
        add_node(&api, n);
        add_node(&api, node("b"));
        let sc = json!({"apiVersion": "storage.k8s.io/v1", "kind": "StorageClass", "metadata": {"name": "local"},
            "provisioner": "litek8s.dev/local-path", "reclaimPolicy": "Retain", "volumeBindingMode": "WaitForFirstConsumer"});
        api.create_object("storage.k8s.io", "storageclasses", None, sc).unwrap();
        api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "local", "")).unwrap();
        add_pod(&api, "p", claim_pod("data"));
        schedule(&api, "default", "p").unwrap();
        assert_eq!(node_of(&api, "p"), "b");

        let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        let pv_name = format!("pvc-{}", util::uid(&claim));
        assert_eq!(s(&claim, "/spec/volumeName"), pv_name);
        assert_eq!(s(&claim, "/status/phase"), "Bound");
        assert_eq!(s(&claim, "/status/capacity/storage"), "2Gi");
        assert_eq!(claim.pointer("/metadata/annotations/volume.kubernetes.io~1selected-node"), Some(&json!("b")));
        let pv = api.get_object("", "persistentvolumes", "", &pv_name).unwrap();
        assert_eq!(local_volume::managed_node(&pv), Some("b"));
        assert_eq!(s(&pv, "/spec/persistentVolumeReclaimPolicy"), "Retain");
        assert_eq!(s(&pv, "/spec/claimRef/name"), "data");
        assert_eq!(s(&pv, "/spec/volumeMode"), "Filesystem");
        assert_eq!(s(&pv, "/status/phase"), "Bound");

        provision(&api, &claim, "a").unwrap();
        assert_eq!(api.store().list("", "persistentvolumes", None).0.len(), 1);
        assert_eq!(local_volume::managed_node(&api.get_object("", "persistentvolumes", "", &pv_name).unwrap()), Some("b"));
    }

    #[test]
    fn administrative_reservation_wins_before_delayed_local_provisioning() {
        for class in ["local-path", "missing"] {
            let api = new_api();
            for name in ["a", "b"] {
                add_node(&api, node(name));
            }
            api.create_object("", "persistentvolumes", None, json!({
                "metadata": {"name": "reserved"},
                "spec": {"storageClassName": class, "capacity": {"storage": "2Gi"},
                    "accessModes": ["ReadWriteOnce"], "claimRef": {"namespace": "default", "name": "data"},
                    "local": {"path": "/srv/volumes/data"},
                    "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchFields": [
                        {"key": "metadata.name", "operator": "In", "values": ["b"]},
                    ]}]}},
                },
            })).unwrap();
            api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", class, "")).unwrap();
            add_pod(&api, "p", claim_pod("data"));
            assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Done));
            assert_eq!(node_of(&api, "p"), "b");
            let pvc = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
            let (volumes, _) = api.store().list("", "persistentvolumes", None);
            assert_eq!(volumes.len(), 1);
            assert_eq!(s(&pvc, "/spec/volumeName"), "reserved");
            assert!(local_volume::bound_to(&volumes[0], &pvc));
        }
    }

    #[test]
    fn snapshot_restore_never_falls_back_to_an_empty_bundled_volume() {
        let api = new_api();
        add_node(&api, node("a"));
        let class = json!({"metadata": {"name": "local"},
            "provisioner": "litek8s.dev/local-path", "volumeBindingMode": "WaitForFirstConsumer"});
        api.create_object("storage.k8s.io", "storageclasses", None, class).unwrap();
        let mut claim = pvc("restore", "local", "");
        claim["spec"]["dataSourceRef"] = json!({
            "apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "backup",
        });
        api.create_object("", "persistentvolumeclaims", Some("default"), claim).unwrap();
        add_pod(&api, "restore", claim_pod("restore"));
        assert!(matches!(schedule(&api, "default", "restore").unwrap(), Outcome::Unschedulable));
        assert_eq!(scheduled_message(&api, "restore"), "snapshot restore requires a CSI provisioner");
        assert_eq!(node_of(&api, "restore"), "");
        assert!(api.store().list("", "persistentvolumes", None).0.is_empty());

        let reserved = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "reserved-restore"},
            "spec": {
                "storageClassName": "local", "claimRef": {"name": "restore", "namespace": "default"},
                "capacity": {"storage": "10Gi"}, "accessModes": ["ReadWriteOnce"],
                "hostPath": {"path": "/restored-data"},
            }
        })).unwrap();
        assert!(matches!(schedule(&api, "default", "restore").unwrap(), Outcome::Unschedulable));
        assert_eq!(scheduled_message(&api, "restore"), "snapshot restore requires a CSI provisioner");
        local_volume::reconcile_claim(&api, "default", "restore").unwrap();
        local_volume::reconcile_volume(&api, "reserved-restore").unwrap();
        let claim = api.get_object("", "persistentvolumeclaims", "default", "restore").unwrap();
        assert_eq!(s(&claim, "/status/phase"), "Pending");
        assert!(s(&claim, "/spec/volumeName").is_empty());
        assert!(!local_volume::binding_completed(&claim));
        let pv = api.get_object("", "persistentvolumes", "", "reserved-restore").unwrap();
        assert_eq!(pv.pointer("/spec/claimRef"), reserved.pointer("/spec/claimRef"));
        assert_ne!(s(&pv, "/status/phase"), "Bound");
    }

    fn available_disk(api: &ApiState, name: &str, node: &str, class: &str, pool: &str) {
        api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": name, "labels": {"pool": pool}},
            "spec": {"storageClassName": class, "capacity": {"storage": "2Gi"},
                "accessModes": ["ReadWriteOnce"], "persistentVolumeReclaimPolicy": "Retain",
                "local": {"path": format!("/srv/{name}")},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": [node]},
                ]}]}},
            },
        })).unwrap();
        local_volume::reconcile_volume(api, name).unwrap();
    }

    #[test]
    fn static_disk_matches_a_named_class_without_dynamic_provisioning() {
        for mode in [None, Some("Immediate")] {
            let api = new_api();
            if let Some(mode) = mode {
                api.create_object("storage.k8s.io", "storageclasses", None, json!({
                    "metadata": {"name": "disks"}, "provisioner": "kubernetes.io/no-provisioner", "volumeBindingMode": mode
                })).unwrap();
            }
            add_node(&api, node("a"));
            add_node(&api, node("b"));
            api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "disks", "")).unwrap();
            available_disk(&api, "other", "a", "wrong-class", "data");
            available_disk(&api, "right", "b", "disks", "data");
            local_volume::reconcile_claim(&api, "default", "data").unwrap();
            let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
            let pv = api.get_object("", "persistentvolumes", "", "right").unwrap();
            assert!(local_volume::bound_to(&pv, &claim));
            add_pod(&api, "consumer", claim_pod("data"));
            schedule(&api, "default", "consumer").unwrap();
            assert_eq!(node_of(&api, "consumer"), "b");
        }
    }

    #[test]
    fn delayed_static_disks_must_all_fit_one_node_before_binding() {
        let api = new_api();
        api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "disks"}, "provisioner": "kubernetes.io/no-provisioner", "volumeBindingMode": "WaitForFirstConsumer"
        })).unwrap();
        for name in ["a", "b"] {
            add_node(&api, node(name));
        }
        available_disk(&api, "one", "a", "disks", "gold");
        available_disk(&api, "two", "b", "disks", "gold");
        for name in ["any", "gold"] {
            let mut claim = pvc(name, "disks", "");
            if name == "gold" {
                claim["spec"]["selector"] = json!({"matchLabels": {"pool": "gold"}});
            }
            api.create_object("", "persistentvolumeclaims", Some("default"), claim).unwrap();
            local_volume::reconcile_claim(&api, "default", name).unwrap();
        }
        let get = |name| api.get_object("", "persistentvolumeclaims", "default", name).unwrap();
        assert!(!local_volume::binding_completed(&get("any")));
        assert!(!local_volume::binding_completed(&get("gold")));
        add_pod(&api, "consumer", json!({"containers": [{"name": "c", "image": "x"}], "volumes": [
            {"name": "one", "persistentVolumeClaim": {"claimName": "any"}},
            {"name": "two", "persistentVolumeClaim": {"claimName": "gold"}},
            {"name": "again", "persistentVolumeClaim": {"claimName": "any"}},
        ]}));
        assert!(matches!(schedule(&api, "default", "consumer").unwrap(), Outcome::Unschedulable));
        assert!(!local_volume::binding_completed(&get("any")));
        assert!(!local_volume::binding_completed(&get("gold")));
        available_disk(&api, "three", "b", "disks", "silver");
        assert!(matches!(schedule(&api, "default", "consumer").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "consumer"), "b");
        assert_eq!(s(&get("gold"), "/spec/volumeName"), "two");
        assert_eq!(s(&get("any"), "/spec/volumeName"), "three");
        let volumes = api.store().list("", "persistentvolumes", None).0;
        assert_eq!(volumes.len(), 3);
        assert!(api.get_object("", "persistentvolumes", "", "one").unwrap()["spec"]["claimRef"].is_null());
    }

    #[test]
    fn stale_static_disk_plan_cannot_take_a_reservation_or_partially_bind() {
        let api = new_api();
        api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "disks"}, "provisioner": "kubernetes.io/no-provisioner", "volumeBindingMode": "WaitForFirstConsumer"
        })).unwrap();
        let mut claims = Vec::new();
        for name in ["first", "second"] {
            available_disk(&api, name, "a", "disks", "data");
            claims.push(api.create_object("", "persistentvolumeclaims", Some("default"), pvc(name, "disks", "")).unwrap());
        }
        let disks = local_volume::DelayedVolumes::new(&api, claims);
        assert!(disks.plan(&node("a")).is_some());
        let mut second = api.get_object("", "persistentvolumes", "", "second").unwrap();
        second["spec"]["claimRef"] = json!({"namespace": "default", "name": "other"});
        api.update_object("", "persistentvolumes", second).unwrap();
        assert!(!disks.bind_on_node(&api, &node("a")).unwrap());
        for name in ["first", "second"] {
            let claim = api.get_object("", "persistentvolumeclaims", "default", name).unwrap();
            assert!(!local_volume::binding_completed(&claim));
        }
        let second = api.get_object("", "persistentvolumes", "", "second").unwrap();
        assert_eq!(s(&second, "/spec/claimRef/name"), "other");
    }

    #[test]
    fn claims_without_a_known_storage_class_wait_for_a_static_volume() {
        let api = new_api();
        add_node(&api, node("a"));
        let mut none = pvc("none", "", "");
        none["spec"]["storageClassName"] = json!("");
        api.create_object("", "persistentvolumeclaims", Some("default"), none).unwrap();
        api.create_object("", "persistentvolumeclaims", Some("default"), pvc("unknown", "missing", "")).unwrap();
        add_pod(&api, "p", json!({"containers": [{"name": "c", "image": "x"}], "volumes": [
            {"name": "a", "persistentVolumeClaim": {"claimName": "none"}},
            {"name": "b", "persistentVolumeClaim": {"claimName": "unknown"}},
        ]}));
        assert!(matches!(schedule(&api, "default", "p").unwrap(), Outcome::Unschedulable));
        for c in ["none", "unknown"] {
            assert_eq!(s(&api.get_object("", "persistentvolumeclaims", "default", c).unwrap(), "/spec/volumeName"), "");
        }
        assert!(api.store().list("", "persistentvolumes", None).0.is_empty());
    }

    #[tokio::test]
    async fn unselected_static_backing_blocks_scheduling_and_preemption_until_pv_update() {
        use crate::kube::store::ObjectKey;

        for cpu_full in [true, false] {
            let api = Arc::new(new_api());
            let mut manager = Manager::new(api.clone());
            let mut n = node("a");
            n["status"]["allocatable"]["cpu"] = json!("1");
            add_node(&api, n);
            if cpu_full {
                add_pod(&api, "low", json!({"nodeName": "a", "priority": 0, "containers": [container("1", "1Mi")]}));
            }
            // Simulate an upgraded PV that predates the backing annotation.
            api.store().create(ObjectKey::new("", "persistentvolumes", "", "disk"), json!({
                "apiVersion": "v1", "kind": "PersistentVolume", "metadata": {"name": "disk", "uid": "legacy-pv"},
                "spec": {
                    "local": {"path": "/srv/disk"}, "storageClassName": "local-path",
                    "capacity": {"storage": "2Gi"}, "accessModes": ["ReadWriteOnce"],
                    "persistentVolumeReclaimPolicy": "Retain",
                    "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                        {"key": "kubernetes.io/hostname", "operator": "In", "values": ["a"]},
                    ]}]}},
                },
            })).unwrap();
            api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "local-path", "disk")).unwrap();
            local_volume::reconcile_claim(&api, "default", "data").unwrap();
            let mut pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
            let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
            assert!(local_volume::bound_to(&pv, &claim));
            assert_eq!(local_volume::backing(&pv), Some(local_volume::Backing::UnselectedLocal));

            let mut high = claim_pod("data");
            high["priority"] = json!(10);
            high["containers"] = json!([container("500m", "1Mi")]);
            add_pod(&api, "high", high);
            let key = WorkKey::new(Kind::Schedule, "default", "high");
            manager.reconcile(&key).await;
            assert_eq!(node_of(&api, "high"), "");
            assert!(events(&api, "Preempted").is_empty());
            assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "");
            assert!(manager.unschedulable.contains(&("default".to_owned(), "high".to_owned())));
            assert_eq!(scheduled_message(&api, "high"), "persistentvolume is waiting for local backing selection");
            if cpu_full {
                assert!(!evicted(&api, "low"));
            }

            let rv = api.store().current_rv();
            pv["metadata"]["annotations"][local_volume::LOCAL_BACKING] = json!("declared-path");
            api.update_object("", "persistentvolumes", pv).unwrap();
            let subscription = api.store().subscribe(Some(rv)).unwrap();
            let [event] = subscription.backlog.as_slice() else { panic!("expected one PV update") };
            assert_eq!(event.key.resource, "persistentvolumes");
            manager.observe(event);
            assert!(manager.queue.contains(&key));

            let rv = api.store().current_rv();
            manager.process().await;
            if cpu_full {
                assert!(evicted(&api, "low"));
                assert_eq!(events(&api, "Preempted").len(), 1);
                for event in api.store().subscribe(Some(rv)).unwrap().backlog {
                    manager.observe(&event);
                }
                manager.process().await;
            }
            assert_eq!(node_of(&api, "high"), "a");
        }
    }

    #[tokio::test]
    async fn storage_class_creation_or_update_unblocks_preemption() {
        for class_exists in [false, true] {
            let api = Arc::new(new_api());
            let mut manager = Manager::new(api.clone());
            let mut n = node("a");
            n["status"]["allocatable"]["cpu"] = json!("1");
            add_node(&api, n);
            add_pod(&api, "low", json!({"nodeName": "a", "priority": 0, "containers": [container("1", "1Mi")]}));
            api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "late", "")).unwrap();
            let mut high = claim_pod("data");
            high["priority"] = json!(10);
            high["containers"] = json!([container("500m", "1Mi")]);
            add_pod(&api, "high", high);

            let mut class = json!({"metadata": {"name": "late"}, "provisioner": local_volume::PROVISIONER,
                "volumeBindingMode": "WaitForFirstConsumer"});
            if class_exists {
                class["allowedTopologies"] = json!([{"matchLabelExpressions": [
                    {"key": "kubernetes.io/hostname", "values": ["elsewhere"]},
                ]}]);
                class = api.create_object("storage.k8s.io", "storageclasses", None, class).unwrap();
            }
            let key = WorkKey::new(Kind::Schedule, "default", "high");
            assert!(manager.reconcile(&key).await.is_none());
            assert!(manager.unschedulable.contains(&("default".to_string(), "high".to_string())));
            let reason = if class_exists {
                "0/1 nodes are available: node did not support local provisioning topology."
            } else {
                "storageclass \"late\" not found"
            };
            assert_eq!(scheduled_message(&api, "high"), reason);
            assert!(!evicted(&api, "low"));
            assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "");
            assert!(events(&api, "Preempted").is_empty());
            assert!(api.store().list("", "persistentvolumes", None).0.is_empty());

            let observe_class_change = |manager: &mut Manager, rv| {
                let subscription = api.store().subscribe(Some(rv)).unwrap();
                let [event] = subscription.backlog.as_slice() else { panic!("expected one StorageClass event") };
                assert_eq!(event.key.resource, "storageclasses");
                manager.observe(event);
            };
            let rv = api.store().current_rv();
            api.create_object("storage.k8s.io", "storageclasses", None, json!({
                "metadata": {"name": "unrelated"}, "provisioner": local_volume::PROVISIONER,
            })).unwrap();
            observe_class_change(&mut manager, rv);
            assert!(manager.queue.is_empty());

            let rv = api.store().current_rv();
            class["allowedTopologies"] = json!([]);
            if class_exists {
                api.update_object("storage.k8s.io", "storageclasses", class).unwrap();
            } else {
                api.create_object("storage.k8s.io", "storageclasses", None, class).unwrap();
            }
            observe_class_change(&mut manager, rv);
            assert!(manager.queue.contains(&key));
            let rv = api.store().current_rv();
            manager.process().await;
            assert!(evicted(&api, "low"));
            assert_eq!(events(&api, "Preempted").len(), 1);
            for event in api.store().subscribe(Some(rv)).unwrap().backlog {
                manager.observe(&event);
            }
            manager.process().await;
            assert_eq!(node_of(&api, "high"), "a");
            let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
            let pv = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName")).unwrap();
            assert!(local_volume::bound_to(&pv, &claim));
            assert_eq!(local_volume::managed_node(&pv), Some("a"));
        }
    }

    #[tokio::test]
    async fn storage_class_update_requeues_a_topology_blocked_pod() {
        let api = Arc::new(new_api());
        let mut manager = Manager::new(api.clone());
        for (name, zone) in [("a", "east"), ("b", "west")] {
            let mut candidate = zoned_node(name, zone);
            candidate["metadata"]["labels"]["kubernetes.io/hostname"] = json!(name);
            add_node(&api, candidate);
        }
        add_spread_pod(&api, "peer", json!({
            "nodeName": "a", "containers": [container("100m", "1Mi")],
        }));
        let mut class = api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "zonal"}, "provisioner": local_volume::PROVISIONER,
            "volumeBindingMode": "WaitForFirstConsumer",
            "allowedTopologies": [{"matchLabelExpressions": [
                {"key": "topology.kubernetes.io/zone", "values": ["east"]},
            ]}],
        })).unwrap();
        api.create_object("", "persistentvolumeclaims", Some("default"), pvc("data", "zonal", "")).unwrap();
        let mut waiting = claim_pod("data");
        waiting["containers"] = json!([container("100m", "1Mi")]);
        waiting["topologySpreadConstraints"] = json!([spread_rule("DoNotSchedule")]);
        add_spread_pod(&api, "waiting", waiting);

        let key = WorkKey::new(Kind::Schedule, "default", "waiting");
        assert!(manager.reconcile(&key).await.is_none());
        assert!(manager.topology_blocked.contains(&("default".into(), "waiting".into())), "{}", scheduled_message(&api, "waiting"));
        assert_eq!(node_of(&api, "waiting"), "");

        let rv = api.store().current_rv();
        class["allowedTopologies"][0]["matchLabelExpressions"][0]["values"] = json!(["east", "west"]);
        api.update_object("storage.k8s.io", "storageclasses", class).unwrap();
        let changes = api.store().subscribe(Some(rv)).unwrap();
        let [event] = changes.backlog.as_slice() else { panic!("expected only the StorageClass update") };
        manager.observe(event);
        assert!(manager.queue.contains(&key));
        manager.process().await;
        assert_eq!(node_of(&api, "waiting"), "b");
        let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        let volume = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName")).unwrap();
        assert_eq!(local_volume::managed_node(&volume), Some("b"));
    }

    #[test]
    fn a_higher_priority_pod_preempts_the_lowest_priority_pods() {
        let api = new_api();
        let mut n = node("a");
        n["status"]["allocatable"]["cpu"] = json!("1");
        add_node(&api, n);
        add_pod(&api, "low", json!({"nodeName": "a", "priority": 1, "containers": [container("500m", "1Mi")]}));
        add_pod(&api, "lower", json!({"nodeName": "a", "priority": 0, "containers": [container("500m", "1Mi")]}));
        add_pod(&api, "high", json!({"priority": 10, "containers": [container("500m", "1Mi")]}));
        assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::Unschedulable));
        assert!(evicted(&api, "lower"));
        assert!(!evicted(&api, "low"));
        let lower = get_pod(&api, "lower").unwrap();
        assert_eq!(s(util::condition(&lower, "DisruptionTarget").unwrap(), "/reason"), "PreemptionByScheduler");
        assert_eq!(events(&api, "Preempted").len(), 1);
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "a");
        schedule(&api, "default", "high").unwrap();
        assert!(!evicted(&api, "low"));
        assert_eq!(events(&api, "Preempted").len(), 1);
    }

    #[test]
    fn replica_replacements_yield_resources_to_the_nominated_preemptor() {
        let api = new_api();
        let mut worker = node("a");
        worker["status"]["allocatable"]["example.com/fakecpu"] = json!("1000");
        add_node(&api, worker);
        let pod_spec = |priority, quantity: &str| json!({
            "priority": priority,
            "containers": [{"name": "c", "image": "x", "resources": {
                "requests": {"example.com/fakecpu": quantity},
                "limits": {"example.com/fakecpu": quantity},
            }}],
        });
        for (name, priority, quantity) in [("first", 1, "200"), ("second", 2, "300"), ("third", 3, "450")] {
            let mut spec = pod_spec(priority, quantity);
            spec["nodeName"] = json!("a");
            add_pod(&api, name, spec);
        }
        add_pod(&api, "preemptor", pod_spec(4, "500"));
        schedule(&api, "default", "preemptor").unwrap();
        assert_eq!(s(&get_pod(&api, "preemptor").unwrap(), "/status/nominatedNodeName"), "a");
        assert!(!evicted(&api, "third"));

        for (victim, replacement, priority, quantity) in [
            ("first", "first-next", 1, "200"), ("second", "second-next", 2, "300"),
        ] {
            assert!(evicted(&api, victim));
            api.store().delete(&crate::kube::store::ObjectKey::new("", "pods", "default", victim), None).unwrap();
            add_pod(&api, replacement, pod_spec(priority, quantity));
        }
        for replacement in ["first-next", "second-next"] {
            schedule(&api, "default", replacement).unwrap();
            assert_eq!(node_of(&api, replacement), "");
        }
        schedule(&api, "default", "preemptor").unwrap();
        assert_eq!(node_of(&api, "preemptor"), "a");
        assert_eq!(events(&api, "Preempted").len(), 2);
    }

    #[test]
    fn preemption_respects_equal_priority_nominations() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "occupant", json!({"nodeName": "a", "priority": 1, "containers": [container("1500m", "1Mi")]}));
        add_pod(&api, "nominee", json!({"priority": 4, "containers": [container("1500m", "1Mi")]}));
        let nominee = get_pod(&api, "nominee").unwrap();
        util::write_status(&api, "", "pods", &nominee, json!({"nominatedNodeName": "a"})).unwrap();

        add_pod(&api, "equal", json!({"priority": 4, "containers": [container("1", "1Mi")]}));
        schedule(&api, "default", "equal").unwrap();
        assert_eq!(node_of(&api, "equal"), "");
        assert!(!evicted(&api, "occupant"));

        add_pod(&api, "higher", json!({"priority": 5, "containers": [container("1", "1Mi")]}));
        schedule(&api, "default", "higher").unwrap();
        assert!(evicted(&api, "occupant"));
        assert_eq!(s(&get_pod(&api, "higher").unwrap(), "/status/nominatedNodeName"), "a");
    }

    #[test]
    fn deleting_claim_releases_the_pods_nomination() {
        let api = new_api();
        add_node(&api, node("a"));
        let mut claim = pvc("data", "local-path", "");
        claim["metadata"]["finalizers"] = json!(["example.com/hold"]);
        api.create_object("", "persistentvolumeclaims", Some("default"), claim).unwrap();
        add_pod(&api, "nominee", json!({
            "priority": 4, "containers": [container("2", "1Mi")],
            "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}],
        }));
        let nominee = get_pod(&api, "nominee").unwrap();
        util::write_status(&api, "", "pods", &nominee, json!({"nominatedNodeName": "a"})).unwrap();
        add_pod(&api, "waiting", json!({"priority": 1, "containers": [container("1", "1Mi")]}));
        schedule(&api, "default", "waiting").unwrap();
        assert_eq!(node_of(&api, "waiting"), "");

        api.delete_named("", "persistentvolumeclaims", "default", "data").unwrap();
        let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        assert!(util::is_deleting(&claim));
        schedule(&api, "default", "nominee").unwrap();
        let nominee = get_pod(&api, "nominee").unwrap();
        assert_eq!(nominated_node(&api, &nominee), None);
        assert_eq!(scheduled_message(&api, "nominee"), "persistentvolumeclaim is being deleted");
        schedule(&api, "default", "waiting").unwrap();
        assert_eq!(node_of(&api, "waiting"), "a");
    }

    #[tokio::test]
    async fn binding_on_another_node_requeues_a_waiter_blocked_by_nomination() {
        let api = Arc::new(new_api());
        add_node(&api, node("a"));
        add_node(&api, node("b"));
        add_pod(&api, "nominee", json!({"priority": 4, "containers": [container("2", "1Mi")]}));
        let nominee = get_pod(&api, "nominee").unwrap();
        util::write_status(&api, "", "pods", &nominee, json!({"nominatedNodeName": "a"})).unwrap();
        add_pod(&api, "waiting", json!({
            "priority": 1, "nodeSelector": {"kubernetes.io/hostname": "a"}, "containers": [container("1", "1Mi")],
        }));

        let mut manager = Manager::new(api.clone());
        let waiting = WorkKey::new(Kind::Schedule, "default", "waiting");
        assert!(manager.reconcile(&waiting).await.is_none());
        assert!(manager.unschedulable.contains(&("default".into(), "waiting".into())));
        assert_eq!(node_of(&api, "waiting"), "");
        let rv = api.store().current_rv();
        api.bind_scheduled_pod(get_pod(&api, "nominee").unwrap(), "b").unwrap();
        let changes = api.store().subscribe(Some(rv)).unwrap();
        let [event] = changes.backlog.as_slice() else { panic!("expected only the Pod binding") };
        manager.observe(event);
        assert!(manager.queue.contains(&waiting));
        manager.process().await;
        assert_eq!(node_of(&api, "waiting"), "a");
    }

    #[test]
    fn preemption_retries_from_fresh_state_after_a_victim_status_conflict() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "victim", json!({"nodeName": "a", "priority": 0, "containers": [container("2", "1Mi")]}));
        add_pod(&api, "high", json!({"priority": 10, "containers": [container("1", "1Mi")]}));
        let victim = get_pod(&api, "victim").unwrap();
        let high = get_pod(&api, "high").unwrap();
        let placements = PodPlacements { assigned: PodsByNode::from([("a", vec![&victim])]), ..Default::default() };
        util::write_status(&api, "", "pods", &victim, json!({"phase": "Running"})).unwrap();

        let err = preempt(&api, &high, &[node("a")], &placements, |_| true, None, None).unwrap_err();
        assert!(err.is_conflict());
        let current = get_pod(&api, "victim").unwrap();
        assert!(!util::is_deleting(&current));
        assert!(util::condition(&current, "DisruptionTarget").is_none());
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "");
        assert!(events(&api, "Preempted").is_empty());

        schedule(&api, "default", "high").unwrap();
        let victim = get_pod(&api, "victim").unwrap();
        assert!(util::is_deleting(&victim));
        assert_eq!(s(&victim, "/status/phase"), "Running");
        assert_eq!(s(util::condition(&victim, "DisruptionTarget").unwrap(), "/reason"), "PreemptionByScheduler");
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "a");
        assert_eq!(events(&api, "Preempted").len(), 1);
    }

    #[test]
    fn preemption_does_not_delete_a_replacement_victim() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "high", json!({"priority": 10, "containers": [container("1", "1Mi")]}));
        let spec = json!({"nodeName": "a", "priority": 0, "terminationGracePeriodSeconds": 0,
            "containers": [container("2", "1Mi")]});
        add_pod(&api, "victim", spec.clone());
        let victim = get_pod(&api, "victim").unwrap();
        let mut marked = victim.clone();
        let mut conditions = util::conditions_of(&victim);
        util::set_condition(&mut conditions, "DisruptionTarget", "True", "PreemptionByScheduler",
            "default-scheduler: preempting to accommodate a higher priority pod");
        marked["status"]["conditions"] = json!(conditions);
        let marked = api.update_status("", "pods", marked).unwrap();
        api.delete_named("", "pods", "default", "victim").unwrap();
        add_pod(&api, "victim", spec);
        let replacement = get_pod(&api, "victim").unwrap();
        let high = get_pod(&api, "high").unwrap();

        // With the original snapshot the status write conflicts. With the
        // marked snapshot it is a no-op and the deletion must check the UID.
        for stale in [victim, marked] {
            let placements = PodPlacements { assigned: PodsByNode::from([("a", vec![&stale])]), ..Default::default() };
            let err = preempt(&api, &high, &[node("a")], &placements, |_| true, None, None).unwrap_err();
            assert!(err.is_conflict());
            assert_eq!(get_pod(&api, "victim").unwrap(), replacement);
            assert!(events(&api, "Preempted").is_empty());
        }
    }

    #[test]
    fn missing_preemption_victim_does_not_leave_a_nomination() {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "high", json!({"priority": 10, "containers": [container("1", "1Mi")]}));
        add_pod(&api, "victim", json!({"nodeName": "a", "priority": 0, "terminationGracePeriodSeconds": 0,
            "containers": [container("2", "1Mi")]}));
        let high = get_pod(&api, "high").unwrap();
        let victim = get_pod(&api, "victim").unwrap();
        api.delete_named("", "pods", "default", "victim").unwrap();

        let placements = PodPlacements { assigned: PodsByNode::from([("a", vec![&victim])]), ..Default::default() };
        let error = preempt(&api, &high, &[node("a")], &placements, |_| true, None, None).unwrap_err();
        assert!(error.is_not_found());
        assert!(events(&api, "Preempted").is_empty());
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "");
        assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "high"), "a");
    }

    #[test]
    fn a_custom_daemonset_owner_does_not_bypass_node_readiness() {
        let api = new_api();
        let mut n = node("a");
        n["status"]["conditions"] = json!([{"type": "Ready", "status": "False"}]);
        add_node(&api, n);
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "custom-agent", "ownerReferences": [{
                "apiVersion": "example.com/v1", "kind": "DaemonSet", "name": "custom", "uid": "custom-owner", "controller": true
            }]},
            "spec": {"containers": [container("1", "1Mi")]},
        })).unwrap();
        assert!(matches!(schedule(&api, "default", "custom-agent").unwrap(), Outcome::Unschedulable));
        assert_eq!(node_of(&api, "custom-agent"), "");
    }

    #[test]
    fn no_preemption_when_never_or_nothing_lower_frees_enough() {
        let api = new_api();
        let mut n = node("a");
        n["status"]["allocatable"]["cpu"] = json!("1");
        add_node(&api, n);
        add_pod(&api, "low", json!({"nodeName": "a", "priority": 1, "containers": [container("600m", "1Mi")]}));
        add_pod(&api, "peer", json!({"nodeName": "a", "priority": 10, "containers": [container("400m", "1Mi")]}));
        add_pod(&api, "never", json!({"priority": 10, "preemptionPolicy": "Never", "containers": [container("500m", "1Mi")]}));
        schedule(&api, "default", "never").unwrap();
        assert!(!evicted(&api, "low"));
        add_pod(&api, "huge", json!({"priority": 10, "containers": [container("700m", "1Mi")]}));
        schedule(&api, "default", "huge").unwrap();
        let huge = get_pod(&api, "huge").unwrap();
        let mut status = huge["status"].clone();
        status["nominatedNodeName"] = json!("a");
        util::write_status(&api, "", "pods", &huge, status).unwrap();

        assert!(matches!(schedule(&api, "default", "huge").unwrap(), Outcome::Unschedulable));
        assert!(!evicted(&api, "low"));
        assert_eq!(s(&get_pod(&api, "huge").unwrap(), "/status/nominatedNodeName"), "");
        assert!(events(&api, "Preempted").is_empty());
    }

    #[test]
    fn preemption_does_not_clear_a_replacement_preemptors_nomination() {
        let api = new_api();
        let spec = json!({"priority": 10, "containers": [container("3", "1Mi")]});
        add_pod(&api, "high", spec.clone());
        let mut original = get_pod(&api, "high").unwrap();
        original["status"]["nominatedNodeName"] = json!("a");
        let original = api.update_status("", "pods", original).unwrap();
        api.delete_named("", "pods", "default", "high").unwrap();
        add_pod(&api, "high", spec);
        let mut replacement = get_pod(&api, "high").unwrap();
        replacement["status"]["nominatedNodeName"] = json!("b");
        let replacement = api.update_status("", "pods", replacement).unwrap();

        let err = preempt(&api, &original, &[node("a")], &PodPlacements::default(), |_| true, None, None).unwrap_err();
        assert!(err.is_conflict());
        assert_eq!(get_pod(&api, "high").unwrap(), replacement);
    }

    #[test]
    fn preemption_can_remove_a_local_anti_affinity_blocker_and_reprieve_other_pods() {
        for reverse in [false, true] {
            let api = new_api();
            let mut n = node("a");
            n["metadata"]["labels"] = json!({"kubernetes.io/hostname": "a"});
            add_node(&api, n);
            let anti = json!({"podAntiAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                "topologyKey": "kubernetes.io/hostname", "labelSelector": {"matchLabels": {"matches": "yes"}}
            }]}});
            let (labeled, constrained) = if reverse { ("high", "blocker") } else { ("blocker", "high") };
            let place = |name: &str, priority: i64, node: &str| {
                let mut metadata = json!({"name": name});
                if name == labeled {
                    metadata["labels"] = json!({"matches": "yes"});
                }
                let mut spec = json!({"priority": priority, "containers": [container("100m", "1Mi")]});
                if !node.is_empty() {
                    spec["nodeName"] = json!(node);
                }
                if name == constrained {
                    spec["affinity"] = anti.clone();
                }
                api.create_object("", "pods", Some("default"), json!({"metadata": metadata, "spec": spec})).unwrap();
            };
            place("free-to-stay", 0, "a");
            place("blocker", 1, "a");
            place("high", 10, "");

            assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::PlacementBlocked { affinity: true, .. }));
            assert!(evicted(&api, "blocker"));
            assert!(!evicted(&api, "free-to-stay"));
            assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "a");
        }
    }

    #[test]
    fn preemption_preserves_required_affinity_and_cannot_evict_remote_blockers() {
        for remote_blocker in [false, true] {
            let api = new_api();
            for name in ["a", "b"] {
                let mut n = node(name);
                n["metadata"]["labels"] = json!({"zone": "east", "kubernetes.io/hostname": name});
                n["status"]["allocatable"]["cpu"] = json!("1");
                add_node(&api, n);
            }
            let peer_node = if remote_blocker { "b" } else { "a" };
            api.create_object("", "pods", Some("default"), json!({"metadata": {"name": "peer", "labels": {"app": "peer"}},
                "spec": {"nodeName": peer_node, "priority": 1, "containers": [container("100m", "1Mi")]}})).unwrap();
            add_pod(&api, "loader", json!({"nodeName": "a", "priority": 0, "containers": [container("900m", "1Mi")]}));
            let rule = if remote_blocker { "podAntiAffinity" } else { "podAffinity" };
            add_pod(&api, "high", json!({"priority": 10, "nodeSelector": {"kubernetes.io/hostname": "a"},
                "containers": [container("500m", "1Mi")],
                "affinity": {rule: {"requiredDuringSchedulingIgnoredDuringExecution": [{
                    "topologyKey": "zone", "labelSelector": {"matchLabels": {"app": "peer"}}
                }]}}
            }));
            schedule(&api, "default", "high").unwrap();
            assert_eq!(node_of(&api, "high"), "");
            assert!(!evicted(&api, "peer") && !evicted(&api, "loader"));
            assert!(events(&api, "Preempted").is_empty());
        }
    }

    #[test]
    fn combined_affinity_and_spread_preferences_use_both_scores() {
        let api = new_api();
        for name in ["a", "b", "c"] {
            let mut candidate = node(name);
            candidate["metadata"]["labels"] = json!({"zone": name});
            add_node(&api, candidate);
        }
        for (value, nodes) in [
            ("anchor", &["a", "a", "a", "a", "b"][..]),
            ("spread", &["a", "a"][..]),
        ] {
            for (index, node) in nodes.iter().enumerate() {
                api.create_object("", "pods", Some("default"), json!({
                    "metadata": {"name": format!("{value}-{index}"), "labels": {"app": value}},
                    "spec": {"nodeName": node, "containers": [container("100m", "1Mi")]}
                })).unwrap();
            }
        }
        add_pod(&api, "combined", json!({
            "containers": [container("100m", "1Mi")],
            "affinity": {"podAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{
                "weight": 100,
                "podAffinityTerm": {"topologyKey": "zone", "labelSelector": {"matchLabels": {"app": "anchor"}}}
            }]}},
            "topologySpreadConstraints": [{
                "maxSkew": 1, "topologyKey": "zone", "whenUnsatisfiable": "ScheduleAnyway",
                "labelSelector": {"matchLabels": {"app": "spread"}}
            }]
        }));
        schedule(&api, "default", "combined").unwrap();
        // Affinity alone prefers a. Spread alone ties b and c and picks c by load.
        assert_eq!(node_of(&api, "combined"), "b");
    }

    #[test]
    fn preemption_applies_both_hard_filters_to_the_same_victims() {
        let api = new_api();
        let mut candidate = node("a");
        candidate["metadata"]["labels"] = json!({"zone": "a"});
        add_node(&api, candidate);
        for (name, label) in [("anti-blocker", "avoid"), ("spread-blocker", "spread"), ("reprieved", "other")] {
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name, "labels": {"app": label}},
                "spec": {"nodeName": "a", "priority": 1, "containers": [container("100m", "1Mi")]}
            })).unwrap();
        }
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "high", "labels": {"app": "spread"}},
            "spec": {
                "priority": 10, "containers": [container("100m", "1Mi")],
                "affinity": {"podAntiAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                    "topologyKey": "zone", "labelSelector": {"matchLabels": {"app": "avoid"}}
                }]}},
                "topologySpreadConstraints": [{
                    "maxSkew": 1, "minDomains": 2, "topologyKey": "zone",
                    "whenUnsatisfiable": "DoNotSchedule", "labelSelector": {"matchLabels": {"app": "spread"}}
                }]
            }
        })).unwrap();
        assert!(matches!(schedule(&api, "default", "high").unwrap(),
                         Outcome::PlacementBlocked { topology: true, affinity: true }));
        assert!(evicted(&api, "anti-blocker") && evicted(&api, "spread-blocker"));
        assert!(!evicted(&api, "reprieved"));
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "a");
    }

    #[test]
    fn preemption_does_not_delete_a_completed_pod_counted_by_spread() {
        let api = new_api();
        for (name, zone) in [("a", "east"), ("b", "west")] {
            let mut n = node(name);
            n["metadata"]["labels"] = json!({
                "topology.kubernetes.io/zone": zone,
                "kubernetes.io/hostname": name,
            });
            add_node(&api, n);
        }
        add_spread_pod(&api, "east-live", json!({"nodeName": "a", "priority": 50, "containers": [container("100m", "1Mi")]}));
        add_spread_pod(&api, "west-live", json!({"nodeName": "b", "priority": 50, "containers": [container("100m", "1Mi")]}));
        add_spread_pod(&api, "east-done", json!({"nodeName": "a", "priority": 0, "containers": [container("100m", "1Mi")]}));
        let done = get_pod(&api, "east-done").unwrap();
        util::write_status(&api, "", "pods", &done, json!({"phase": "Succeeded"})).unwrap();
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "anchor", "labels": {"app": "anchor"}},
            "spec": {"nodeName": "a", "priority": 50, "containers": [container("100m", "1Mi")]},
        })).unwrap();
        add_spread_pod(&api, "high", json!({
            "priority": 10,
            "nodeSelector": {"kubernetes.io/hostname": "a"},
            "containers": [container("100m", "1Mi")],
            "affinity": {"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                "topologyKey": "topology.kubernetes.io/zone",
                "labelSelector": {"matchLabels": {"app": "anchor"}},
            }]}},
            "topologySpreadConstraints": [spread_rule("DoNotSchedule")],
        }));
        schedule(&api, "default", "high").unwrap();
        assert!(!evicted(&api, "east-done"));
        assert_eq!(node_of(&api, "high"), "a");
    }

    fn taint_node(api: &ApiState, taints: Value) {
        let mut n = node("a");
        n["spec"] = json!({"taints": taints});
        add_node(api, n);
    }

    #[test]
    fn evict_for_taints_ignores_missing_nodes_and_other_effects() {
        let api = new_api();
        assert_eq!(evict_for_taints(&api, "nope").unwrap(), None);
        taint_node(&api, json!([{"key": "k", "effect": "NoSchedule"}]));
        add_pod(&api, "p", json!({"nodeName": "a", "containers": [{"name": "c", "image": "x"}]}));
        assert_eq!(evict_for_taints(&api, "a").unwrap(), None);
        assert!(!evicted(&api, "p"));
    }

    #[test]
    fn no_execute_taints_evict_untolerated_pods_now() {
        let api = new_api();
        taint_node(&api, json!([{"key": "k", "value": "v", "effect": "NoExecute"}]));
        add_pod(&api, "plain", json!({"nodeName": "a", "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "forever", json!({"nodeName": "a", "tolerations": [{"key": "k", "operator": "Exists"}], "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "elsewhere", json!({"nodeName": "b", "containers": [{"name": "c", "image": "x"}]}));
        assert_eq!(evict_for_taints(&api, "a").unwrap(), None);
        assert!(evicted(&api, "plain"));
        let plain = get_pod(&api, "plain").unwrap();
        assert_eq!(s(util::condition(&plain, "DisruptionTarget").unwrap(), "/reason"), "DeletionByTaintManager");
        assert_eq!(events(&api, "TaintManagerEviction").len(), 1);
        assert!(!evicted(&api, "forever"));
        assert!(!evicted(&api, "elsewhere"));
    }

    #[test]
    fn toleration_seconds_delay_eviction_from_when_the_taint_was_added() {
        let api = new_api();
        let long_ago = util::rfc3339(util::now() - chrono::Duration::seconds(600));
        let just_now = util::rfc3339(util::now());
        taint_node(&api, json!([
            {"key": "old", "effect": "NoExecute", "timeAdded": long_ago},
            {"key": "new", "effect": "NoExecute", "timeAdded": just_now},
        ]));
        let tol = |key: &str, secs: i64| json!({"key": key, "operator": "Exists", "effect": "NoExecute", "tolerationSeconds": secs});
        add_pod(&api, "expired", json!({"nodeName": "a", "tolerations": [tol("old", 300), tol("new", 3600)], "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "waiting", json!({"nodeName": "a", "tolerations": [tol("old", 3600), tol("new", 300), {"key": "new", "operator": "Exists"}],
            "containers": [{"name": "c", "image": "x"}]}));
        add_pod(&api, "later", json!({"nodeName": "a", "tolerations": [tol("old", 7200), {"key": "new", "operator": "Exists"}],
            "containers": [{"name": "c", "image": "x"}]}));
        let requeue = evict_for_taints(&api, "a").unwrap().expect("a requeue for the waiting pod");
        assert!(evicted(&api, "expired"));
        assert!(!evicted(&api, "waiting"));
        assert!(!evicted(&api, "later"));
        assert!(requeue <= std::time::Duration::from_secs(300) && requeue >= std::time::Duration::from_secs(298), "{requeue:?}");
    }
}
