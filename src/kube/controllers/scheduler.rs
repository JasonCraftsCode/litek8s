//! The scheduler: bind each pending pod to a Node (`spec.nodeName`).
//!
//! Filters: node Ready and schedulable, taints tolerated, `nodeSelector` and
//! required node affinity, host ports, cpu/memory/storage/pod-count requests fitting allocatable,
//! bound volume placement, required inter-pod affinity and anti-affinity, and
//! hard topology spread. Prefer nodes with the bound CSI drivers installed.
//! Rank candidates by their combined preference score,
//! then by owner replica count, requested CPU load, and total Pod count.
//! WaitForFirstConsumer claims are provisioned on the selected node.

mod affinity;
mod capacity;
mod topology;
mod volume_limits;

use std::cmp::Ordering;
use std::collections::HashMap;

use hyper::StatusCode;
use serde_json::{Value, json};

use super::local_volume;
use super::util::{self, s};
use crate::integrations::Scheduler;
use crate::kube::{agent::MICROVM_NODE_LABEL, defaults::DEFAULT_SCHEDULER, microvm_shared, quantity, resources};
use crate::kube::server::{ApiError, ApiState};
use crate::kube::store::ObjectKey;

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
    /// Every assigned user of the incoming Pod's ReadWriteOncePod claims.
    exclusive_users: Vec<&'a Value>,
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

/// Device plugin resources share the same overlap and overhead rules as CPU.
pub(crate) fn extended_requests(spec: &Value) -> Vec<(String, i128)> {
    let mut names = Vec::new();
    let mut add = |name: &String| {
        if !matches!(name.as_str(), "cpu" | "memory" | "ephemeral-storage")
            && !name.starts_with("hugepages-") && !names.contains(name)
        {
            names.push(name.clone());
        }
    };
    for field in ["containers", "initContainers"] {
        for c in spec[field].as_array().into_iter().flatten() {
            for kind in ["requests", "limits"] {
                for (name, _) in c["resources"][kind].as_object().into_iter().flatten() {
                    add(name);
                }
            }
        }
    }
    for (name, _) in spec["overhead"].as_object().into_iter().flatten() {
        add(name);
    }
    names.into_iter().filter_map(|name| {
        let amount = extra_request(spec, &name);
        (amount > 0).then_some((name, amount))
    }).collect()
}

fn extra_request(spec: &Value, resource: &str) -> i128 {
    let nanos = resources::request_nanos(spec, resource);
    if resource == "ephemeral-storage" {
        resources::milli_units(nanos)
    } else {
        resources::units(nanos).saturating_mul(1000)
    }
}

pub(crate) fn pod_requests(spec: &Value) -> (i128, i128) {
    let cpu = resources::milli_units(resources::request_nanos(spec, "cpu"));
    let memory = resources::units(resources::request_nanos(spec, "memory"));
    (cpu, memory)
}

fn accounted_pod_requests(pod: &Value, include_desired: bool) -> (i128, i128) {
    // An impossible request must not starve other Pods. Retain both the
    // grant and the actuated usage, and reserve a new generation immediately.
    let include_desired = include_desired && !util::condition(pod, "PodResizePending").is_some_and(|c| {
        c["status"] == "True" && c["reason"] == "Infeasible"
            && c.get("observedGeneration").is_none_or(|g| *g == pod["metadata"]["generation"])
    });
    let cpu = resources::resident(pod, "cpu", include_desired);
    let memory = resources::units(resources::resident_nanos(pod, "memory", include_desired));
    (cpu, memory)
}

pub(crate) fn allocated_pod_requests(pod: &Value) -> (i128, i128) {
    accounted_pod_requests(pod, false)
}

/// In-place growth of a process Pod must leave fixed VM cgroups intact.
/// Include idle groups and charge each live group only once, even before its
/// first heartbeat reports the VM to the server.
pub(crate) fn allocated_host_requests<'a>(node: &Value, peers: impl Iterator<Item = &'a Value>) -> Result<(i128, i128), String> {
    let bundled = bundled_node(node);
    let mut groups = microvm_shared::reservations(node)?;
    let (mut cpu, mut memory) = (0i128, 0i128);
    for pod in peers {
        if let Some(uid) = microvm_shared::class_uid(pod).as_str() {
            reserve_group(&mut groups, uid, microvm_shared::pod_budget(pod)?)?;
            continue;
        }
        let (c, m) = host_requests(bundled, pod, allocated_pod_requests(pod))?;
        cpu = cpu.saturating_add(c);
        memory = memory.saturating_add(m);
    }
    Ok(with_group_reservations(cpu, memory, &groups))
}

fn with_group_reservations(mut cpu: i128, mut memory: i128, groups: &microvm_shared::Reservations) -> (i128, i128) {
    for budget in groups.values() {
        cpu = cpu.saturating_add(i128::from(budget.cpu_milli));
        memory = memory.saturating_add(i128::from(budget.memory_bytes));
    }
    (cpu, memory)
}

pub(super) fn released_resources(old: &Value, new: &Value) -> bool {
    let (cpu, mem) = accounted_pod_requests(old, true);
    let (now_cpu, now_mem) = accounted_pod_requests(new, true);
    now_cpu < cpu || now_mem < mem
}

pub(crate) fn pressure(node: &Value) -> Option<&'static str> {
    ["MemoryPressure", "DiskPressure", "PIDPressure"].into_iter().find(|kind| util::condition_true(node, kind))
}

// External CRI installations can use the same handler name for a different
// runtime. Keep their ordinary Kubernetes requests and overhead unchanged.
pub(crate) fn bundled_node(node: &Value) -> bool {
    let runtime = s(node, "/status/nodeInfo/containerRuntimeVersion");
    runtime.starts_with("crun://") || (runtime.is_empty() && node["metadata"]["labels"][MICROVM_NODE_LABEL] == "true")
}

fn host_requests(bundled: bool, pod: &Value, requests: (i128, i128)) -> Result<(i128, i128), String> {
    if !bundled || !microvm_shared::dedicated(pod) {
        return Ok(requests);
    }
    let budget = crate::kube::agent::runtime::VmBudget::dedicated(&pod["spec"])
        .map_err(|_| "dedicated microVM budget exceeds supported size")?;
    Ok((requests.0.max(budget.host_cpu_milli.into()), requests.1.max(budget.host_memory_bytes.into())))
}

/// Fit the incoming Pod against the same set of resources during ranking,
/// victim simulation and assignment. Only score CPU from actual residents.
struct Demand<'p> {
    pod: &'p Value,
    ports: Vec<util::HostPort<'p>>,
    cpu: i128,
    memory: i128,
    storage: i128,
    extended: Vec<(String, i128)>,
    shared: Option<SharedDemand>,
}

/// Conservative snapshot check for the maintenance client. The live
/// scheduler still owns placement. A shared VM requires live class state.
pub(crate) fn replacement_fits(pod: &Value, node: &Value, residents: &[&Value]) -> bool {
    if node["spec"]["unschedulable"] == true || !microvm_shared::class_uid(pod).is_null()
        || node_fits_constraints(&pod["spec"], node, false).is_err()
    {
        return false;
    }
    Demand::from_spec(pod, None).fit(node, residents.iter().copied(), std::iter::empty(), std::iter::empty()).is_ok()
}

impl<'p> Demand<'p> {
    fn new(api: &ApiState, pod: &'p Value) -> Result<Self, String> {
        Ok(Self::from_spec(pod, SharedDemand::load(api, pod)?))
    }

    fn from_spec(pod: &'p Value, shared: Option<SharedDemand>) -> Self {
        let spec = &pod["spec"];
        let (cpu, memory) = pod_requests(spec);
        Self {
            pod, ports: util::host_ports(pod).collect(), cpu, memory,
            storage: extra_request(spec, "ephemeral-storage"), extended: extended_requests(spec), shared,
        }
    }

    fn fit<'a>(
        &self,
        node: &Value,
        active: impl Iterator<Item = &'a Value> + Clone,
        draining: impl Iterator<Item = &'a Value> + Clone,
        binding_nominations: impl Iterator<Item = &'a Value> + Clone,
    ) -> Result<f64, String> {
        if !self.ports.is_empty()
            && active.clone().chain(draining.clone()).chain(binding_nominations.clone())
                .flat_map(util::host_ports).any(|held| self.ports.iter().any(|wanted| held.conflicts(wanted)))
        {
            return Err("node(s) didn't have free ports for the requested pod ports".into());
        }
        let mut groups = microvm_shared::reservations(node)?;
        if let Some(shared) = &self.shared {
            shared.fit(node, active.clone().chain(draining.clone()).chain(binding_nominations.clone()))?;
            reserve_group(&mut groups, &shared.class_uid, shared.host_budget)?;
        }
        let alloc = |name: &str| node["status"]["allocatable"].get(name).and_then(quantity::milli_of);
        // A member uses its group's workload pool. Do not charge its requests
        // again on top of the group's host cgroup reservation.
        let bundled = bundled_node(node);
        let (mut cpu, mut memory) = if self.shared.is_some() {
            (0, 0)
        } else {
            host_requests(bundled, self.pod, (self.cpu, self.memory))?
        };
        let mut count = 1;
        let mut score_cpu = cpu;
        let mut nominated_groups = microvm_shared::Reservations::new();
        for pod in active.clone() {
            count += 1;
            if let Some(uid) = microvm_shared::class_uid(pod).as_str() {
                let reservations = if s(pod, "/spec/nodeName").is_empty() { &mut nominated_groups } else { &mut groups };
                reserve_group(reservations, uid, microvm_shared::pod_budget(pod)?)?;
                continue;
            }
            let (c, m) = host_requests(bundled, pod, accounted_pod_requests(pod, true))?;
            cpu = cpu.saturating_add(c);
            memory = memory.saturating_add(m);
            if !s(pod, "/spec/nodeName").is_empty() {
                score_cpu = score_cpu.saturating_add(c);
            }
        }
        for pod in draining.clone() {
            if let Some(uid) = microvm_shared::class_uid(pod).as_str() {
                reserve_group(&mut groups, uid, microvm_shared::pod_budget(pod)?)?;
            } else if bundled && microvm_shared::dedicated(pod) {
                // A terminating guest retains its host cgroup until teardown.
                let (c, m) = host_requests(bundled, pod, accounted_pod_requests(pod, true))?;
                cpu = cpu.saturating_add(c);
                memory = memory.saturating_add(m);
            }
        }
        for budget in groups.values() {
            score_cpu = score_cpu.saturating_add(i128::from(budget.cpu_milli));
        }
        // Nominations reserve space but do not influence CPU scoring.
        for (uid, budget) in nominated_groups {
            reserve_group(&mut groups, &uid, budget)?;
        }
        for pod in binding_nominations {
            if let Some(uid) = microvm_shared::class_uid(pod).as_str() {
                reserve_group(&mut groups, uid, microvm_shared::pod_budget(pod)?)?;
            } else {
                let (c, m) = host_requests(bundled, pod, accounted_pod_requests(pod, true))?;
                cpu = cpu.saturating_add(c);
                memory = memory.saturating_add(m);
            }
        }
        if groups.len() > microvm_shared::MAX_GROUPS {
            return Err("shared microVM group limit reached on this node".into());
        }
        let (cpu, memory) = with_group_reservations(cpu, memory, &groups);
        if alloc("pods").is_some_and(|max| count * 1000 > max) {
            return Err("Too many pods".into());
        }
        let cpu_cap = alloc("cpu").unwrap_or(0);
        if cpu > cpu_cap {
            return Err("Insufficient cpu".into());
        }
        if memory.saturating_mul(1000) > alloc("memory").unwrap_or(0) {
            return Err("Insufficient memory".into());
        }
        // Device assignments and scratch space remain occupied until teardown.
        let extra = std::iter::once(("ephemeral-storage", self.storage))
            .chain(self.extended.iter().map(|(name, amount)| (name.as_str(), *amount)));
        for (resource, want) in extra.filter(|(_, want)| *want > 0) {
            let total = active.clone().chain(draining.clone()).fold(want, |sum, p| {
                sum.saturating_add(extra_request(&p["spec"], resource))
            });
            if total > alloc(resource).unwrap_or(0) {
                return Err(format!("Insufficient {resource}"));
            }
        }
        Ok(score_cpu as f64 / cpu_cap.max(1) as f64)
    }
}

fn reserve_group(groups: &mut microvm_shared::Reservations, uid: &str, budget: microvm_shared::HostBudget) -> Result<(), String> {
    if groups.insert(uid.to_owned(), budget).is_some_and(|existing| existing != budget) {
        return Err("inconsistent shared microVM host reservations".into());
    }
    Ok(())
}

struct SharedDemand {
    host_budget: microvm_shared::HostBudget,
    class_name: String,
    class_uid: String,
    namespace: String,
    selector: serde_json::Map<String, Value>,
    cpu_limit: u64,
    memory_limit: u64,
    requests: (u64, u64),
}

impl SharedDemand {
    fn load(api: &ApiState, pod: &Value) -> Result<Option<Self>, String> {
        let class_name = s(pod, "/spec/runtimeClassName");
        let namespace = s(pod, "/metadata/namespace");
        if class_name.is_empty() && microvm_shared::class_uid(pod).is_null() {
            return Ok(None);
        }
        let keys = [ObjectKey::new("node.k8s.io", "runtimeclasses", "", class_name),
            ObjectKey::new("", "namespaces", "", namespace)];
        let [class, current_namespace] = api.store().guarded_snapshot(keys, std::iter::empty())
            .ok_or("could not read the shared microVM group grant")?;
        let Some(group) = microvm_shared::for_pod(pod, class.as_ref(), current_namespace.as_ref())? else {
            return Ok(None);
        };
        let selector = class.as_ref().and_then(|class| class.pointer("/scheduling/nodeSelector"))
            .and_then(Value::as_object).cloned().unwrap_or_default();
        Ok(Some(Self {
            host_budget: group.config.host_budget(),
            class_name: class_name.into(), class_uid: group.class_uid.into(), namespace: namespace.into(), selector,
            cpu_limit: group.config.cpu_milli.try_into().map_err(|_| "invalid shared microVM CPU budget")?,
            memory_limit: group.config.memory_bytes.try_into().map_err(|_| "invalid shared microVM memory budget")?,
            requests: microvm_shared::requests(&pod["spec"]),
        }))
    }

    fn eligible(&self, node: &Value) -> Result<(), String> {
        let labels = &node["metadata"]["labels"];
        if labels[MICROVM_NODE_LABEL] != "true" {
            return Err(format!("node lacks shared microVM eligibility label {MICROVM_NODE_LABEL}=true"));
        }
        if self.selector.iter().any(|(key, expected)| labels.get(key) != Some(expected)) {
            return Err(format!("node does not match shared microVM RuntimeClass {:?} selector", self.class_name));
        }
        Ok(())
    }

    fn has_member(&self, pod: &Value) -> bool {
        // The live grant binds this class UID to the current Namespace UID.
        // A peer with this admission stamp and Namespace belongs to that group.
        s(pod, "/metadata/namespace") == self.namespace && s(pod, "/spec/runtimeClassName") == self.class_name
            && microvm_shared::class_uid(pod) == self.class_uid.as_str()
    }

    fn fit<'a>(&self, node: &Value, peers: impl Iterator<Item = &'a Value>) -> Result<(), String> {
        self.eligible(node)?;
        let (cpu, memory) = peers.filter(|pod| self.has_member(pod)).fold(self.requests, |(cpu, memory), pod| {
            let (requested_cpu, requested_memory) = microvm_shared::requests(&pod["spec"]);
            let (held_cpu, held_memory) = accounted_pod_requests(pod, true);
            let reserved_cpu = requested_cpu.max(u64::try_from(held_cpu).unwrap_or(u64::MAX));
            let reserved_memory = requested_memory.max(u64::try_from(held_memory).unwrap_or(u64::MAX));
            (cpu.saturating_add(reserved_cpu), memory.saturating_add(reserved_memory))
        });
        if cpu > self.cpu_limit {
            return Err(format!("shared microVM group capacity exhausted for RuntimeClass {:?} because the group has insufficient CPU ({cpu}m requested, {}m limit)", self.class_name, self.cpu_limit));
        }
        if memory > self.memory_limit {
            return Err(format!("shared microVM group capacity exhausted for RuntimeClass {:?} because the group has insufficient memory ({memory} bytes requested, {} bytes limit)", self.class_name, self.memory_limit));
        }
        Ok(())
    }
}

/// Ordinary Pods can be preassigned before registration. VM placement
/// needs the registered runtime and capacity to price the sandbox.
pub(crate) fn check_assignment(api: &ApiState, pod: &Value) -> Result<(), String> {
    check_assignment_capacity(api, pod, false)
}

pub(crate) fn check_assignment_capacity(api: &ApiState, pod: &Value, external_binding: bool) -> Result<(), String> {
    let name = s(pod, "/spec/nodeName");
    if name.is_empty() {
        return Ok(());
    }
    // Explicit assignments bypass the scheduler's port filter. The node
    // rejects conflicting Pods after admission, allowing controller recovery.
    let mut demand = Demand::new(api, pod)?;
    demand.ports.clear();
    let Some(node) = api.get_object("", "nodes", "", name) else {
        if demand.shared.is_some() || microvm_shared::dedicated(pod) {
            return Err(format!("node {name} has not registered for microVM placement"));
        }
        return Ok(());
    };
    if let Some(reason) = pressure(&node) {
        return Err(format!("node {name} has {reason}"));
    }
    let assigned = |p: &Value| s(p, "/spec/nodeName") == name && !util::is_terminal(p);
    let bundled = bundled_node(&node);
    let dedicated = bundled && microvm_shared::dedicated(pod);
    // A forced binding must reach the node for a terminal OutOfcpu status
    // when the Pod alone exceeds the whole node. Keep checking residents'
    // reservations, all other resources and the VM host budgets here.
    if external_binding && bundled && !dedicated && demand.shared.is_none()
        && quantity::milli_of(&node["status"]["allocatable"]["cpu"]).is_some_and(|cap| cap > 0 && demand.cpu > cap)
    {
        demand.cpu = 0;
    }
    let nominate = |p: &Value| (dedicated || (bundled && microvm_shared::dedicated(p)) || !microvm_shared::class_uid(p).is_null())
        && nominated_node(api, p) == Some(name)
        && s(p, "/metadata/uid") != s(pod, "/metadata/uid") && priority(p) >= priority(pod);
    let pods: Vec<_> = api.store().values("", "pods", None).0.filter(|p| assigned(p) || nominate(p)).collect();
    let resident = pods.iter().filter(|p| assigned(p));
    demand.fit(
        &node, resident.clone().filter(|p| !util::is_deleting(p)), resident.filter(|p| util::is_deleting(p)),
        pods.iter().filter(|p| !assigned(p)),
    ).map(|_| ())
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
    if let Some(reason) = pressure(node) {
        return Err(format!("node has {reason}"));
    }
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
    // Check before reserving resources or evicting lower-priority Pods.
    // Assignment repeats this check after admission and at direct binding.
    if api.store().isolated(Some(ns))
        && let Err(error) = crate::kube::isolation::assignment(api, ns, &pod)
    {
        return blocked_by_prerequisite(api, &pod, &error.message);
    }
    use super::dra;
    if !api.integrations().enable_dra && dra::has_claims(&pod) {
        return blocked_by_prerequisite(api, &pod, "Dynamic Resource Allocation is disabled");
    }
    let (pod, dra_claims) = if dra::needs_allocation(&pod) {
        let pod = match dra::resolve_templates(api, &pod)? {
            Ok(pod) => pod,
            Err(dra::TemplateError::Missing(reason)) => {
                // Upstream gates unresolved claims before scheduling. Writing a
                // PodScheduled condition here races the claim controller's first
                // status update. Pod and template changes both wake this Pod.
                set_nomination(api, &pod, "")?;
                util::record_event_counted(api, &pod, "Warning", "FailedResourceClaimCreation", &reason, "resourceclaim-controller");
                return Ok(Outcome::Unschedulable);
            }
            Err(dra::TemplateError::WrongOwner(reason)) => return blocked_by_prerequisite(api, &pod, &reason),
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
    let demand = match Demand::new(api, &pod) {
        Ok(demand) => demand,
        Err(reason) => return blocked_by_prerequisite(api, &pod, &reason),
    };
    let spec = pod.get("spec").cloned().unwrap_or_else(|| json!({}));
    let daemon = is_daemon_pod(&pod);

    // Claims: all must exist; bound ones pin the node.
    let mut unbound = Vec::new();
    let mut local_volumes = Vec::new();
    let mut local_blocks = Vec::new();
    let mut delayed = Vec::new();
    let mut seen_claims = std::collections::HashSet::new();
    let mut external_waiting = Vec::new();
    let mut external_bound = Vec::new();
    let mut exclusive_claims = HashMap::new();
    for volume in spec.get("volumes").and_then(Value::as_array).into_iter().flatten() {
        let Some(claim_name) = super::csi::claim_name(&pod, volume) else { continue };
        let claim = claim_name.as_ref();
        if claim.is_empty() || !seen_claims.insert(claim_name.clone()) {
            continue;
        }
        let Some(mut pvc) = api.get_object("", "persistentvolumeclaims", ns, claim) else {
            return blocked_by_prerequisite(api, &pod, &format!("persistentvolumeclaim \"{claim}\" not found"));
        };
        if !super::ephemeral_volume::allows(&pod, &pvc) {
            return blocked_by_prerequisite(api, &pod, "ephemeral persistentvolumeclaim is not controlled by this Pod");
        }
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
            if external
                && (super::csi::read_write_once_pod(&pvc) || pv.as_ref().is_some_and(super::csi::read_write_once_pod))
            {
                exclusive_claims.insert(claim_name.clone(), util::uid(&pvc));
            }
            if let Some(pv) = pv.as_ref().filter(|p| !super::csi::driver(p).is_empty()) {
                if !util::claim_bound_to_volume(&pvc, pv)
                    || super::csi::volume_mode(&pvc) != super::csi::volume_mode(pv)
                    || s(pv, "/status/phase") != "Bound"
                {
                    return blocked_by_prerequisite(api, &pod, "pod has an unbound CSI persistentvolumeclaim");
                }
                let required = api.get_object(super::csi::GROUP, "csidrivers", "", super::csi::driver(pv))
                    .is_some_and(|driver| driver["spec"]["preventPodSchedulingIfMissing"] == true);
                external_bound.push((pv.clone(), required));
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
        if super::csi::volume_mode(&pvc) == "Block" {
            if pv.is_none() && class.as_ref().is_some_and(local_volume::delayed_class) {
                delayed.push(pvc);
                continue;
            }
            if let Some(pv) = pv.filter(|pv| local_volume::bound_to(pv, &pvc)) {
                local_blocks.push(pv);
                continue;
            }
            return blocked_by_prerequisite(api, &pod, "pod has an unbound block persistentvolumeclaim");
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
            if (pv["spec"]["iscsi"].is_object() || pv["spec"]["nfs"].is_object())
                && super::csi::read_write_once_pod(&pvc)
            {
                exclusive_claims.insert(claim_name.clone(), util::uid(&pvc));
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
    let capacity = capacity::Cycle::new(api, &external_waiting);
    let (nodes, _) = api.store().list("", "nodes", None);
    let (pods, _) = api.store().list("", "pods", None);
    // Reuse the same resource reservations for placement and preemption.
    let mut placements = PodPlacements::default();
    let incoming_priority = priority(&pod);
    let incoming_uid = s(&pod, "/metadata/uid");
    const EXCLUSIVE_IN_USE: &str = "ReadWriteOncePod persistentvolumeclaim is in use";
    for peer in &pods {
        let node = s(peer, "/spec/nodeName");
        if !node.is_empty() {
            placements.assigned.entry(node).or_default().push(peer);
            if !exclusive_claims.is_empty() && s(peer, "/metadata/namespace") == ns {
                let mut holds_claim = false;
                for (claim, uid) in &exclusive_claims {
                    if !super::csi::uses_volume(peer, claim) {
                        continue;
                    }
                    // Check every reference before evicting a Pod that might use an older claim.
                    if super::csi::assignment_conflicts(peer, claim, uid) {
                        return blocked_by_prerequisite(api, &pod, EXCLUSIVE_IN_USE);
                    }
                    holds_claim = true;
                }
                if holds_claim {
                    placements.exclusive_users.push(peer);
                }
            }
        } else if let Some(nominated_node) = nominated_node(api, peer)
            && priority(peer) >= incoming_priority
            && s(peer, "/metadata/uid") != incoming_uid
        {
            // A replacement must not take the claim while the nominee waits for cleanup.
            if !exclusive_claims.is_empty() && s(peer, "/metadata/namespace") == ns
                && super::csi::claims(peer).any(|name| exclusive_claims.contains_key(name.as_ref()))
            {
                return blocked_by_prerequisite(api, &pod, EXCLUSIVE_IN_USE);
            }
            placements.nominations.entry(nominated_node).or_default().push(peer);
        }
    }
    let over_limit = volume_limits::blocked_nodes(api, &external_bound, &external_waiting, &placements);
    let spread = topology::Spread::new(&pod, &nodes, &pods);
    let hard_spread = spread.as_ref().filter(|spread| spread.has_hard());
    let soft_spread = spread.as_ref().filter(|spread| spread.has_soft());
    let mut topology_blocked = false;
    let mut candidates = Vec::new();
    let mut affinity = affinity::Cycle::new(api, &pod, &nodes, &placements.assigned);
    let mut affinity_blocked = false;
    let has_affinity_scores = affinity.has_scores();
    let score_preferences = soft_spread.is_some() || has_affinity_scores || capacity.active();
    let mut reasons: Vec<String> = Vec::new();
    let owner = controller_uid(&pod);
    struct Placement<'a> {
        waiting_for_driver: bool,
        storage_score: i64,
        score: (usize, f64, usize),
        node: &'a Value,
        claims: Vec<Value>,
    }
    let mut best: Option<Placement> = None;
    let volume_constraints = |node: &Value| -> Result<(bool, i64), String> {
        let node_name = util::name(node);
        if local_volumes.iter().any(|pv| local_volume::backing(pv).is_none_or(|source| !source.fits_node(pv, node)))
            || local_blocks.iter().any(|pv| !volume_fits_node(pv, node))
        {
            return Err("node(s) had volume node affinity conflict".into());
        }
        if delayed.plan(node).is_none() {
            return Err("node(s) did not find available persistent volumes to bind".into());
        }
        if unbound.iter().any(|(_, class)| !local_provisioning_fits_node(class, node)) {
            return Err("node did not support local provisioning topology".into());
        }
        // A bound volume may be scheduled before registration unless the
        // driver opts into filtering. Attachment and mount still require it.
        let mut waiting_for_driver = false;
        for (pv, required) in &external_bound {
            if !volume_fits_node(pv, node) {
                return Err("node(s) had volume node affinity conflict".into());
            }
            let driver = super::csi::driver(pv);
            if !super::csi::driver_on_node(api, &node_name, driver) {
                // Never displace a working consumer for a Pod that cannot mount yet.
                if *required || !placements.exclusive_users.is_empty() {
                    return Err(format!("{driver} CSI driver is not installed on the node"));
                }
                waiting_for_driver = true;
            }
        }
        if external_waiting.iter().any(|(claim, class)| {
            let selected = super::csi::selected_node(claim);
            (!selected.is_empty() && selected != node_name)
                || !storage_topology_fits(class, node)
                || !super::csi::driver_on_node(api, &node_name, s(class, "/provisioner"))
        }) {
            return Err("node did not support delayed CSI provisioning".into());
        }
        if over_limit.contains(&node_name) {
            return Err("node(s) exceed max volume count".into());
        }
        let storage_score = capacity.score(node).ok_or("node(s) did not have enough free storage")?;
        Ok((waiting_for_driver, storage_score))
    };
    for node in &nodes {
        let node_name = s(node, "/metadata/name");
        if crate::kube::podsecurity::requires_guard(&pod) && !crate::kube::podsecurity::node_has_guard(node) {
            reasons.push("node did not report the required workload guard".into());
            continue;
        }
        let (waiting_for_driver, storage_score) = match volume_constraints(node) {
            Ok(result) => result,
            Err(reason) => {
                reasons.push(reason);
                continue;
            }
        };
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
        if !placements.exclusive_users.is_empty() {
            reasons.push(EXCLUSIVE_IN_USE.into());
            continue;
        }
        let assigned = || placements.assigned.get(node_name).into_iter().flatten().copied();
        let nominations = || placements.nominations.get(node_name).into_iter().flatten().copied();
        let on_node: Vec<&Value> = assigned()
            .filter(|p| util::is_active(p))
            .collect();
        let draining = assigned().filter(|p| util::is_deleting(p) && !util::is_terminal(p));
        let load = match demand.fit(node, on_node.iter().copied().chain(nominations()), draining, std::iter::empty()) {
            Ok(load) => load,
            Err(reason) => {
                reasons.push(reason);
                continue;
            }
        };
        let siblings = owner.as_ref().map_or(0, |o| on_node.iter().filter(|p| controller_uid(p).as_ref() == Some(o)).count());
        let score = (siblings, load, on_node.len());
        // Every feasible node is checked. A selector conversion or evaluation
        // failure aborts the cycle, including when another node already fits.
        let plan = match dra_claims.as_ref().map(|claims| claims.on_node(node)) {
            None => Vec::new(),
            Some(Ok(plan)) => plan,
            Some(Err(error)) => {
                // Keep driver-supplied attributes and evaluator details out of
                // the Pod and its Events, but retain the cause for the worker.
                let (reason, message) = match error {
                    dra::AllocationError::SelectorRuntime(reason) =>
                        (reason, "CEL runtime error evaluating a DRA device selector"),
                    dra::AllocationError::Failed(reason) =>
                        (reason, "Failed to prepare a DRA device selector"),
                    dra::AllocationError::Unschedulable(reason) => {
                        reasons.push(reason);
                        continue;
                    }
                };
                let updated = set_nomination(api, &pod, "")?;
                scheduling_failure(api, updated.as_ref().unwrap_or(&pod), "SchedulerError", message)?;
                return Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", reason));
            }
        };
        let candidate = Placement { waiting_for_driver, storage_score, score, node, claims: plan };
        if score_preferences {
            candidates.push(candidate);
        } else if best.as_ref().is_none_or(|p| (waiting_for_driver, score) < (p.waiting_for_driver, p.score)) {
            best = Some(candidate);
        }
    }
    // On a partially installed fleet, keep working placements ahead of
    // nodes that would wait indefinitely for a driver.
    if candidates.iter().any(|p| !p.waiting_for_driver) {
        candidates.retain(|p| !p.waiting_for_driver);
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
        // Affinity is already weighted. Spread has weight two and VolumeBinding one.
        const SPREAD_WEIGHT: i64 = 2;
        let preference = |index, storage_score: i64| {
            storage_score + SPREAD_WEIGHT * spread_scores.get(index).copied().unwrap_or(0)
                + affinity_scores.get(index).copied().unwrap_or(0)
        };
        best = candidates.into_iter().enumerate()
            .min_by(|(i, a), (j, b)| {
                preference(*j, b.storage_score).cmp(&preference(*i, a.storage_score))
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
            // Do not evict other workloads for a local block device the agent cannot expose.
            preempt(api, &pod, &nodes, &placements, |node| local_blocks.is_empty() && volume_constraints(node).is_ok(),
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

fn scheduling_failure(api: &ApiState, pod: &Value, reason: &str, message: &str) -> Result<(), ApiError> {
    let first = util::condition(pod, "PodScheduled").is_none_or(|c| s(c, "/message") != message);
    set_scheduled(api, pod.clone(), "False", reason, message)?;
    if first {
        util::record_event(api, pod, "Warning", "FailedScheduling", message, "default-scheduler");
    }
    Ok(())
}

fn unschedulable(api: &ApiState, pod: &Value, message: &str) -> Result<Outcome, ApiError> {
    scheduling_failure(api, pod, "Unschedulable", message)?;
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
    let Ok(demand) = Demand::new(api, pod) else { return set_nomination(api, pod, "") };
    let spec = pod.get("spec").cloned().unwrap_or_else(|| json!({}));
    let daemon = is_daemon_pod(pod);
    let mine = priority(pod);
    let eligible_node = |node: &Value| {
        placements.exclusive_users.iter().all(|user| s(user, "/spec/nodeName") == s(node, "/metadata/name"))
            && (!crate::kube::podsecurity::requires_guard(pod) || crate::kube::podsecurity::node_has_guard(node))
            && volume_fits(node)
            && node_fits_constraints(&spec, node, daemon).is_ok()
            && demand.shared.as_ref().is_none_or(|shared| shared.eligible(node).is_ok())
            && spread.is_none_or(|spread| spread.has_hard_labels(node))
    };
    let nominated = s(pod, "/status/nominatedNodeName");
    let preempted = |peer: &Value| {
        priority(peer) < mine && !util::is_terminal(peer) && util::is_deleting(peer)
            && util::condition(peer, "DisruptionTarget").is_some_and(|condition| {
                s(condition, "/status") == "True" && s(condition, "/reason") == "PreemptionByScheduler"
            })
    };
    // A nomination delays a new attempt while the previous victims drain.
    if let Some(peers) = placements.assigned.get(nominated)
        && nodes.iter().any(|node| s(node, "/metadata/name") == nominated && eligible_node(node))
        && peers.iter().copied().any(preempted)
    {
        return Ok(None);
    }
    // A protected Pod still owns the claim during teardown, even if terminal.
    if placements.exclusive_users.iter().any(|user| !util::is_active(user) || priority(user) >= mine) {
        return set_nomination(api, pod, "");
    }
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
        // Succeeded and Failed Pods are not victims. Hard affinity still
        // considers a nonterminal Pod that is already deleting, because that
        // Pod remains an affinity peer.
        let assigned = || placements.assigned.get(node_name.as_str()).into_iter().flatten().copied();
        let nominations = || placements.nominations.get(node_name.as_str()).into_iter().flatten().copied();
        // Simulate capacity after earlier victims leave. Equal and higher
        // nominations already reserve their share. Placement and binding
        // still charge draining Pods until the runtime releases them.
        let reclaiming = assigned().any(preempted);
        let mut on_node: Vec<&Value> = assigned()
            .filter(|p| !util::is_terminal(p) && (!util::is_deleting(p) || (check_affinity && !preempted(p))))
            .collect();
        let draining = assigned()
            .filter(|p| util::is_deleting(p) && !util::is_terminal(p) && !preempted(p));
        let fits = |on: &[&'a Value], victims: &[&Value]| {
            let active = || on.iter().copied().filter(|p| util::is_active(p)).chain(nominations());
            // All claim users must be in this same node's simulated victim set.
            placements.exclusive_users.iter().all(|user| victims.iter().any(|p| std::ptr::eq(*p, *user)))
                && demand.fit(node, active(), draining.clone(), std::iter::empty()).is_ok()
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
            if !placements.exclusive_users.is_empty() || !demand.ports.is_empty() || spread.is_some()
                || demand.shared.is_some() || microvm_shared::dedicated(pod)
                || victims.iter().any(|p| !microvm_shared::class_uid(p).is_null() || microvm_shared::dedicated(p))
            {
                // Reprieve Pods whose removal did not help placement.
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
        if (reclaiming || !victims.is_empty()) && best.as_ref().is_none_or(|(_, v)| victims.len() < v.len()) {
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
    let generation = util::i(&pod, "/metadata/generation");
    for _ in 0..5 {
        let mut conditions = util::conditions_of(&pod);
        let existing = util::condition(&pod, "PodScheduled");
        if existing.is_some_and(|c| s(c, "/status") == status && s(c, "/reason") == reason
            && s(c, "/message") == message && util::i(c, "/observedGeneration") == generation)
        {
            return Ok(());
        }
        let transition = existing.filter(|c| s(c, "/status") == status)
            .and_then(|c| c["lastTransitionTime"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| util::rfc3339(util::now()));
        conditions.retain(|c| c["type"] != "PodScheduled");
        let mut condition = json!({"type": "PodScheduled", "status": status, "observedGeneration": generation,
            "lastProbeTime": null, "lastTransitionTime": transition});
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
                        && util::i(&fresh, "/metadata/generation") == generation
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

    fn shared_node(name: &str) -> Value {
        let mut node = node(name);
        node["metadata"]["labels"][MICROVM_NODE_LABEL] = json!("true");
        node
    }

    fn shared_class(api: &ApiState, name: &str, cpu: &str, memory: &str) -> Value {
        let namespace = api.get_object("", "namespaces", "", "default").unwrap();
        api.create_object("node.k8s.io", "runtimeclasses", None, json!({
            "handler": "microvm-shared", "metadata": {"name": name, "annotations": {
                "litek8s.dev/microvm-shared-namespace-uid": namespace["metadata"]["uid"],
                "litek8s.dev/microvm-shared-cpu": cpu, "litek8s.dev/microvm-shared-memory": memory,
                "litek8s.dev/microvm-shared-idle-seconds": "0",
            }},
        })).unwrap()
    }

    fn dedicated_worker(api: &ApiState, memory: &str, cpu: &str, runtime: &str) {
        let mut worker = shared_node("worker");
        worker["status"]["allocatable"]["memory"] = json!(memory);
        worker["status"]["allocatable"]["cpu"] = json!(cpu);
        worker["status"]["nodeInfo"]["containerRuntimeVersion"] = json!(runtime);
        add_node(api, worker);
        api.create_object("node.k8s.io", "runtimeclasses", None, json!({
            "handler": "microvm", "metadata": {"name": "isolated"},
            "overhead": {"podFixed": {"cpu": "20m", "memory": "8Mi"}},
        })).unwrap();
    }

    #[test]
    fn dedicated_microvm_reserves_host_memory_in_either_placement_order() {
        for dedicated_first in [false, true] {
            let api = new_api();
            dedicated_worker(&api, "430Mi", "1", "crun://1");
            let dedicated = json!({"runtimeClassName": "isolated", "containers": [container("20m", "12Mi")]});
            let ordinary = json!({"containers": [container("50m", "300Mi")]});
            let (first, next) = if dedicated_first { (dedicated, ordinary) } else { (ordinary, dedicated) };
            add_pod(&api, "first", first);
            assert!(matches!(schedule(&api, "default", "first").unwrap(), Outcome::Done));
            if dedicated_first {
                let resident = get_pod(&api, "first").unwrap();
                let worker = api.get_object("", "nodes", "", "worker").unwrap();
                assert_eq!(allocated_host_requests(&worker, std::iter::once(&resident)).unwrap(), (250, 320 << 20));
                api.store().delete(&ObjectKey::new("node.k8s.io", "runtimeclasses", "", "isolated"), None).unwrap();
            }
            add_pod(&api, "next", next);
            assert!(matches!(schedule(&api, "default", "next").unwrap(), Outcome::Unschedulable));
            assert!(scheduled_message(&api, "next").contains("Insufficient memory"));
            let mut direct = get_pod(&api, "next").unwrap();
            direct["spec"]["nodeName"] = json!("worker");
            assert!(check_assignment(&api, &direct).unwrap_err().contains("Insufficient memory"));
            api.store().delete(&ObjectKey::new("", "pods", "default", "first"), None).unwrap();
            assert!(matches!(schedule(&api, "default", "next").unwrap(), Outcome::Done));
        }
    }

    #[test]
    fn dedicated_microvm_charges_limit_sidecar_and_overhead_once_only_on_bundled_nodes() {
        for (runtime, cpu, memory) in [("crun://1", "840m", "640Mi"), ("containerd://2", "230m", "40Mi")] {
            let api = new_api();
            dedicated_worker(&api, memory, cpu, runtime);
            for name in ["a", "b"] {
                add_pod(&api, name, json!({"runtimeClassName": "isolated",
                    "initContainers": [{"name":"helper", "image":"x", "restartPolicy":"Always",
                        "resources":{"requests":{"cpu":"10m","memory":"4Mi"}, "limits":{"cpu":"50m","memory":"12Mi"}}}],
                    "containers": [{"name":"app","image":"x",
                        "resources":{"requests":{"cpu":"85m","memory":"8Mi"}, "limits":{"cpu":"350m","memory":"20Mi"}}}],
                }));
                assert!(matches!(schedule(&api, "default", name).unwrap(), Outcome::Done));
                assert_eq!(node_of(&api, name), "worker");
            }
            add_pod(&api, "extra", json!({"containers": [container("1m", "0")]}));
            assert!(matches!(schedule(&api, "default", "extra").unwrap(), Outcome::Unschedulable));
            assert!(scheduled_message(&api, "extra").contains("Insufficient cpu"));
        }
    }

    #[test]
    fn microvm_resize_reserves_dedicated_live_and_idle_guests() {
        let api = new_api();
        dedicated_worker(&api, "1Gi", "2", "crun://1");
        let class = shared_class(&api, "live", "350m", "96Mi");
        let mut worker = api.get_object("", "nodes", "", "worker").unwrap();
        let budget = microvm_shared::HostBudget::new(350, 96 << 20);
        for (name, class) in [("a", "live"), ("b", "live"), ("c", "isolated")] {
            add_pod(&api, name, json!({"nodeName":"worker","runtimeClassName":class,"containers":[container("50m", "8Mi")]}));
        }
        let (pods, _) = api.store().list("", "pods", None);
        assert_eq!(allocated_host_requests(&worker, pods.iter()).unwrap(), (600, 640 << 20));
        worker["metadata"]["annotations"][microvm_shared::NODE_GROUPS] = json!(json!({
            (util::uid(&class)): budget, "idle": budget,
        }).to_string());
        assert_eq!(allocated_host_requests(&worker, pods.iter()).unwrap(), (950, 960 << 20));
    }

    #[test]
    fn dedicated_microvm_preemption_respects_draining_and_nominations() {
        let api = new_api();
        dedicated_worker(&api, "430Mi", "1", "crun://1");
        let dedicated = json!({"runtimeClassName": "isolated", "containers": [container("20m", "12Mi")]});
        let mut victim = dedicated.clone();
        victim["nodeName"] = json!("worker");
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "victim", "finalizers": ["example.com/drain"]}, "spec": victim,
        })).unwrap();
        let mut high = dedicated;
        high["priority"] = json!(10);
        add_pod(&api, "high", high);
        assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::Unschedulable));
        assert!(evicted(&api, "victim"));
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "worker");
        assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::Unschedulable));
        api.store().delete(&ObjectKey::new("", "pods", "default", "victim"), None).unwrap();
        add_pod(&api, "ordinary", json!({"containers": [container("50m", "200Mi")]}));
        assert!(matches!(schedule(&api, "default", "ordinary").unwrap(), Outcome::Unschedulable));
        let mut direct = get_pod(&api, "ordinary").unwrap();
        direct["spec"]["nodeName"] = json!("worker");
        assert!(check_assignment(&api, &direct).unwrap_err().contains("Insufficient memory"));
        assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::Done));
    }

    #[test]
    fn shared_microvm_host_pool_is_charged_once_in_both_placement_orders() {
        for shared_first in [false, true] {
            let api = new_api();
            let mut worker = shared_node("worker");
            worker["status"]["allocatable"]["memory"] = json!("512Mi");
            add_node(&api, worker);
            shared_class(&api, "warm", "350m", "96Mi");
            let member = json!({"runtimeClassName": "warm", "containers": [container("100m", "16Mi")]});
            let ordinary = json!({"containers": [container("1", "400Mi")]});
            let (first, next) = if shared_first { (member.clone(), ordinary) } else { (ordinary, member.clone()) };
            add_pod(&api, "first", first);
            assert!(matches!(schedule(&api, "default", "first").unwrap(), Outcome::Done));
            add_pod(&api, "blocked", next);
            assert!(matches!(schedule(&api, "default", "blocked").unwrap(), Outcome::Unschedulable));
            assert!(scheduled_message(&api, "blocked").contains("Insufficient memory"));
            let mut direct = get_pod(&api, "blocked").unwrap();
            direct["spec"]["nodeName"] = json!("worker");
            assert!(check_assignment(&api, &direct).unwrap_err().contains("Insufficient memory"));
            if shared_first {
                // 192 MiB + a 320 MiB group fits exactly, even with two members.
                add_pod(&api, "ordinary", json!({"nodeName": "worker", "containers": [container("1", "192Mi")]}));
                add_pod(&api, "second", member);
                assert!(matches!(schedule(&api, "default", "second").unwrap(), Outcome::Done));
            }
        }
    }

    #[test]
    fn shared_microvm_idle_pool_survives_preemption_and_accepts_a_new_member() {
        let api = new_api();
        let class = shared_class(&api, "warm", "350m", "96Mi");
        let mut worker = shared_node("worker");
        worker["status"]["allocatable"]["cpu"] = json!("500m");
        let budget = microvm_shared::HostBudget::new(350, 96 * 1024 * 1024);
        let uid = util::uid(&class);
        worker["metadata"]["annotations"][microvm_shared::NODE_GROUPS] = json!(json!({(uid): budget}).to_string());
        add_node(&api, worker);
        add_pod(&api, "ordinary", json!({"priority": 10, "containers": [container("151m", "16Mi")]}));
        assert!(matches!(schedule(&api, "default", "ordinary").unwrap(), Outcome::Unschedulable));
        assert!(scheduled_message(&api, "ordinary").contains("Insufficient cpu"));
        add_pod(&api, "member", json!({"runtimeClassName": "warm", "containers": [container("100m", "16Mi")]}));
        assert!(matches!(schedule(&api, "default", "member").unwrap(), Outcome::Done));
        assert!(matches!(schedule(&api, "default", "ordinary").unwrap(), Outcome::Unschedulable));
        assert!(!evicted(&api, "member"), "evicting a member cannot release the warm host pool");
    }

    #[test]
    fn shared_microvm_group_fit_is_per_class_uid_and_node() {
        let api = new_api();
        add_node(&api, node("ineligible"));
        add_node(&api, shared_node("one"));
        add_node(&api, shared_node("two"));
        shared_class(&api, "shared", "50m", "24Mi");
        shared_class(&api, "other", "50m", "24Mi");

        add_pod(&api, "existing", json!({"runtimeClassName": "shared", "nodeName": "one", "containers": [{"name": "app", "image": "x"}]}));
        add_pod(&api, "other-group", json!({"runtimeClassName": "other", "nodeName": "two", "containers": [{"name": "app", "image": "x"}]}));
        let waiting = json!({"runtimeClassName": "shared", "containers": [{"name": "app", "image": "x"}]});
        add_pod(&api, "fits", waiting.clone());
        assert!(matches!(schedule(&api, "default", "fits").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "fits"), "two");

        add_pod(&api, "over-limit", waiting);
        assert!(matches!(schedule(&api, "default", "over-limit").unwrap(), Outcome::Unschedulable));
        assert_eq!(node_of(&api, "over-limit"), "");
        let message = scheduled_message(&api, "over-limit");
        assert!(message.contains("group has insufficient memory"), "{message}");
        assert!(message.contains(MICROVM_NODE_LABEL), "{message}");
    }

    #[test]
    fn shared_microvm_group_fit_reserves_nominations_at_binding() {
        let api = new_api();
        add_node(&api, shared_node("worker"));
        shared_class(&api, "shared", "50m", "128Mi");
        add_pod(&api, "assigned", json!({"runtimeClassName": "shared", "nodeName": "worker", "priority": 20,
            "containers": [{"name": "app", "image": "x"}]}));
        let spec = json!({"runtimeClassName": "shared", "priority": 10, "containers": [{"name": "app", "image": "x"}]});
        add_pod(&api, "nominated", spec.clone());
        let nominated = get_pod(&api, "nominated").unwrap();
        util::write_status(&api, "", "pods", &nominated, json!({"nominatedNodeName": "worker"})).unwrap();
        add_pod(&api, "incoming", spec);
        assert!(matches!(schedule(&api, "default", "incoming").unwrap(), Outcome::Unschedulable));
        assert!(scheduled_message(&api, "incoming").contains("group has insufficient CPU"));
        let mut direct = get_pod(&api, "incoming").unwrap();
        direct["spec"]["nodeName"] = json!("worker");
        assert!(check_assignment(&api, &direct).unwrap_err().contains("group has insufficient CPU"));

        let nominated = get_pod(&api, "nominated").unwrap();
        util::write_status(&api, "", "pods", &nominated, json!({"nominatedNodeName": ""})).unwrap();
        assert!(check_assignment(&api, &direct).is_ok());
        assert!(matches!(schedule(&api, "default", "incoming").unwrap(), Outcome::Done));
    }

    #[test]
    fn shared_microvm_group_fit_preempts_only_a_needed_member_and_waits_for_teardown() {
        let api = new_api();
        add_node(&api, shared_node("worker"));
        shared_class(&api, "shared", "50m", "128Mi");
        add_pod(&api, "ordinary", json!({"nodeName": "worker", "priority": 0, "containers": [{"name": "app", "image": "x"}]}));
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "shared-victim", "finalizers": ["example.com/drain"]},
            "spec": {"nodeName": "worker", "runtimeClassName": "shared", "priority": 1, "containers": [container("50m", "32Mi")]},
        })).unwrap();
        add_pod(&api, "preemptor", json!({"runtimeClassName": "shared", "priority": 2, "containers": [{"name": "app", "image": "x"}]}));

        assert!(matches!(schedule(&api, "default", "preemptor").unwrap(), Outcome::Unschedulable));
        assert!(evicted(&api, "shared-victim"));
        assert!(!evicted(&api, "ordinary"));
        assert_eq!(s(&get_pod(&api, "preemptor").unwrap(), "/status/nominatedNodeName"), "worker");
        assert!(matches!(schedule(&api, "default", "preemptor").unwrap(), Outcome::Unschedulable));
        assert_eq!(node_of(&api, "preemptor"), "");

        api.store().delete(&ObjectKey::new("", "pods", "default", "shared-victim"), None).unwrap();
        assert!(matches!(schedule(&api, "default", "preemptor").unwrap(), Outcome::Done));
        assert_eq!(node_of(&api, "preemptor"), "worker");
        assert!(!evicted(&api, "ordinary"));
    }

    #[tokio::test]
    async fn shared_microvm_group_fit_verifies_the_live_selector_and_grant() {
        let api = Arc::new(new_api());
        let mut manager = Manager::new(api.clone());
        let key = WorkKey::new(Kind::Schedule, "default", "waiting");
        add_node(&api, shared_node("worker"));
        let mut class = shared_class(&api, "shared", "50m", "64Mi");
        add_pod(&api, "waiting", json!({"runtimeClassName": "shared", "containers": [{"name": "app", "image": "x"}]}));
        class["scheduling"]["nodeSelector"] = json!({"pool": "selected"});
        api.update_object("node.k8s.io", "runtimeclasses", class).unwrap();
        assert!(manager.reconcile(&key).await.is_none());
        assert!(scheduled_message(&api, "waiting").contains("does not match shared microVM RuntimeClass"));

        let since = api.store().current_rv();
        api.store().delete(&ObjectKey::new("node.k8s.io", "runtimeclasses", "", "shared"), None).unwrap();
        shared_class(&api, "shared", "50m", "64Mi");
        for event in api.store().subscribe(Some(since)).unwrap().backlog {
            manager.observe(&event);
        }
        assert!(manager.queue.contains(&key));
        manager.process().await;
        assert!(scheduled_message(&api, "waiting").contains("was not admitted for this shared microVM RuntimeClass UID"));
        assert_eq!(node_of(&api, "waiting"), "");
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

        // Releasing the user finalizer does not stop the running workload.
        // Its nomination still blocks a second preemption until the node
        // confirms that the original victim has actually drained.
        let uid = util::uid(&held);
        held["metadata"]["finalizers"] = json!([]);
        api.update_object("", "pods", held).unwrap();
        assert!(util::is_deleting(&get_pod(&api, "victim").unwrap()));
        schedule(&api, "default", "higher").unwrap();
        assert!(!evicted(&api, "replacement"));
        assert_eq!(node_of(&api, "higher"), "");
        assert_eq!(s(&get_pod(&api, "higher").unwrap(), "/status/nominatedNodeName"), "a");
        api.finish_pod_deletion("a", "default", "victim", &uid, false, false);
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
    fn effective_requests_agree_on_quota_placement_and_preemption() {
        use crate::kube::quota;
        for (init, mib) in [(false, 88), (true, 120)] {
            let mut spec = json!({
                "containers": [container("50m", "64Mi")],
                "initContainers": [{"name":"sidecar", "image":"x", "restartPolicy":"Always",
                    "resources":{"limits":{"memory":"16Mi"}}}],
                "overhead": {"memory":"8Mi"}
            });
            if init {
                spec["initContainers"].as_array_mut().unwrap().push(json!({
                    "name":"install", "image":"x", "resources":{"requests":{"memory":"96Mi"}}
                }));
            }
            let pod = json!({"spec":spec});
            let bytes = mib * 1024 * 1024;
            assert_eq!(pod_requests(&spec).1, bytes);
            assert_eq!(accounted_pod_requests(&pod, true).1, bytes);

            let api = new_api();
            let overhead = spec.as_object_mut().unwrap().remove("overhead").unwrap();
            api.create_object("node.k8s.io", "runtimeclasses", None, json!({
                "metadata":{"name":"accounted"}, "handler":"test-runtime", "overhead":{"podFixed":overhead}
            })).unwrap();
            spec["runtimeClassName"] = json!("accounted");
            let mut worker = node("a");
            worker["status"]["allocatable"]["memory"] = json!(format!("{mib}Mi"));
            add_node(&api, worker);
            let budget = api.create_object("", "resourcequotas", Some("default"), json!({
                "metadata":{"name":"budget"}, "spec":{"hard":{"requests.memory":format!("{mib}Mi"),"limits.memory":"32Mi"}}
            })).unwrap();
            add_pod(&api, "first", spec.clone());
            schedule(&api, "default", "first").unwrap();
            assert_eq!(node_of(&api, "first"), "a");
            let used = quota::used(api.store(), &budget);
            assert_eq!(used["requests.memory"], format!("{mib}Mi"));
            assert_eq!(used["limits.memory"], "24Mi");
            let err = api.create_object("", "pods", Some("default"), json!({
                "metadata":{"name":"second"}, "spec":{"containers":[container("1m", "1Mi")]}
            })).unwrap_err();
            assert!(err.message.contains("exceeded quota"), "{err}");
            util::write_status(&api, "", "pods", &get_pod(&api, "first").unwrap(), json!({"phase":"Succeeded"})).unwrap();
            assert_eq!(quota::used(api.store(), &budget)["requests.memory"], "0");
            api.delete_named("", "resourcequotas", "default", "budget").unwrap();
            add_pod(&api, "small", json!({"nodeName":"a", "containers":[container("1m", "1Mi")]}));
            spec["nodeName"] = json!("a");
            let err = api.create_object("", "pods", Some("default"), json!({
                "metadata":{"name":"pinned"}, "spec":spec
            })).unwrap_err();
            assert!(err.message.contains("Insufficient memory"), "{err}");
            spec.as_object_mut().unwrap().remove("nodeName");
            spec["priority"] = json!(10);
            add_pod(&api, "large", spec);
            schedule(&api, "default", "large").unwrap();
            assert!(evicted(&api, "small"));
            assert_eq!(s(&get_pod(&api, "large").unwrap(), "/status/nominatedNodeName"), "a");
        }
    }

    #[test]
    fn ephemeral_storage_checks_unknown_capacity_init_peaks_and_draining_pods() {
        let api = new_api();
        add_node(&api, node("unknown"));
        let mut worker = node("worker");
        worker["status"]["allocatable"]["ephemeral-storage"] = json!("100Mi");
        add_node(&api, worker);
        add_pod(&api, "resident", json!({"nodeName":"worker", "containers":[{
            "name":"app", "image":"x", "resources":{"requests":{"ephemeral-storage":"25Mi"}}
        }]}));
        add_pod(&api, "incoming", json!({"priority":10,
            "initContainers":[{"name":"init", "image":"x", "resources":{"limits":{"ephemeral-storage":"80Mi"}}}],
            "containers":[container("10m", "1Mi")]
        }));
        schedule(&api, "default", "incoming").unwrap();
        assert!(scheduled_message(&api, "incoming").contains("Insufficient ephemeral-storage"));
        let victim = get_pod(&api, "resident").unwrap();
        assert!(util::is_deleting(&victim));
        schedule(&api, "default", "incoming").unwrap();
        assert_eq!(node_of(&api, "incoming"), "");
        api.finish_pod_deletion("worker", "default", "resident", &util::uid(&victim), false, false);
        schedule(&api, "default", "incoming").unwrap();
        assert_eq!(node_of(&api, "incoming"), "worker");
    }

    #[test]
    fn active_pressure_stops_placement_and_preemption_but_keeps_daemons() {
        for kind in ["MemoryPressure", "DiskPressure", "PIDPressure"] {
            let api = new_api();
            let mut worker = node("a");
            worker["status"]["conditions"].as_array_mut().unwrap().push(json!({"type":kind,"status":"True"}));
            add_node(&api, worker.clone());
            assert!(node_keeps_daemon_pod(&json!({}), &worker));
            add_pod(&api, "waiting", json!({"priority":10, "containers":[container("1m", "1Mi")]}));
            schedule(&api, "default", "waiting").unwrap();
            assert!(scheduled_message(&api, "waiting").contains(kind));
            assert!(events(&api, "Preempted").is_empty());
            let mut worker = api.get_object("", "nodes", "", "a").unwrap();
            worker["status"]["conditions"][1]["status"] = json!("False");
            api.update_status("", "nodes", worker).unwrap();
            schedule(&api, "default", "waiting").unwrap();
            assert_eq!(node_of(&api, "waiting"), "a");
        }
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
    fn runtime_class_overhead_counts_for_incoming_pods_and_preemption_victims() {
        for (resource, allocatable, app, incoming) in [
            ("cpu", "1", container("350m", "1Mi"), container("450m", "1Mi")),
            ("memory", "100Mi", container("10m", "35Mi"), container("10m", "45Mi")),
        ] {
            let api = new_api();
            let mut candidate = node("a");
            candidate["status"]["allocatable"][resource] = json!(allocatable);
            add_node(&api, candidate);
            for (class, cpu, memory) in [("resident", "150m", "15Mi"), ("incoming", "100m", "10Mi")] {
                api.create_object("node.k8s.io", "runtimeclasses", None, json!({
                    "metadata": {"name": class}, "handler": "test-runtime", "overhead": {"podFixed": {"cpu": cpu, "memory": memory}},
                })).unwrap();
            }
            add_pod(&api, "low", json!({"nodeName": "a", "runtimeClassName": "resident", "containers": [app]}));
            add_pod(&api, "high", json!({"priority": 10, "runtimeClassName": "incoming", "containers": [incoming]}));

            // Both overheads are needed to exceed the node's allocatable resource.
            assert!(matches!(schedule(&api, "default", "high").unwrap(), Outcome::Unschedulable));
            assert!(scheduled_message(&api, "high").contains(&format!("Insufficient {resource}")));
            assert!(evicted(&api, "low"));
            assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "a");
            schedule(&api, "default", "high").unwrap();
            assert_eq!(node_of(&api, "high"), "a");
        }
    }

    #[test]
    fn runtime_class_overhead_reserves_extended_resources_for_nominations_and_victims() {
        let api = new_api();
        let mut candidate = node("a");
        candidate["status"]["allocatable"]["example.com/device"] = json!("1");
        add_node(&api, candidate);
        api.create_object("node.k8s.io", "runtimeclasses", None, json!({
            "metadata": {"name": "isolated"}, "handler": "test-runtime",
            "overhead": {"podFixed": {"example.com/device": "1"}}
        })).unwrap();
        let spec = |priority| json!({
            "runtimeClassName": "isolated", "priority": priority, "containers": [container("1m", "1Mi")]
        });
        add_pod(&api, "resident", spec(0));
        schedule(&api, "default", "resident").unwrap();
        assert_eq!(node_of(&api, "resident"), "a");
        add_pod(&api, "preemptor", spec(10));
        schedule(&api, "default", "preemptor").unwrap();
        assert!(scheduled_message(&api, "preemptor").contains("Insufficient example.com/device"));
        assert!(evicted(&api, "resident"));
        assert_eq!(s(&get_pod(&api, "preemptor").unwrap(), "/status/nominatedNodeName"), "a");
        api.store().delete(&crate::kube::store::ObjectKey::new("", "pods", "default", "resident"), None).unwrap();

        add_pod(&api, "replacement", spec(0));
        schedule(&api, "default", "replacement").unwrap();
        assert!(scheduled_message(&api, "replacement").contains("Insufficient example.com/device"));
        schedule(&api, "default", "preemptor").unwrap();
        assert_eq!(node_of(&api, "preemptor"), "a");
    }

    #[test]
    fn pod_resize_infeasible_growth_only_reserves_held_resources_until_superseded() {
        let mut pod = json!({
            "metadata":{"generation":2},
            "spec":{"containers":[{"name":"app"}],"overhead":{"cpu":"10m"},
                "resources":{"requests":{"cpu":"3","memory":"64Mi"}}},
            "status":{"resources":{"requests":{"cpu":"200m","memory":"32Mi"}},
                "allocatedResources":{"cpu":"110m","memory":"48Mi"},
                "conditions":[{"type":"PodResizePending","status":"True","reason":"Infeasible","observedGeneration":2}]}
        });
        assert_eq!(accounted_pod_requests(&pod, true), (210, 48 * 1024 * 1024));
        pod["status"]["conditions"][0]["reason"] = json!("Deferred");
        assert_eq!(accounted_pod_requests(&pod, true), (3010, 64 * 1024 * 1024));
        pod["status"]["conditions"][0]["reason"] = json!("Infeasible");
        pod["metadata"]["generation"] = json!(3);
        assert_eq!(accounted_pod_requests(&pod, true), (3010, 64 * 1024 * 1024));
    }

    #[test]
    fn runtime_class_overhead_respects_pod_budgets_and_container_resize_grants() {
        let spec = json!({
            "containers": [container("100m", "8Mi")], "overhead": {"cpu": "100u", "memory": "1Mi"},
            "resources": {"requests": {"cpu": "500m"}, "limits": {"memory": "64Mi"}},
        });
        assert_eq!(pod_requests(&spec), (501, 9 * 1024 * 1024));
        let pod = json!({"spec": spec, "status": {"containerStatuses": [{
            "name": "c", "allocatedResources": {"cpu": "700m", "memory": "8Mi"},
            "resources": {"requests": {"cpu": "650m", "memory": "8Mi"}}, "state": {"running": {}}
        }]}});
        assert_eq!(accounted_pod_requests(&pod, true), (701, 9 * 1024 * 1024));
        assert_eq!(allocated_pod_requests(&pod), (701, 9 * 1024 * 1024));

        let limits_only = json!({"containers": [{"name": "c", "image": "x"}], "overhead": {"cpu": "100u"},
            "resources": {"limits": {"cpu": "500m", "memory": "64Mi"}}});
        assert_eq!(pod_requests(&limits_only), (501, 64 * 1024 * 1024));
    }

    #[test]
    fn runtime_class_overhead_rounds_the_combined_cpu_request_and_handles_large_legacy_values() {
        let spec = json!({"containers": [container("400u", "1Mi"), container("400u", "1Mi")], "overhead": {"cpu": "100u"}});
        assert_eq!(pod_requests(&spec), (1, 2 * 1024 * 1024));
        let huge = json!({
            "containers": [container("1e100", "1e100"), container("1e100", "1e100")],
            "overhead": {"cpu": "1e100", "memory": "1e100", "example.com/device": "1e100"}
        });
        let max = i128::from(i64::MAX);
        assert_eq!(pod_requests(&huge), (3 * max * 1000, 3 * max));
        assert_eq!(extended_requests(&huge), vec![("example.com/device".into(), max * 1000)]);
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
        let mut pod = get_pod(&api, "big").unwrap();
        let condition = util::condition(&pod, "PodScheduled").unwrap().clone();
        assert_eq!(condition["observedGeneration"], 1);
        assert!(matches!(schedule(&api, "default", "big").unwrap(), Outcome::Unschedulable));
        assert_eq!(get_pod(&api, "big").unwrap(), pod);
        pod["spec"]["containers"][0]["image"] = json!("updated");
        api.update_object("", "pods", pod).unwrap();
        assert!(matches!(schedule(&api, "default", "big").unwrap(), Outcome::Unschedulable));
        let updated = get_pod(&api, "big").unwrap();
        let refreshed = util::condition(&updated, "PodScheduled").unwrap();
        assert_eq!(refreshed["observedGeneration"], 2);
        assert_eq!(refreshed["lastTransitionTime"], condition["lastTransitionTime"]);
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
    fn host_ports_leave_excess_replicas_pending_until_teardown() -> anyhow::Result<()> {
        let api = new_api();
        for name in ["a", "b", "c"] {
            add_node(&api, node(name));
        }
        let spec = json!({"containers":[{"name":"app","image":"x","ports":[{"containerPort":5555,"hostPort":5555}]}]});
        for i in 0..10 {
            let name = format!("p{i}");
            add_pod(&api, &name, spec.clone());
            schedule(&api, "default", &name)?;
        }
        let mut assigned: Vec<_> = (0..10).map(|i| node_of(&api, &format!("p{i}"))).filter(|n| !n.is_empty()).collect();
        assigned.sort();
        assert_eq!(assigned, ["a", "b", "c"]);
        assert!(scheduled_message(&api, "p3").contains("free ports"));
        assert!(events(&api, "Preempted").is_empty());
        let mut direct = get_pod(&api, "p3").unwrap();
        direct["spec"]["nodeName"] = get_pod(&api, "p0").unwrap()["spec"]["nodeName"].clone();
        // Explicit nodeName bypasses scheduling. Kubelet admission still owns its port check.
        assert!(check_assignment(&api, &direct).is_ok());
        let holder = api.delete_named("", "pods", "default", "p0")?;
        assert!(util::is_deleting(&holder));
        assert!(matches!(schedule(&api, "default", "p3")?, Outcome::Unschedulable));
        let freed = s(&holder, "/spec/nodeName");
        api.finish_pod_deletion(freed, "default", "p0", &util::uid(&holder), false, false);
        schedule(&api, "default", "p3")?;
        assert_eq!(node_of(&api, "p3"), freed);
        Ok(())
    }

    #[test]
    fn host_port_preemption_spares_unrelated_lower_priority_pods() -> anyhow::Result<()> {
        let api = new_api();
        add_node(&api, node("a"));
        add_pod(&api, "unrelated", json!({"nodeName":"a","priority":0,"containers":[{"name":"app","image":"x"}]}));
        let app = json!({"name":"app","image":"x","ports":[{"containerPort":8080,"hostPort":5555}]});
        add_pod(&api, "holder", json!({"nodeName":"a","priority":1,"containers":[app]}));
        add_pod(&api, "high", json!({"priority":10,"containers":[app]}));
        assert!(matches!(schedule(&api, "default", "high")?, Outcome::Unschedulable));
        assert!(evicted(&api, "holder"));
        assert!(!evicted(&api, "unrelated"));
        assert_eq!(events(&api, "Preempted").len(), 1);
        assert_eq!(s(&get_pod(&api, "high").unwrap(), "/status/nominatedNodeName"), "a");
        Ok(())
    }

    #[test]
    fn host_ports_conflict_by_address_and_protocol_including_sidecars() -> anyhow::Result<()> {
        let peer = |ip, protocol| json!({"name":"server","image":"x","ports":[{"hostIP":ip,"protocol":protocol,"containerPort":80,"hostPort":5555}]});
        for (used, wanted, protocol, fits) in [
            ("", "192.0.2.1", "TCP", false),
            ("192.0.2.1", "0.0.0.0", "TCP", false),
            ("192.0.2.1", "192.0.2.1", "TCP", false),
            ("192.0.2.1", "192.0.2.2", "TCP", true),
            ("", "", "UDP", true),
        ] {
            let api = new_api();
            add_node(&api, node("a"));
            let mut sidecar = peer(used, "TCP");
            sidecar["restartPolicy"] = json!("Always");
            add_pod(&api, "holder", json!({"nodeName":"a","initContainers":[sidecar],"containers":[{"name":"app","image":"x"}]}));
            add_pod(&api, "next", json!({"containers":[peer(wanted, protocol)]}));
            schedule(&api, "default", "next")?;
            assert_eq!(node_of(&api, "next") == "a", fits, "{used:?} vs {wanted:?} {protocol}");
        }
        Ok(())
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

    fn capacity_cluster(nodes: &[&str], enabled: bool) -> anyhow::Result<ApiState> {
        let mut api = new_api();
        api.test_enable_csi();
        let group = crate::kube::controllers::csi::GROUP;
        api.create_object(group, "csidrivers", None, json!({
            "metadata": {"name": "test.csi"}, "spec": {"storageCapacity": enabled, "attachRequired": false}
        }))?;
        api.create_object(group, "storageclasses", None, json!({
            "metadata": {"name": "external"}, "provisioner": "test.csi", "volumeBindingMode": "WaitForFirstConsumer"
        }))?;
        for name in nodes {
            add_node(&api, node(name));
            api.create_object(group, "csinodes", None, json!({
                "metadata": {"name": name}, "spec": {"drivers": [{"name": "test.csi", "nodeID": name}]}
            }))?;
        }
        let mut claim = pvc("data", "external", "");
        claim["spec"]["resources"]["requests"]["storage"] = json!("1Gi");
        api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
        add_pod(&api, "consumer", claim_pod("data"));
        Ok(api)
    }

    fn selected_node(api: &ApiState) -> String {
        let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        crate::kube::controllers::csi::selected_node(&claim).to_owned()
    }

    fn limit_cluster(limit: i32) -> anyhow::Result<ApiState> {
        let mut api = new_api();
        api.test_enable_csi();
        add_node(&api, node("a"));
        api.create_object("storage.k8s.io", "csinodes", None, json!({
            "metadata": {"name": "a"}, "spec": {"drivers": [
                {"name": "test.csi", "nodeID": "a", "allocatable": {"count": limit}},
                {"name": "other.csi", "nodeID": "a"}
            ]}
        }))?;
        Ok(api)
    }

    fn limit_consumer(api: &ApiState, name: &str, ephemeral: bool, driver: &str) -> anyhow::Result<()> {
        let mut spec = claim_pod(name);
        let claim = if ephemeral {
            spec["volumes"] = json!([{"name":"data","ephemeral":{
                "volumeClaimTemplate":{"spec":pvc(name, "external", "")["spec"]}
            }}]);
            add_pod(api, name, spec);
            super::super::ephemeral_volume::reconcile(api, "default", name)?;
            api.get_object("", "persistentvolumeclaims", "default", &format!("{name}-data")).unwrap()
        } else {
            add_pod(api, name, spec);
            api.create_object("", "persistentvolumeclaims", Some("default"), pvc(name, "external", ""))?
        };
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": name}, "spec": {"storageClassName": "external",
                "capacity": {"storage": "2Gi"}, "accessModes": ["ReadWriteOnce"],
                "csi": {"driver": driver, "volumeHandle": name}}
        }))?;
        super::super::csi::bind(api, &claim, pv)?;
        Ok(())
    }

    #[test]
    fn csi_limit_counts_bound_and_generic_ephemeral_volumes_in_either_order() -> anyhow::Result<()> {
        for (first, second) in [(false, true), (true, false)] {
            let api = limit_cluster(1)?;
            limit_consumer(&api, "one", first, "test.csi")?;
            limit_consumer(&api, "two", second, "test.csi")?;
            schedule(&api, "default", "one")?;
            assert_eq!(get_pod(&api, "one").unwrap()["spec"]["nodeName"], "a");
            assert!(matches!(schedule(&api, "default", "two")?, Outcome::Unschedulable));
            assert!(scheduled_message(&api, "two").contains("node(s) exceed max volume count"));
        }
        Ok(())
    }

    #[test]
    fn csi_limit_counts_distinct_handles_across_pods_and_pending_attachments() -> anyhow::Result<()> {
        let api = limit_cluster(2)?;
        let place = |name| schedule(&api, "default", name);
        for name in ["one", "two", "three"] {
            limit_consumer(&api, name, false, "test.csi")?;
        }
        let attach = |name| api.create_object("storage.k8s.io", "volumeattachments", None, json!({
            "metadata": {"name": name}, "spec": {"nodeName":"a", "attacher":"test.csi",
                "source":{"persistentVolumeName":name}}
        }));
        attach("one")?;
        assert!(matches!(place("one")?, Outcome::Done));
        add_pod(&api, "shared", claim_pod("one"));
        assert!(matches!(place("shared")?, Outcome::Done));
        attach("two")?;
        assert!(matches!(place("three")?, Outcome::Unschedulable));
        api.delete_named("storage.k8s.io", "volumeattachments", "", "two")?;
        assert!(matches!(place("two")?, Outcome::Done));
        assert!(matches!(place("three")?, Outcome::Unschedulable));
        limit_consumer(&api, "other", false, "other.csi")?;
        assert!(matches!(place("other")?, Outcome::Done));
        Ok(())
    }

    #[test]
    fn csi_limit_blocks_delayed_provisioning_only_on_full_nodes() -> anyhow::Result<()> {
        let api = capacity_cluster(&["a", "b"], false)?;
        let mut node = api.get_object("storage.k8s.io", "csinodes", "", "a").unwrap();
        node["spec"]["drivers"][0]["allocatable"] = json!({"count":0});
        api.update_object("storage.k8s.io", "csinodes", node)?;
        schedule(&api, "default", "consumer")?;
        assert_eq!(selected_node(&api), "b");
        Ok(())
    }

    #[test]
    fn csi_capacity_filters_delayed_claims_before_node_selection() -> anyhow::Result<()> {
        let api = capacity_cluster(&["a"], true)?;
        let group = crate::kube::controllers::csi::GROUP;
        let publish = |name, class, topology: Value, capacity, maximum: Value| {
            api.create_object(group, "csistoragecapacities", Some("kube-system"), json!({
                "metadata": {"name": name}, "storageClassName": class, "nodeTopology": topology,
                "capacity": capacity, "maximumVolumeSize": maximum
            }))
        };
        let reject = || -> anyhow::Result<()> {
            assert!(matches!(schedule(&api, "default", "consumer")?, Outcome::Unschedulable));
            assert!(selected_node(&api).is_empty());
            assert!(scheduled_message(&api, "consumer").contains("node(s) did not have enough free storage"));
            Ok(())
        };
        reject()?;
        publish("small", "external", json!({}), "1Mi", Value::Null)?;
        publish("other", "another", json!({}), "2Gi", Value::Null)?;
        publish("no-topology", "external", Value::Null, "2Gi", Value::Null)?;
        publish("wrong-node", "external", json!({"matchLabels": {"kubernetes.io/hostname": "b"}}), "2Gi", Value::Null)?;
        publish("limited", "external", json!({}), "2Gi", json!("512Mi"))?;
        reject()?;
        publish("enough", "external", json!({"matchExpressions": [
            {"key": "kubernetes.io/hostname", "operator": "In", "values": ["a"]}
        ]}), "1Mi", json!("1Gi"))?;
        schedule(&api, "default", "consumer")?;
        assert_eq!(selected_node(&api), "a");
        Ok(())
    }

    #[test]
    fn csi_capacity_scores_competing_pools_again_for_new_claims() -> anyhow::Result<()> {
        let api = capacity_cluster(&["a", "b"], true)?;
        // The ordinary load tie-break favors a. Both have the driver and both fit.
        add_pod(&api, "resident", json!({"nodeName": "b", "containers": [container("10m", "1Mi")]}));
        let group = crate::kube::controllers::csi::GROUP;
        let publish = |name, capacity| api.create_object(group, "csistoragecapacities", Some("default"), json!({
            "metadata": {"name": name}, "storageClassName": "external",
            "nodeTopology": {"matchLabels": {"kubernetes.io/hostname": name}},
            "capacity": capacity, "maximumVolumeSize": "5Gi"
        }));
        let mut first = publish("a", "10Gi")?;
        publish("b", "100Gi")?;
        schedule(&api, "default", "consumer")?;
        assert_eq!(selected_node(&api), "b");
        for (name, expected) in [("second", "b"), ("third", "a")] {
            if name == "third" {
                first["capacity"] = json!("200Gi");
                api.update_object(group, "csistoragecapacities", first.clone())?;
            }
            api.create_object("", "persistentvolumeclaims", Some("default"), pvc(name, "external", ""))?;
            add_pod(&api, name, claim_pod(name));
            schedule(&api, "default", name)?;
            let claim = api.get_object("", "persistentvolumeclaims", "default", name).unwrap();
            assert_eq!(crate::kube::controllers::csi::selected_node(&claim), expected);
        }
        Ok(())
    }

    #[test]
    fn csi_capacity_skips_opted_out_drivers_and_existing_volumes() -> anyhow::Result<()> {
        let api = capacity_cluster(&["a"], false)?;
        schedule(&api, "default", "consumer")?;
        assert_eq!(selected_node(&api), "a");

        let api = capacity_cluster(&["a"], true)?;
        api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "existing"}, "spec": {"storageClassName": "external",
            "accessModes": ["ReadWriteOnce"], "capacity": {"storage": "1Gi"},
            "csi": {"driver": "test.csi", "volumeHandle": "id"}}
        }))?;
        schedule(&api, "default", "consumer")?;
        let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        assert_eq!(claim["spec"]["volumeName"], "existing");
        assert!(selected_node(&api).is_empty());
        Ok(())
    }

    #[test]
    fn generic_ephemeral_claim_waits_for_ownership_before_binding() -> anyhow::Result<()> {
        let api = new_api();
        add_node(&api, node("a"));
        let mut spec = claim_pod("unused");
        spec["volumes"] = json!([{"name":"data","ephemeral":{
            "volumeClaimTemplate":{"spec":pvc("unused", "local-path", "")["spec"]}
        }}]);
        add_pod(&api, "consumer", spec);
        let ns = "default";
        let foreign = api.create_object("", "persistentvolumeclaims", Some(ns), pvc("consumer-data", "local-path", ""))?;
        let reconcile = || crate::kube::controllers::ephemeral_volume::reconcile(&api, ns, "consumer");
        assert!(reconcile()?.is_some());
        assert!(matches!(schedule(&api, ns, "consumer")?, Outcome::Unschedulable));
        assert!(scheduled_message(&api, "consumer").contains("not controlled"));
        let get = || api.get_object("", "persistentvolumeclaims", ns, "consumer-data").unwrap();
        assert_eq!(get(), foreign);
        api.delete_named("", "persistentvolumeclaims", ns, "consumer-data")?;
        local_volume::reconcile_claim(&api, ns, "consumer-data")?;
        assert!(reconcile()?.is_none());
        let claim = get();
        assert_ne!(util::uid(&foreign), util::uid(&claim));
        assert!(matches!(schedule(&api, ns, "consumer")?, Outcome::Done));
        let assigned = get_pod(&api, "consumer").unwrap();
        assert_eq!(assigned["spec"]["nodeName"], "a");
        assert!(super::super::csi::assignment_covers(&assigned, "consumer-data", &util::uid(&claim)));
        Ok(())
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
    fn nfs_allows_shared_consumers_on_different_nodes_but_preserves_rwop() -> anyhow::Result<()> {
        for mode in ["ReadWriteMany", "ReadWriteOncePod"] {
            let api = new_api();
            api.create_object("", "persistentvolumes", None, json!({
                "metadata":{"name":"export"}, "spec":{"storageClassName":"shared",
                    "capacity":{"storage":"2Gi"}, "accessModes":[mode],
                    "nfs":{"server":"192.168.77.90","path":"/"}}}))?;
            let mut claim = pvc("data", "shared", "export");
            claim["spec"]["accessModes"] = json!([mode]);
            api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
            local_volume::reconcile_claim(&api, "default", "data")?;
            for host in ["a", "b"] {
                add_node(&api, node(host));
                let mut spec = claim_pod("data");
                spec["nodeSelector"] = json!({"kubernetes.io/hostname":host});
                spec["containers"][0]["volumeMounts"] = json!([{"name":"data","mountPath":"/mnt"}]);
                add_pod(&api, host, spec);
                schedule(&api, "default", host)?;
            }
            assert_eq!(node_of(&api, "a"), "a");
            assert_eq!(node_of(&api, "b"), if mode == "ReadWriteMany" { "b" } else { "" });
        }
        Ok(())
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
    fn unnamed_local_block_binds_only_matching_disks_and_obeys_delayed_affinity() -> anyhow::Result<()> {
        for delayed in [false, true] {
            let api = new_api();
            let mode = if delayed { "WaitForFirstConsumer" } else { "Immediate" };
            api.create_object("storage.k8s.io", "storageclasses", None, json!({
                "metadata":{"name":"disks"}, "provisioner":"kubernetes.io/no-provisioner", "volumeBindingMode":mode
            }))?;
            add_node(&api, node("a"));
            let mut claim = pvc("data", "disks", "");
            claim["spec"]["volumeMode"] = json!("Block");
            api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
            available_disk(&api, "files", "a", "disks", "pool");
            let disk = api.create_object("", "persistentvolumes", None, json!({
                "metadata":{"name":"raw"}, "spec":{"volumeMode":"Block", "storageClassName":"disks",
                    "capacity":{"storage":"2Gi"}, "accessModes":["ReadWriteOnce"],
                    "local":{"path":"/dev/loop1"}, "persistentVolumeReclaimPolicy":"Retain",
                    "nodeAffinity":{"required":{"nodeSelectorTerms":[{"matchExpressions":[
                        {"key":"kubernetes.io/hostname","operator":"In","values":["b"]}
                    ]}]}}
                }
            }))?;
            let mut invalid = disk["spec"].clone();
            invalid["local"]["path"] = json!("/srv/directory");
            api.create_object("", "persistentvolumes", None, json!({
                "metadata":{"name":"directory"}, "spec":invalid,
            }))?;
            local_volume::reconcile_volume(&api, "directory")?;
            let directory = api.get_object("", "persistentvolumes", "", "directory").unwrap();
            assert!(!local_volume::available_static_volume(&directory));
            local_volume::reconcile_volume(&api, "raw")?;
            local_volume::reconcile_claim(&api, "default", "data")?;
            let current = || api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
            assert_eq!(s(&current(), "/spec/volumeName"), if delayed { "" } else { "raw" });
            add_pod(&api, "consumer", claim_pod("data"));
            schedule(&api, "default", "consumer")?;
            assert_eq!(node_of(&api, "consumer"), "");
            add_node(&api, node("b"));
            schedule(&api, "default", "consumer")?;
            assert_eq!(node_of(&api, "consumer"), "b");
            let pv = api.get_object("", "persistentvolumes", "", "raw").unwrap();
            assert!(local_volume::bound_to(&pv, &current()));
            assert_eq!(local_volume::recorded_volume_uid(&current()), util::uid(&disk));
            assert!(!local_volume::mountable(&pv, &current()));
        }
        Ok(())
    }

    #[test]
    fn prebound_local_block_schedules_only_at_its_affinity_without_a_mountable_backing() -> anyhow::Result<()> {
        let api = new_api();
        add_node(&api, node("a"));
        api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "disks"}, "provisioner": "kubernetes.io/no-provisioner", "volumeBindingMode": "Immediate"
        }))?;
        api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name":"disk"}, "spec": {"volumeMode":"Block", "storageClassName":"disks",
                "capacity":{"storage":"2Gi"}, "accessModes":["ReadWriteOnce"], "persistentVolumeReclaimPolicy":"Retain",
                "local":{"path":"/srv/disk", "fsType":""},
                "nodeAffinity":{"required":{"nodeSelectorTerms":[{"matchExpressions":[
                    {"key":"kubernetes.io/hostname","operator":"In","values":["b"]}
                ]}]}}
            }
        }))?;
        let mut claim = pvc("data", "disks", "disk");
        claim["spec"]["volumeMode"] = json!("Block");
        api.create_object("", "persistentvolumeclaims", Some("default"), claim)?;
        for _ in 0..2 {
            local_volume::reconcile_volume(&api, "disk")?;
            local_volume::reconcile_claim(&api, "default", "data")?;
        }
        let claim = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        let pv = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(local_volume::bound_to(&pv, &claim));
        assert_eq!(local_volume::recorded_volume_uid(&claim), util::uid(&pv));
        assert!(local_volume::backing(&pv).is_none());
        assert!(!local_volume::mountable(&pv, &claim));
        assert!(!local_volume::has_finalizer(&pv, local_volume::RECLAIM_FINALIZER));
        let mut spec = claim_pod("data");
        spec["containers"][0]["volumeDevices"] = json!([{"name":"data","devicePath":"/dev/data"}]);
        add_pod(&api, "consumer", spec);
        schedule(&api, "default", "consumer")?;
        assert!(scheduled_message(&api, "consumer").contains("volume node affinity conflict"));
        add_node(&api, node("b"));
        schedule(&api, "default", "consumer")?;
        assert_eq!(node_of(&api, "consumer"), "b");
        Ok(())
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
    fn higher_priority_nominations_can_take_over_draining_victims() {
        let api = new_api();
        let mut worker = node("a");
        worker["status"]["allocatable"]["example.com/slot"] = json!("2");
        add_node(&api, worker);
        let spec = |priority| json!({
            "priority": priority,
            "containers": [{"name": "app", "image": "x", "resources": {"limits": {"example.com/slot": "1"}}}]
        });
        for name in ["low-a", "low-b"] {
            let mut resident = spec(1);
            resident["nodeName"] = json!("a");
            api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name, "finalizers": ["example.com/drain"]}, "spec": resident
            })).unwrap();
        }
        let nomination = |name| s(&get_pod(&api, name).unwrap(), "/status/nominatedNodeName").to_owned();
        for (name, priority) in [("mid-a", 2), ("mid-b", 2), ("high", 3)] {
            add_pod(&api, name, spec(priority));
            schedule(&api, "default", name).unwrap();
            assert_eq!(nomination(name), "a", "{name}");
            assert_eq!(node_of(&api, name), "");
        }
        assert_eq!(events(&api, "Preempted").len(), 2);
        for name in ["low-a", "low-b"] {
            assert!(util::is_deleting(&get_pod(&api, name).unwrap()));
        }
        // An additional peer cannot double-book the same future capacity.
        add_pod(&api, "mid-c", spec(2));
        schedule(&api, "default", "mid-c").unwrap();
        assert_eq!(nomination("mid-c"), "");
        schedule(&api, "default", "high").unwrap();
        assert_eq!(node_of(&api, "high"), "");
        for name in ["low-a", "low-b"] {
            api.store().delete(&ObjectKey::new("", "pods", "default", name), None).unwrap();
        }
        for name in ["mid-a", "mid-b", "high"] {
            schedule(&api, "default", name).unwrap();
        }
        assert_eq!(node_of(&api, "high"), "a");
        assert_eq!(["mid-a", "mid-b"].iter().filter(|name| node_of(&api, name) == "a").count(), 1);
        assert_eq!(events(&api, "Preempted").len(), 2);
    }

    #[test]
    fn preemption_does_not_nominate_capacity_held_by_ordinary_deletion() {
        let api = new_api();
        let mut worker = node("a");
        worker["status"]["allocatable"]["example.com/slot"] = json!("1");
        add_node(&api, worker);
        let containers = json!([{"name": "app", "image": "x", "resources": {"limits": {"example.com/slot": "1"}}}]);
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "resident", "finalizers": ["example.com/drain"]},
            "spec": {"nodeName": "a", "containers": containers}
        })).unwrap();
        api.delete_named("", "pods", "default", "resident").unwrap();
        add_pod(&api, "high", json!({"priority": 3, "containers": containers}));
        schedule(&api, "default", "high").unwrap();
        let high = get_pod(&api, "high").unwrap();
        assert_eq!(s(&high, "/status/nominatedNodeName"), "");
        assert_eq!(node_of(&api, "high"), "");
        assert!(events(&api, "Preempted").is_empty());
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
