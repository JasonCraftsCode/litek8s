//! Administrator-owned shared microVM groups. The RuntimeClass UID and
//! granted Namespace UID identify a group independently of object names.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{controllers::util::is_deleting, podsecurity, quantity, resources};

pub(super) const HANDLER: &str = "microvm-shared";
pub(super) const RESOURCE: &str = "shared-microvm-group";
pub(super) const CLASS_UID: &str = "litek8s.dev/microvm-shared-class-uid";
pub(super) const HOST_BUDGET: &str = "litek8s.dev/microvm-shared-host-budget";
pub(super) const NODE_GROUPS: &str = "litek8s.dev/microvm-shared-reservations";
pub(super) const RUN_KEYS: [&str; 2] = ["litek8s.dev/run-id", "litek8s.dev/attempt-id"];
pub(super) const DEDICATED: &str = "litek8s.dev/microvm-dedicated";
pub(super) const POD_STAMPS: [&str; 3] = [CLASS_UID, HOST_BUDGET, DEDICATED];
const NAMESPACE_UID: &str = "litek8s.dev/microvm-shared-namespace-uid";
const CPU: &str = "litek8s.dev/microvm-shared-cpu";
const MEMORY: &str = "litek8s.dev/microvm-shared-memory";
const IDLE: &str = "litek8s.dev/microvm-shared-idle-seconds";

const MIB: u64 = 1024 * 1024;
// The pinned guest kernel and crun launch path must coexist with the
// executable's file cache, even for a Pod with very small limits.
pub(super) const MIN_GUEST_MIB: u64 = 256;
pub(super) const MAX_GROUPS: usize = 1024;
const MAX_CPU_MILLI: u64 = u8::MAX as u64 * 1000;

/// The host cgroup covers the guest's fixed allowance, its workload pool
/// and the helper. Charge the entire pool once, including while it is idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostBudget {
    pub cpu_milli: u64,
    pub memory_bytes: u64,
}

pub type Reservations = BTreeMap<String, HostBudget>;

impl HostBudget {
    pub(super) fn new(cpu_milli: u64, memory_bytes: u64) -> Self {
        let guest_mib = (memory_bytes.div_ceil(MIB) + 64).max(MIN_GUEST_MIB);
        Self { cpu_milli: cpu_milli.max(250), memory_bytes: (guest_mib + 64).saturating_mul(MIB) }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn guest_mib(self) -> u64 {
        self.memory_bytes / MIB - 64
    }

    fn valid(self) -> bool {
        (250..=MAX_CPU_MILLI).contains(&self.cpu_milli)
            // Older guests keep their actual reservation until drained.
            && (192 * MIB..=Self::new(250, i64::MAX as u64).memory_bytes).contains(&self.memory_bytes)
            && self.memory_bytes.is_multiple_of(MIB)
    }
}

pub(super) fn valid_reservations(groups: &Reservations) -> bool {
    groups.len() <= MAX_GROUPS && groups.iter().all(|(uid, budget)| {
        !uid.is_empty() && uid.len() <= 128 && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && budget.valid()
    })
}

pub(super) fn reservations(node: &Value) -> Result<Reservations, String> {
    let encoded = annotation(node, NODE_GROUPS);
    if encoded.is_null() {
        return Ok(Reservations::new());
    }
    encoded.as_str().and_then(|s| serde_json::from_str(s).ok()).filter(valid_reservations)
        .ok_or_else(|| "node has invalid shared microVM reservations".into())
}

/// Retain the admitted budget even after the administrator deletes the class.
pub(super) fn pod_budget(pod: &Value) -> Result<HostBudget, String> {
    annotation(pod, HOST_BUDGET).as_str().and_then(|s| serde_json::from_str::<HostBudget>(s).ok())
        .filter(|budget| budget.valid()).ok_or_else(|| "Pod has invalid shared microVM host budget".into())
}

pub(super) struct GroupConfig<'a> {
    pub(super) namespace_uid: &'a str,
    pub(super) cpu_milli: i64,
    pub(super) memory_bytes: i64,
    pub(super) idle: Duration,
}

impl GroupConfig<'_> {
    pub(super) fn host_budget(&self) -> HostBudget {
        HostBudget::new(self.cpu_milli as u64, self.memory_bytes as u64)
    }
}

pub(super) struct Group<'a> {
    pub(super) class_uid: &'a str,
    pub(super) config: GroupConfig<'a>,
}

fn annotation<'a>(object: &'a Value, key: &str) -> &'a Value {
    &object["metadata"]["annotations"][key]
}

/// Persist the admitted handler independently of RuntimeClass deletion and
/// name reuse. Each bundled node derives the host budget from the Pod spec.
pub(super) fn dedicated(pod: &Value) -> bool {
    annotation(pod, DEDICATED) == "true"
}

/// Run metadata conveys no authority. Even a partial identity can only
/// restrict runtime selection, never grant access to a VM or namespace.
pub(super) fn agent_run(pod: &Value) -> bool {
    RUN_KEYS.iter().any(|key| !annotation(pod, key).is_null())
}

pub(super) fn check_dedicated(pod: &Value, class: Option<&Value>) -> Result<(), &'static str> {
    if (dedicated(pod) || agent_run(pod))
        && !class.is_some_and(|rc| rc["handler"] == "microvm" && !is_deleting(rc))
    {
        return Err("spec.runtimeClassName must select a live dedicated microvm handler");
    }
    Ok(())
}

pub(super) fn class_uid(pod: &Value) -> &Value {
    annotation(pod, CLASS_UID)
}

pub(super) fn is_shared(class: &Value) -> bool {
    class["handler"] == HANDLER
}

pub(super) fn parse(class: &Value) -> Result<GroupConfig<'_>, (&'static str, &'static str)> {
    let namespace_uid = annotation(class, NAMESPACE_UID).as_str()
        .filter(|uid| !uid.is_empty() && uid.trim() == *uid)
        .ok_or((NAMESPACE_UID, "must be the UID of the authorized Namespace"))?;
    let cpu = annotation(class, CPU);
    let cpu_milli = quantity::nonnegative_milli_value(cpu)
        .filter(|milli| cpu.is_string() && (1..=MAX_CPU_MILLI as i64).contains(milli)
            && quantity::cmp_exact(cpu, &Value::from(format!("{milli}m"))).is_some_and(|order| order.is_eq()))
        .ok_or((CPU, "must be a positive CPU quantity in whole millicores up to 255 CPUs"))?;
    let memory = annotation(class, MEMORY);
    let memory_bytes = quantity::positive_units(memory)
        .filter(|bytes| memory.is_string()
            && quantity::cmp_exact(memory, &Value::from(*bytes)).is_some_and(|order| order.is_eq()))
        .ok_or((MEMORY, "must be a positive memory quantity in whole bytes"))?;
    let idle = annotation(class, IDLE).as_str().and_then(|seconds| seconds.parse::<u32>().ok())
        .ok_or((IDLE, "must be a nonnegative integer number of seconds"))?;
    Ok(GroupConfig { namespace_uid, cpu_milli, memory_bytes, idle: Duration::from_secs(u64::from(idle)) })
}

pub(super) fn validate_class(class: &Value, old: Option<&Value>, errors: &mut Vec<String>) {
    if !is_shared(class) {
        return;
    }
    let config = match parse(class) {
        Ok(config) => config,
        Err((key, reason)) => {
            errors.push(format!("metadata.annotations[{key}]: Invalid value: {reason}"));
            return;
        }
    };
    // An existing group cannot switch namespaces or budgets while a node
    // still holds its previous configuration. Equivalent quantities are safe.
    if let Some(previous) = old.and_then(|old| parse(old).ok()) {
        for (changed, key) in [
            (config.namespace_uid != previous.namespace_uid, NAMESPACE_UID),
            (config.cpu_milli != previous.cpu_milli, CPU),
            (config.memory_bytes != previous.memory_bytes, MEMORY),
            (config.idle != previous.idle, IDLE),
        ] {
            if changed {
                errors.push(format!("metadata.annotations[{key}]: Invalid value: field is immutable"));
            }
        }
    }
}

pub(super) fn authorize<'a>(pod: &Value, class: &'a Value, namespace: Option<&Value>) -> Result<Group<'a>, &'static str> {
    if agent_run(pod) || dedicated(pod) {
        return Err("agent runs and dedicated microVM Pods cannot join a shared microVM");
    }
    let config = parse(class).map_err(|_| "shared microVM RuntimeClass has an invalid group grant")?;
    if !class.pointer("/metadata/name").and_then(Value::as_str)
        .is_some_and(|name| !name.is_empty() && pod["spec"]["runtimeClassName"] == name)
    {
        return Err("shared microVM RuntimeClass does not match the Pod's reference");
    }
    let class_uid = class.pointer("/metadata/uid").and_then(Value::as_str)
        .filter(|uid| !uid.is_empty() && !is_deleting(class))
        .ok_or("shared microVM RuntimeClass has no live identity")?;
    if podsecurity::untrusted(namespace) {
        return Err("shared microVMs are forbidden in untrusted namespaces");
    }
    let group = Group { class_uid, config };
    if !namespace.is_some_and(|ns| !is_deleting(ns)
        && ns["metadata"]["uid"] == group.config.namespace_uid
        && ns["metadata"]["name"].as_str().is_some_and(|name| !name.is_empty() && pod["metadata"]["namespace"] == name))
    {
        return Err("shared microVM RuntimeClass does not grant access to this Namespace UID");
    }
    Ok(group)
}

/// Resolve an admitted Pod using fresh class and namespace records. The
/// server's class stamp prevents joining a replacement class with the same name.
pub(super) fn for_pod<'a>(pod: &Value, class: Option<&'a Value>, namespace: Option<&Value>) -> Result<Option<Group<'a>>, &'static str> {
    check_dedicated(pod, class)?;
    if let Some(class) = class.filter(|class| is_shared(class)) {
        let group = authorize(pod, class, namespace)?;
        if class_uid(pod) != group.class_uid {
            return Err("Pod was not admitted for this shared microVM RuntimeClass UID");
        }
        return Ok(Some(group));
    }
    if !class_uid(pod).is_null() {
        return Err("Pod's shared microVM RuntimeClass is unavailable");
    }
    Ok(None)
}

/// CPU millicores and memory bytes reserved for a member of a shared VM.
/// An unrequested resource reserves a workload allowance plus fixed overhead.
pub(crate) fn requests(spec: &Value) -> (u64, u64) {
    let request = |name: &str, fallback: i128, round: fn(i128) -> i128| {
        let total = resources::request_nanos(spec, name);
        let overhead = spec["overhead"].get(name).and_then(resources::nanos_of).unwrap_or(0);
        let units = round(total) + if total == overhead { fallback } else { 0 };
        u64::try_from(units).unwrap_or(u64::MAX)
    };
    (request("cpu", 25, resources::milli_units), request("memory", 16 * 1024 * 1024, resources::units))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn microvm_agent_run_identity_survives_admission_and_cannot_be_removed() {
        let api = crate::kube::server::ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        for handler in ["crun", "microvm"] {
            api.create_object("node.k8s.io", "runtimeclasses", None, json!({
                "metadata":{"name":handler}, "handler":handler
            })).unwrap();
        }
        let mut pod = json!({
            "metadata":{"name":"run","annotations":{(RUN_KEYS[0]):"run-1",(RUN_KEYS[1]):"attempt-1"}},
            "spec":{"containers":[{"name":"agent","image":"test:v1"}]}
        });
        let create = |pod: &Value| api.create_object("", "pods", Some("default"), pod.clone());
        assert!(create(&pod).unwrap_err().message.contains("dedicated"));
        pod["spec"]["runtimeClassName"] = json!("crun");
        assert!(create(&pod).unwrap_err().message.contains("dedicated"));
        pod["spec"]["runtimeClassName"] = json!("microvm");
        let admitted = create(&pod).unwrap();
        assert!(dedicated(&admitted));
        for key in RUN_KEYS {
            let mut changed = admitted.clone();
            changed["metadata"]["annotations"].as_object_mut().unwrap().remove(key);
            assert!(api.update_object("", "pods", changed).unwrap_err().message.contains(key));
        }
    }

    #[test]
    fn dedicated_microvm_and_agent_runs_reject_runtime_class_replacement() {
        let dedicated_class = json!({"handler": "microvm"});
        let shared = json!({"handler": HANDLER});
        for key in [DEDICATED, RUN_KEYS[0], RUN_KEYS[1]] {
            let pod = json!({"metadata":{"annotations":{(key):"true"}}});
            assert!(for_pod(&pod, Some(&dedicated_class), None).unwrap().is_none());
            assert!(authorize(&pod, &shared, None).err().unwrap().contains("cannot join"));
            for class in [None, Some(shared.clone()), Some(json!({"handler":"crun"})),
                Some(json!({"handler":"microvm","metadata":{"deletionTimestamp":"now"}}))] {
                assert!(for_pod(&pod, class.as_ref(), None).err().unwrap().contains("dedicated"));
            }
        }
    }

    #[test]
    fn shared_microvm_host_budget_rounds_at_guest_boundaries_and_bounds_reports() {
        let minimum = HostBudget::new(1, 1);
        assert_eq!(minimum, HostBudget { cpu_milli: 250, memory_bytes: 320 * MIB });
        assert_eq!(HostBudget::new(251, 192 * MIB + 1), HostBudget { cpu_milli: 251, memory_bytes: 321 * MIB });
        let mut groups = Reservations::from([("a".into(), minimum)]);
        assert!(valid_reservations(&groups));
        groups.insert("b".into(), HostBudget { cpu_milli: 0, ..minimum });
        assert!(!valid_reservations(&groups));
        let too_many = (0..=MAX_GROUPS).map(|id| (id.to_string(), minimum)).collect();
        assert!(!valid_reservations(&too_many));
    }

    #[test]
    fn shared_microvm_requests_default_missing_workload_resources_and_round_once() {
        let spec = json!({"containers": [{"name": "app"}], "overhead": {"cpu": "100u", "memory": "2Mi"}});
        assert_eq!(requests(&spec), (26, 18 * 1024 * 1024));
        let spec = json!({
            "initContainers": [
                {"name": "sidecar", "restartPolicy": "Always", "resources": {"requests": {"cpu": "10m", "memory": "4Mi"}}},
                {"name": "init", "resources": {"requests": {"cpu": "200u", "memory": "2Mi"}}},
            ],
            "containers": [{"name": "app", "resources": {"limits": {"cpu": "400u", "memory": "8Mi"}}}],
            "overhead": {"cpu": "100u", "memory": "1Mi"},
        });
        assert_eq!(requests(&spec), (11, 13 * 1024 * 1024));
        let mut pod_level = spec;
        pod_level["resources"]["requests"] = json!({"cpu": "30m", "memory": "32Mi"});
        assert_eq!(requests(&pod_level), (31, 33 * 1024 * 1024));
    }

    #[test]
    fn an_admitted_pod_cannot_use_a_replacement_group() {
        let namespace = json!({"metadata": {"name": "trusted", "uid": "tenant"}});
        let class = json!({"handler": HANDLER, "metadata": {"name": "shared", "uid": "first", "annotations": {
            (NAMESPACE_UID): "tenant", (CPU): "1.5", (MEMORY): "512Mi", (IDLE): "45",
        }}});
        let pod = json!({"metadata": {"namespace": "trusted", "annotations": {(CLASS_UID): "first"}}, "spec": {"runtimeClassName": "shared"}});
        let group = for_pod(&pod, Some(&class), Some(&namespace)).unwrap().unwrap();
        assert_eq!((group.class_uid, group.config.namespace_uid), ("first", "tenant"));
        assert_eq!(group.config.cpu_milli, 1500);
        assert_eq!(group.config.memory_bytes, 512 * 1024 * 1024);
        assert_eq!(group.config.idle, Duration::from_secs(45));

        let mut replacement = class;
        replacement["metadata"]["uid"] = json!("second");
        assert!(for_pod(&pod, Some(&replacement), Some(&namespace)).is_err());
        replacement["handler"] = json!("crun");
        assert!(for_pod(&pod, Some(&replacement), Some(&namespace)).is_err());
    }
}
