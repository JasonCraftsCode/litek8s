//! One task per pod: brings the pod up (volumes, sandbox, init containers,
//! containers), restarts containers per `restartPolicy` with back-off, runs
//! probes, and reports status when it changes. It reacts to messages (pod
//! updates, container exits from the runtime's event stream, probe results)
//! and to its own retry timers.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::Context;
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use super::cdi;
use super::podcert;
use super::probe::{self, ProbeKind, ProbeResult, ProbeTarget};
use super::protocol::{Frame, Message};
use super::runtime::{
    ContainerInfo, ContainerLimits, ContainerSpec, ResourceTarget, GuestMemoryVolume, LABEL_ATTEMPT, LABEL_CONTAINER, LABEL_HASH, LABEL_NODE, LABEL_POD_NAME, LABEL_POD_NAMESPACE, LABEL_POD_UID, LABEL_ROLE,
    LABEL_RUNTIME_HANDLER, LABEL_SERVICE_ENV_HASH, LABEL_VOLUME_SOURCES_HASH, MountSource, MountSpec, PodRuntime, Propagation,
    RuntimeContainer, RuntimeContainerState, RuntimeHandlers, SandboxInfo, SandboxSpec, SupplementalGroupsPolicy,
};
use super::volumes::{self, Prepared};
use super::{Agent, ImageError, ImagePull, ImagePullPolicy, Link, PodView};
use crate::kube::controllers::util::hash_of;
use crate::kube::{microvm_shared, quantity, resize, resources};

pub(crate) enum PodMsg {
    Update(Value),
    Delete { force: bool },
    Evict(&'static str),
    StorageLimit { id: String, used: u64, limit: u64 },
    Died(String),
    Probe(ProbeResult),
    /// Something the worker waits for happened (an image pull finished).
    Wake,
    /// Refresh a projection or revisit a claim's binding or CSI resize.
    ObjectChanged { resource: String, namespace: String, name: String },
    /// The API feed restarted. Revisit mounted claims; a pod update does not.
    Resync,
}

// Older attempts stay available for logs. A newer generation means the
// worker finished stopping every peer before it began the next init sequence.
const RESTART_GENERATION: &str = "litek8s.container.restart-generation";
const MAX_BACKOFF: Duration = Duration::from_secs(300);
const MIN_STOP_GRACE_SECONDS: u64 = 2;
const CLEANUP_RETRY: Duration = Duration::from_secs(5);
const MAX_RETIRED_ATTEMPTS: usize = 32;
const TERMINAL_RELEASE_RETRY: Duration = Duration::from_secs(1);
const EFFECTIVE_SERVICE_ENV: &str = "effective-v1:";

/// Kubelet's default safe sysctls. Pod Security can be privileged, but a
/// sandbox must still own the namespace affected by every requested write.
/// The runtime's kernel (possibly inside a VM) determines isolation.
fn sandbox_sysctls(pod: &Value, release: &str) -> Result<Vec<(String, String)>, String> {
    let Some(entries) = pod.pointer("/spec/securityContext/sysctls").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let kernel = release.split_once('.').and_then(|(major, rest)| {
        let minor = rest.split(['.', '-', '+']).next()?;
        Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?))
    });
    let mut allowed = Vec::with_capacity(entries.len());
    for entry in entries {
        let raw = s(entry, "/name");
        // Safe names have no embedded separators. Mixed notation can name
        // a different key, so only normalize an entirely slash-separated path.
        let key = if raw.contains('.') { raw.to_owned() } else { raw.replace('/', ".") };
        let minimum = match key.as_str() {
            "kernel.shm_rmid_forced" | "net.ipv4.ip_local_port_range" | "net.ipv4.tcp_syncookies" |
            "net.ipv4.ping_group_range" | "net.ipv4.ip_unprivileged_port_start" => None,
            "net.ipv4.ip_local_reserved_ports" => Some((3, 16)),
            "net.ipv4.tcp_keepalive_time" | "net.ipv4.tcp_keepalive_intvl" | "net.ipv4.tcp_keepalive_probes" => Some((4, 5)),
            "net.ipv4.tcp_fin_timeout" | "net.ipv4.tcp_notsent_lowat" => Some((4, 6)),
            "net.ipv4.tcp_rmem" | "net.ipv4.tcp_wmem" | "net.ipv4.tcp_slow_start_after_idle" => Some((4, 15)),
            _ => return Err(format!("forbidden sysctl: {key:?} not allowlisted")),
        };
        if minimum.is_some_and(|min| kernel.is_none_or(|version| version < min)) {
            return Err(format!("forbidden sysctl: {key:?} requires a newer known kernel"));
        }
        let shared = if key.starts_with("net.") { "hostNetwork" } else { "hostIPC" };
        if pod["spec"][shared] == true {
            return Err(format!("forbidden sysctl: {key:?} not allowed with {shared} enabled"));
        }
        allowed.push((key, s(entry, "/value").to_string()));
    }
    Ok(allowed)
}

fn runtime_attempt(container: &RuntimeContainer) -> u32 {
    container.labels.get(LABEL_ATTEMPT).and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn is_sandbox(container: &RuntimeContainer) -> bool {
    container.labels.get(LABEL_ROLE).map(String::as_str) == Some("sandbox")
}


fn microvm_address(
    address: anyhow::Result<(Option<String>, Option<String>)>,
) -> anyhow::Result<(Option<String>, Option<String>)> {
    let (ip, ip_v6) = address.context("verify the running microVM sandbox address")?;
    anyhow::ensure!(ip.as_ref().is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok()) && ip_v6.is_none(),
        "running microVM sandbox has no valid IPv4 address");
    Ok((ip, ip_v6))
}

#[derive(Debug, Clone)]
enum State {
    Waiting { reason: String, message: Option<String> },
    Running { started_at: String },
    Terminated { exit_code: i64, reason: &'static str, message: Option<String>, started_at: Option<String>, finished_at: String, id: String },
}

struct Container {
    name: String,
    spec: Value,
    init: bool,
    /// An init container with `restartPolicy: Always` (a native sidecar).
    sidecar: bool,
    /// Added through `pods/ephemeralcontainers`: runs once, never restarts,
    /// and is not part of the pod's phase or readiness.
    ephemeral: bool,
    id: Option<String>,
    previous_id: Option<String>,
    attempts: u32,
    state: State,
    last_state: Option<State>,
    // Last termination before the current attempt, even after it completes.
    previous_exit: Option<Box<State>>,
    image_id: String,
    initial_user: Option<super::runtime::LinuxContainerUser>,
    image_pull: Option<ImagePull>,
    approval: Option<super::image_trust::Approved>,
    ready: bool,
    started: bool,
    started_tx: Option<watch::Sender<bool>>,
    probes: HashMap<ProbeKind, JoinHandle<()>>,
    counters: HashMap<ProbeKind, (u32, u32)>,
    backoff: Duration,
    next_start: Option<Instant>,
    running_since: Option<Instant>,
    pending_start: Option<PendingStart>,
    /// A running attempt keeps its old image until inspection confirms exit.
    /// The desired image stays in Worker::pod across retries and later edits.
    image_stop_deadline: Option<Instant>,
    effective_resources: Option<Value>,
    applied_limits: ContainerLimits,
    /// Last grant that is safe to use for a new attempt during a resize.
    start_resources: Option<Value>,
    restarting_for_resize: bool,
    resource_update_pending: bool,
}

#[derive(Clone, Copy)]
enum PendingStart {
    Adopted,
    Launched,
    Confirmed,
    DiscardUnstarted,
    Superseded { stop_confirmed: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartPreparation {
    Observe,
    Prepared,
    Resume,
}

impl Container {
    fn new(spec: &Value, init: bool) -> Self {
        let sidecar = init && spec.get("restartPolicy").and_then(Value::as_str) == Some("Always");
        Self {
            name: spec.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            spec: spec.clone(),
            init,
            sidecar,
            ephemeral: false,
            id: None,
            previous_id: None,
            attempts: 0,
            state: State::Waiting { reason: if init { "PodInitializing" } else { "ContainerCreating" }.into(), message: None },
            last_state: None,
            previous_exit: None,
            image_id: String::new(),
            initial_user: None,
            image_pull: None,
            approval: None,
            ready: false,
            started: false,
            started_tx: None,
            probes: HashMap::new(),
            counters: HashMap::new(),
            backoff: Duration::ZERO,
            next_start: None,
            running_since: None,
            pending_start: None,
            image_stop_deadline: None,
            effective_resources: None,
            applied_limits: ContainerLimits::default(),
            start_resources: None,
            restarting_for_resize: false,
            resource_update_pending: false,
        }
    }

    fn image(&self) -> &str {
        self.spec.get("image").and_then(Value::as_str).unwrap_or_default()
    }

    fn pull_policy(&self) -> ImagePullPolicy {
        match s(&self.spec, "/imagePullPolicy") {
            "Always" => ImagePullPolicy::Always,
            "Never" => ImagePullPolicy::Never,
            _ => ImagePullPolicy::IfNotPresent,
        }
    }

    fn running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    fn exit_code(&self) -> Option<i64> {
        match &self.state {
            State::Terminated { exit_code, .. } => Some(*exit_code),
            _ => None,
        }
    }

    fn matching_restart_action(&self, code: i64) -> Option<&str> {
        if self.ephemeral || !self.spec["restartPolicy"].is_string() {
            return None;
        }
        for rule in self.spec["restartPolicyRules"].as_array().into_iter().flatten() {
            let codes = &rule["exitCodes"];
            let contains = codes["values"].as_array().into_iter().flatten().any(|v| v.as_i64() == Some(code));
            let matches = match codes["operator"].as_str() {
                Some("In") => contains,
                Some("NotIn") => !contains,
                _ => false,
            };
            if matches {
                return rule["action"].as_str();
            }
        }
        None
    }

    /// Successful plain init containers advance to the next init. For other
    /// exits, the first matching rule takes priority over the container policy.
    fn should_restart(&self, pod_policy: &str, code: i64) -> bool {
        if self.ephemeral || (self.init && !self.sidecar && code == 0) {
            return false;
        }
        if let Some(policy) = self.spec["restartPolicy"].as_str() {
            if self.matching_restart_action(code) == Some("Restart") {
                return true;
            }
            match policy {
                "Always" => return true,
                "Never" => return false,
                "OnFailure" => return code != 0,
                _ => {}
            }
        }
        pod_policy == "Always" || (pod_policy == "OnFailure" && code != 0)
    }

    fn stop_probes(&mut self) {
        for (_, p) in self.probes.drain() {
            p.abort();
        }
        self.started_tx = None;
        self.counters.clear();
    }

    fn reset_completed_init(&mut self) {
        if self.init && !self.sidecar && self.exit_code() == Some(0) {
            self.state = State::Waiting { reason: "PodInitializing".into(), message: None };
            self.next_start = None;
        }
    }

    /// Stage child reductions before shrinking the parent. Never mix an
    /// increase on one axis with a release on another.
    fn resize_release(&self, actual: &Value, desired: &Value, limits: ContainerLimits) -> Option<(Value, ContainerLimits)> {
        let old = self.applied_limits;
        let shrink = |before, after| after > 0 && (before == 0 || after < before);
        let memory = shrink(old.memory, limits.memory);
        let cpu = shrink(old.nano_cpus, limits.nano_cpus);
        let request = resize::cpu_request(desired) < resize::cpu_request(actual);
        let intermediate = resize::memory_release(actual, desired);
        if !memory && !cpu && !request && intermediate.is_none() {
            return None;
        }
        let mut target = actual.clone();
        if let Some(release) = intermediate
            && let Some(value) = release["requests"].get("memory")
        {
            target["requests"]["memory"] = value.clone();
        }
        for (changed, field, name) in [(cpu, "limits", "cpu"), (memory, "limits", "memory"), (request, "requests", "cpu")] {
            if changed && let Some(value) = desired[field].get(name) {
                target[field][name] = value.clone();
            }
        }
        Some((target, ContainerLimits {
            memory: if memory { limits.memory } else { old.memory },
            nano_cpus: if cpu { limits.nano_cpus } else { old.nano_cpus },
        }))
    }

    fn needs_resize_restart(&self, desired: &Value, limits: ContainerLimits) -> bool {
        self.restarting_for_resize || self.effective_resources.as_ref().is_some_and(|actual| {
            resize::restart_required(&self.spec, actual, desired, self.applied_limits, limits)
        })
    }

    fn due(&self) -> bool {
        self.pending_start.is_none() && self.next_start.is_none_or(|t| t <= Instant::now())
    }
}

struct Worker<R: PodRuntime> {
    agent: Arc<Agent<R>>,
    pod: Value,
    uid: String,
    ns: String,
    name: String,
    tx: mpsc::UnboundedSender<PodMsg>,
    dir: PathBuf,
    volumes: Option<HashMap<String, Prepared>>,
    image_volumes: HashMap<String, Prepared>,
    image_volume_setup: Option<tokio::task::JoinHandle<Result<HashMap<String, Prepared>, String>>>,
    image_volume_retry: Option<(Instant, String)>,
    volume_wait_started: Option<Instant>,
    sandbox: Option<SandboxInfo>,
    /// A failed policy setup must be rolled back before another sandbox starts.
    rejected_sandbox: Option<String>,
    microvm: bool,
    sandbox_stopped: bool,
    terminal: bool,
    restart_all: bool,
    restart_generation: u64,
    last_reset: Option<(Instant, Duration)>,
    pending_exits: HashSet<String>,
    exit_retry_at: Option<Instant>,
    /// Attempts older than the current and previous log slots, by next retry.
    retired: HashMap<String, Instant>,
    /// One removal at a time. Its ID still counts toward the backlog limit.
    retired_removal: JoinSet<(String, bool)>,
    init: Vec<Container>,
    main: Vec<Container>,
    /// Set once every init container has completed.
    initialized: bool,
    dra: Option<super::dra::Prepared>,
    failed: Option<(String, String)>,
    blocked: Option<(String, String)>,
    start_time: String,
    condition_times: HashMap<String, (String, String)>,
    last_sent: Option<(Weak<Link>, Value)>,
    wake_at: Option<Instant>,
    /// An answer to a pending PodCertificateRequest arrived.
    certs_due_now: bool,
    node: Value,
    /// The pod's `imagePullSecrets` as last read (`None`: read them before
    /// the next pull).
    pull_secrets: Option<Vec<Value>>,
    /// Device plugins allocated every container before the first start.
    devices_admitted: bool,
    pod_cgroup_ready: bool,
    /// Last successfully applied parent budget. A deferred spec must
    /// never supply inherited limits to a fresh attempt.
    applied_budget: Option<Box<Value>>,
    resize_requested: bool,
    resize_grant: Option<String>,
    resize_condition: Option<(&'static str, Option<&'static str>, String)>,
}

/// An init container waiting for its image shows `PodInitializing`, as
/// with the kubelet, which publishes no status in the middle of a pull;
/// pull errors (`ErrImagePull`, `ImagePullBackOff`) show as they are.
fn init_shows_initializing(init: bool, reason: &str) -> bool {
    init && reason == "ContainerCreating"
}

fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

fn new_worker<R: PodRuntime>(
    agent: Arc<Agent<R>>,
    pod: Value,
    tx: mpsc::UnboundedSender<PodMsg>,
) -> Worker<R> {
    let uid = s(&pod, "/metadata/uid").to_string();
    let can_resize = agent.runtime().supports_resize();
    let desired_budget = &pod["spec"]["resources"];
    let budget = pod["status"].get("resources").filter(|v| v.is_object()).unwrap_or(desired_budget);
    let applied_budget = budget.is_object().then(|| Box::new(budget.clone()));
    let mut resize_requested = can_resize && (!resize::resources_equal(budget, desired_budget)
        || pod["status"].get("allocatedResources").is_some_and(|granted| {
            !resize::lists_equal(granted, &resources::allocation(&pod["spec"]))
        })
        || pod["status"]["conditions"].as_array().into_iter().flatten()
            .any(|c| matches!(s(c, "/type"), "PodResizePending" | "PodResizeInProgress")));
    let mut containers = |field: &str, init: bool, statuses: Option<&str>| -> Vec<Container> {
        pod.pointer(field)
            .and_then(Value::as_array)
            .map(|cs| cs.iter().map(|spec| {
                let mut c = Container::new(spec, init);
                if can_resize && let Some(statuses) = statuses {
                    let desired = resize::requirements(spec);
                    let prior = resize::status_for(&pod, statuses, &spec["name"]);
                    let allocated = prior.and_then(|status| status.get("allocatedResources"));
                    let effective = prior.and_then(|status| status.get("resources"));
                    let needs_grant = allocated.is_some_and(|a| !resize::lists_equal(a, &desired["requests"]))
                        || effective.is_some_and(|r| !resize::resources_equal(r, &desired));
                    resize_requested |= needs_grant;
                    c.start_resources = if needs_grant {
                        effective.filter(|r| allocated.is_none_or(|a| resize::requests_fit(r, a))).cloned()
                    } else {
                        Some(desired)
                    };
                }
                c
            }).collect())
            .unwrap_or_default()
    };
    let finished = matches!(s(&pod, "/status/phase"), "Succeeded" | "Failed");
    let mut w = Worker {
        dir: agent.config().root_dir.join("pods").join(&uid),
        node: agent.config().node.clone(),
        agent,
        ns: s(&pod, "/metadata/namespace").to_string(),
        name: s(&pod, "/metadata/name").to_string(),
        init: containers("/spec/initContainers", true, Some("initContainerStatuses")),
        main: containers("/spec/containers", false, Some("containerStatuses"))
            .into_iter()
            .chain(containers("/spec/ephemeralContainers", false, None).into_iter().map(|mut c| {
                c.ephemeral = true;
                c
            }))
            .collect(),
        initialized: false,
        dra: None,
        uid,
        tx,
        volumes: None,
        image_volumes: HashMap::new(),
        image_volume_setup: None,
        image_volume_retry: None,
        volume_wait_started: None,
        sandbox: None,
        rejected_sandbox: None,
        microvm: false,
        sandbox_stopped: false,
        terminal: finished,
        restart_all: false,
        restart_generation: 0,
        last_reset: None,
        pending_exits: HashSet::new(),
        exit_retry_at: None,
        retired: HashMap::new(),
        retired_removal: JoinSet::new(),
        failed: None,
        blocked: None,
        start_time: s(&pod, "/status/startTime").to_string(),
        condition_times: HashMap::new(),
        last_sent: None,
        wake_at: None,
        certs_due_now: false,
        pull_secrets: None,
        devices_admitted: false,
        pod_cgroup_ready: false,
        applied_budget,
        resize_requested,
        resize_grant: None,
        resize_condition: None,
        pod,
    };
    if w.start_time.is_empty() {
        w.start_time = now_str();
    }
    if w.init.is_empty() {
        w.initialized = true;
    }
    w
}

// Scheduling even a no-op resize wakes the Pod state machine. Keep the
// existing CSI wakeups and opt in only assigned local growth consumers.
fn resize_enabled<R: PodRuntime>(w: &Worker<R>) -> bool {
    let Some(volumes) = &w.volumes else { return false };
    w.agent.csi.is_some() || volumes.values().any(|volume| match volume {
        #[cfg(target_os = "linux")]
        Prepared::Media { publication, claim: Some(claim) } => !claim.read_only && publication.growth_enabled(),
        _ => false,
    })
}

pub(crate) async fn run<R: PodRuntime>(
    agent: Arc<Agent<R>>,
    pod: Value,
    tx: mpsc::UnboundedSender<PodMsg>,
    mut rx: mpsc::UnboundedReceiver<PodMsg>,
) {
    let mut w = new_worker(agent.clone(), pod, tx);
    let finished = w.terminal;
    let mut adopted = false;
    let mut sandbox_check = None;
    let mut resize_at = None;
    let mut resize_backoff = Duration::from_secs(2);
    let mut link = agent.subscribe_link();
    let mut service_links = agent.watch_service_links();
    let deleting = |pod: &Value| pod.pointer("/metadata/deletionTimestamp").is_some_and(|v| !v.is_null());
    let mut guard = agent.netpol().map(|policy| policy.watch_guard());
    let (removed, force) = loop {
        // Drain an oversized inventory in batches before choosing log slots again.
        if !adopted && w.retired.is_empty() {
            match w.adopt().await {
                Ok(()) => adopted = true,
                Err(error) => {
                    eprintln!("node-agent: adopting pod {}/{}: {error:#}", w.ns, w.name);
                    w.wake_in(Duration::from_secs(3));
                }
            }
        }
        if (adopted || !w.retired.is_empty()) && deleting(&w.pod) {
            break (false, false);
        }
        if adopted && w.exit_retry_at.is_some_and(|at| at <= Instant::now()) {
            w.exit_retry_at = None;
            for id in std::mem::take(&mut w.pending_exits) {
                w.on_exit(&id).await;
            }
        }
        let report_link = if adopted && !finished {
            if !w.terminal {
                let had_volumes = w.volumes.is_some();
                w.step().await;
                if !had_volumes && resize_enabled(&w) {
                    resize_at = Some(Instant::now());
                }
                if matches!(w.phase(), "Succeeded" | "Failed") {
                    w.terminal = true;
                    w.cancel_image_volume_setup().await;
                    resize_at = None;
                    for c in w.main.iter_mut().chain(w.init.iter_mut()) {
                        c.stop_probes();
                    }
                } else {
                    w.refresh_projections().await;
                }
            }
            w.publish_view();
            w.report().await
        } else {
            // The API already records the terminal status for adopted Pods.
            agent.link()
        };
        if adopted && w.terminal {
            // Also finish release for Pods whose terminal phase survived an
            // agent restart. Their recorded status is already authoritative.
            w.release_terminal_sandbox().await;
            if w.sandbox_stopped {
                if w.release_devices(false).await {
                    w.release_completed_resources(report_link.as_deref()).await;
                } else {
                    w.wake_in(CLEANUP_RETRY);
                }
            }
        }
        // A shared guest can disappear while the exit watcher is reconnecting.
        // Bound recovery even if the broadcast lagged or the generation was
        // swept before the watcher saw its death. Keep the deadline across probes.
        if adopted && !w.terminal && w.sandbox.as_ref().is_some_and(|sb| agent.runtime().container_scheme(&sb.id) == "microvm") {
            sandbox_check.get_or_insert_with(|| Instant::now() + Duration::from_secs(3));
        } else {
            sandbox_check = None;
        }
        let wake = w.wake_at.take().into_iter().chain(w.exit_retry_at).min();
        let cleanup = w.retired.iter().min_by_key(|(_, at)| **at);
        tokio::select! {
            msg = rx.recv() => match msg {
                None => break (false, false),
                Some(PodMsg::Delete { force }) => break (true, force),
                Some(PodMsg::Evict(condition)) => {
                    w.evict(format!("Node reported {condition} after reclamation")).await;
                }
                Some(PodMsg::StorageLimit { id, used, limit }) => {
                    // A disk scan can finish after the sampled attempt exits.
                    if let Some(c) = w.main.iter().chain(&w.init).find(|c| c.running() && c.id.as_ref() == Some(&id)) {
                        let message = format!("Container {} used {used} bytes of ephemeral-storage, exceeding its limit of {limit} bytes", c.name);
                        w.evict(message).await;
                    }
                }
                Some(PodMsg::Update(pod)) => w.update(pod).await,
                Some(PodMsg::Died(id)) => w.on_exit(&id).await,
                Some(PodMsg::Probe(result)) if !w.terminal => w.on_probe(result).await,
                Some(PodMsg::Probe(_)) => {}
                Some(PodMsg::Wake) => {}
                Some(PodMsg::Resync) => {
                    if !w.terminal && resize_enabled(&w) {
                        resize_at.get_or_insert_with(Instant::now);
                    }
                }
                Some(PodMsg::ObjectChanged { resource, namespace, name }) => {
                    if resource == "persistentvolumeclaims" {
                        if !w.terminal && namespace == w.ns && w.volumes.is_some()
                            && crate::kube::controllers::csi::claims(&w.pod).any(|claim| claim == name)
                        {
                            if !w.pending_exits.is_empty() {
                                w.exit_retry_at = Some(Instant::now());
                            }
                            if resize_enabled(&w) {
                                resize_at.get_or_insert_with(Instant::now);
                            }
                        }
                        continue;
                    }
                    let relevant = match resource.as_str() {
                        "clustertrustbundles" => volumes::uses_trust_bundles(&w.pod),
                        // An answer to this pod's request: `step` (no volumes
                        // yet) or the refresh picks it up now.
                        "podcertificaterequests" => {
                            if namespace == w.ns && podcert::waits_for(&w.dir, &name) {
                                w.certs_due_now = true;
                            }
                            false
                        }
                        _ => namespace == w.ns && volumes::uses_object(&w.pod, &resource, &name),
                    };
                    if relevant && !w.terminal && w.volumes.is_some() {
                        if let Ok(v) = w.prepare_volumes().await {
                            w.volumes = Some(v);
                        }
                    }
                }
            },
            result = async { w.image_volume_setup.as_mut().unwrap().await }, if w.image_volume_setup.is_some() => {
                w.image_volume_setup = None;
                let result = result.unwrap_or_else(|error| Err(error.to_string()));
                match result {
                    Ok(prepared) => {
                        w.image_volumes.extend(prepared);
                        w.image_volume_retry = None;
                    }
                    Err(error) => {
                        let message = format!("MountVolume.SetUp failed: {error}");
                        w.agent.pod_event(&w.ns, &w.name, &w.uid, "Warning", "FailedMount", message.clone()).await;
                        w.image_volume_retry = Some((Instant::now() + Duration::from_secs(10), message));
                    }
                }
            }
            _ = async {
                if let Some(guard) = &mut guard {
                    let _ = guard.changed().await;
                }
            }, if w.untrusted() && guard.is_some() => {}
            _ = sleep_until(wake) => {}
            _ = sleep_until(cleanup.map(|(_, at)| *at)), if cleanup.is_some() && w.retired_removal.is_empty() => {
                let id = cleanup.unwrap().0.clone();
                w.retired_removal.spawn(Worker::remove_retired(agent.runtime().clone(), id));
            }
            Some(result) = w.retired_removal.join_next(), if !w.retired_removal.is_empty() => {
                match result {
                    Ok((id, true)) => { w.retired.remove(&id); }
                    Ok((id, false)) => { w.retired.insert(id, Instant::now() + CLEANUP_RETRY); }
                    Err(error) => eprintln!("node-agent: old container removal task failed: {error}"),
                }
            }
            _ = sleep_until(sandbox_check) => {
                sandbox_check = None;
                if let Some(id) = w.sandbox.as_ref().map(|sb| sb.id.clone()) {
                    w.on_exit(&id).await;
                }
            }
            _ = sleep_until(resize_at) => {
                resize_at = None;
                if let Some(volumes) = &w.volumes {
                    let retry = super::csi::expansion::reconcile(&agent, &w.pod, volumes).await;
                    #[cfg(target_os = "linux")]
                    let retry = super::local_resize::reconcile(&agent, &w.pod, volumes).await || retry;
                    if retry {
                        resize_at = Some(Instant::now() + resize_backoff);
                        resize_backoff = (2 * resize_backoff).min(Duration::from_secs(60));
                    } else {
                        resize_backoff = Duration::from_secs(2);
                    }
                }
            }
            changed = link.changed() => {
                if changed.is_err() {
                    break (false, false);
                }
                // Reconnected: send the full status again.
                w.last_sent = None;
                if !w.terminal && resize_enabled(&w) {
                    resize_at = Some(Instant::now());
                }
            }
            ready = service_links.changed() => {
                if ready.is_err() {
                    break (false, false);
                }
            }
        }
    };
    w.teardown(force, removed, &mut rx).await;
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

// Workloads control both the file length and individual log line lengths.
// Bound allocation while reading, including for sparse termination files.
fn termination_text(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(4096).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn append_termination_log(tail: &mut Vec<u8>, chunk: &[u8]) {
    let suffix = &chunk[chunk.len().saturating_sub(2048)..];
    tail.drain(..(tail.len() + suffix.len()).saturating_sub(2048));
    tail.extend_from_slice(suffix);
}

fn teardown_deadline(pod: &Value, force: bool) -> Instant {
    let now = Instant::now();
    if force {
        return now;
    }
    let grace = pod.pointer("/metadata/deletionGracePeriodSeconds")
        .or_else(|| pod.pointer("/spec/terminationGracePeriodSeconds"))
        .and_then(Value::as_i64)
        .unwrap_or(30);
    let seconds = u64::try_from(grace).unwrap_or(1);
    now.checked_add(Duration::from_secs(seconds)).unwrap_or(now + Duration::from_secs(u32::MAX.into()))
}

async fn before_teardown_deadline<T>(deadline: &mut watch::Receiver<Instant>, work: impl Future<Output = T>) -> Option<T> {
    tokio::pin!(work);
    loop {
        let at = *deadline.borrow_and_update();
        if at <= Instant::now() {
            return None;
        }
        tokio::select! {
            biased;
            changed = deadline.changed() => if changed.is_err() { return None; },
            _ = tokio::time::sleep_until(at) => return None,
            result = &mut work => return Some(result),
        }
    }
}

async fn stop_with_teardown_deadline<R: PodRuntime>(rt: &R, id: &str, deadline: &mut watch::Receiver<Instant>) -> anyhow::Result<()> {
    loop {
        let remaining = deadline.borrow_and_update().saturating_duration_since(Instant::now());
        let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
        let stop = rt.stop(id, Duration::from_secs(seconds.max(MIN_STOP_GRACE_SECONDS)));
        tokio::pin!(stop);
        tokio::select! {
            result = &mut stop => return result,
            changed = deadline.changed() => if changed.is_err() { return stop.await; },
        }
    }
}

impl<R: PodRuntime> Worker<R> {
    async fn finish_teardown(&mut self, mut removed: bool, messages: &mut mpsc::UnboundedReceiver<PodMsg>) {
        use crate::kube::controllers::{csi, dra, util};

        use std::sync::atomic::{AtomicBool, Ordering};
        let volumes = self.volumes.take();
        // The handoff can remove the Pod's CSI finalizer, just like a
        // stopped notice. Both must wait for device cleanup.
        let devices_released = AtomicBool::new(false);
        let csi_cleanup = async {
            if let Some(csi) = &self.agent.csi {
                while csi.has_mounts(&self.uid) {
                    let can_defer = devices_released.load(Ordering::Acquire);
                    match csi.cleanup_with_link(&self.uid, self.agent.link().as_deref(), can_defer).await {
                        Ok(()) => break,
                        Err(error) => {
                            eprintln!("node-agent: CSI cleanup {}: {error:#}", self.uid);
                            tokio::time::sleep(CLEANUP_RETRY).await;
                        }
                    }
                }
            }
        };
        let device_cleanup = async {
            while !self.release_devices(true).await {
                tokio::time::sleep(CLEANUP_RETRY).await;
            }
        };
        // A Pod update can remove protection while the journal still owes
        // NodeUnprepare. Keep polling local cleanup until it completes.
        let dra_cleanup = async {
            while !self.release_dra().await {
                tokio::time::sleep(CLEANUP_RETRY).await;
            }
        };
        let file_cleanup = async {
            while let Err(error) = self.agent.runtime().remove_pod_image_volumes(&self.uid) {
                eprintln!("node-agent: removing image volumes of Pod {}: {error:#}", self.uid);
                tokio::time::sleep(CLEANUP_RETRY).await;
            }
            let rt = self.agent.runtime();
            if let Some(prepared) = volumes {
                for volume in prepared.into_values() {
                    if let Prepared::Named { volume, claim: None, .. } = volume {
                        let _ = rt.remove_volume(&volume).await;
                    }
                }
            } else if !self.microvm && matches!(rt.scheme(), "containerd" | "crun") {
                // A Pod deleted while the worker was down goes straight to
                // teardown. Recover its published emptyDirs without preparing
                // volumes again. Scratch names alone only carry a UID prefix.
                let expected: HashSet<_> = self.pod["spec"]["volumes"].as_array().into_iter().flatten()
                    .filter(|v| v["emptyDir"].is_object())
                    .map(|v| volumes::empty_dir_volume(&self.uid, s(v, "/name")))
                    .collect();
                if !expected.is_empty()
                    && let Ok(owned) = rt.list_volumes(&format!("{LABEL_POD_UID}={}", self.uid)).await
                {
                    for volume in owned.into_iter().filter(|v| expected.contains(v)) {
                        let _ = rt.remove_volume(&volume).await;
                    }
                }
            }
            let check_mounts = super::pod_dir_overlaps_kubelet(&self.agent.config().root_dir);
            #[cfg(target_os = "linux")]
            if self.dir.join(super::iscsi::MARKERS).exists() {
                let dir = self.dir.clone();
                // Login or logout can still be in flight after Pod cancellation.
                // Retain the directory for the orphan sweep on persistent errors.
                for _ in 0..3 {
                    let path = dir.clone();
                    match tokio::task::spawn_blocking(move || super::remove_pod_dir(&path, check_mounts, true)).await {
                        Ok(Ok(())) => return,
                        Ok(Err(e)) => eprintln!("node-agent: iSCSI teardown: {e:#}"),
                        Err(e) => eprintln!("node-agent: iSCSI teardown task: {e}"),
                    }
                    tokio::time::sleep(CLEANUP_RETRY).await;
                }
                return;
            }
            let _ = super::remove_pod_dir(&self.dir, check_mounts, true);
        };
        tokio::pin!(csi_cleanup, device_cleanup, dra_cleanup, file_cleanup);
        let mut csi_done = false;
        let mut devices_done = false;
        let mut dra_done = self.agent.dra.as_ref().is_none_or(|dra| !dra.has_claims(&self.uid));
        let mut files_done = false;
        let mut updated_pod = None;
        let mut messages_open = true;
        let mut link = self.agent.subscribe_link();
        let mut reports = tokio::time::interval_at(Instant::now() + CLEANUP_RETRY, CLEANUP_RETRY);
        reports.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut report_due = false;
        loop {
            let pod = updated_pod.as_ref().unwrap_or(&self.pod);
            let csi_protected = csi::pod_protected(pod);
            let dra_protected = dra::pod_protected(pod);
            let deleting = !removed && util::is_deleting(pod);
            let dra_released = dra_done && dra_protected && self.agent.dra.is_some();
            let report_pending = deleting && devices_done
                && (csi_done && csi_protected || dra_released);
            if files_done {
                if !deleting {
                    return;
                }
                if !csi_protected && !dra_protected {
                    if let Some(link) = self.agent.link() {
                        link.send(self.stopped_notice(false, false)).await;
                    }
                    return;
                }
            }
            if report_due && report_pending {
                reports.reset();
                let csi_released = csi_done && csi_protected && self.csi_cleanup_confirmed();
                if (csi_released || dra_released) && let Some(link) = self.agent.link() {
                    self.try_report_stopped(&link, csi_released, dra_released);
                }
            }

            // Keep local completions across reconnects. The server acknowledges
            // each release by removing its finalizer.
            report_due = tokio::select! {
                () = &mut csi_cleanup, if !csi_done => { csi_done = true; true }
                () = &mut device_cleanup, if !devices_done => {
                    devices_done = true;
                    devices_released.store(true, Ordering::Release);
                    true
                }
                () = &mut file_cleanup, if csi_done && devices_done && dra_done && !files_done => {
                    files_done = true;
                    false
                }
                () = &mut dra_cleanup, if devices_done && !dra_done => {
                    dra_done = true;
                    true
                }
                message = messages.recv(), if messages_open => {
                    match message {
                        Some(PodMsg::Update(pod)) => updated_pod = Some(pod),
                        Some(PodMsg::Delete { .. }) => removed = true,
                        None => { removed = true; messages_open = false; }
                        _ => {}
                    }
                    false
                }
                _ = link.changed(), if report_pending => true,
                _ = reports.tick(), if report_pending => true,
            };
        }
    }

    /// `remove` is the deleting-pod path: retry container removal, which
    /// escalates past a stuck stop, and only then drop exclusive devices.
    /// A container whose runtime state is unknown is still in the way.
    async fn release_devices(&self, remove: bool) -> bool {
        let Some(plugins) = &self.agent.device_plugins else { return true };
        if !plugins.manager.has_allocations(&self.uid) {
            return true;
        }
        let ours = |c: &RuntimeContainer| {
            c.labels.get(LABEL_POD_UID) == Some(&self.uid)
                && c.labels.get(LABEL_ROLE).is_none_or(|role| role != "sandbox")
        };
        let pending = |c: &RuntimeContainer| ours(c) && (c.state.is_active());
        let rt = self.agent.runtime();
        let result = async {
            let listed = rt.list().await?;
            let ids: Vec<String> = listed.iter().filter(|c| ours(c) && (remove || c.state.is_active())).map(|c| c.id.clone()).collect();
            if !ids.is_empty() {
                for id in &ids {
                    if remove {
                        // A stuck stop must still reach forced removal. The
                        // devices stay allocated until that removal succeeds.
                        if let Err(error) = rt.stop(id, Duration::from_secs(1)).await {
                            eprintln!("node-agent: device plugin stop {id} failed, forcing removal: {error:#}");
                        }
                        rt.remove(id).await?;
                    } else {
                        rt.stop(id, Duration::from_secs(1)).await?;
                    }
                }
                let again = rt.list().await?;
                anyhow::ensure!(!again.iter().any(pending), "pod still has running containers");
                if remove {
                    anyhow::ensure!(!again.iter().any(ours), "pod containers remain after removal");
                }
            }
            Ok::<_, anyhow::Error>(())
        }.await;
        if let Err(error) = result {
            eprintln!("node-agent: device plugin cleanup {}: {error:#}", self.uid);
            return false;
        }
        plugins.manager.prune(|uid| uid != self.uid);
        !plugins.manager.has_allocations(&self.uid)
    }

    fn csi_cleanup_confirmed(&self) -> bool {
        self.agent.csi.as_ref().map_or_else(
            || super::csi::NodeVolumes::verify_disabled(&self.agent.config().root_dir).is_ok(),
            |csi| !csi.has_mounts(&self.uid),
        )
    }

    async fn release_dra(&self) -> bool {
        let Some(dra) = &self.agent.dra else {
            return false;
        };
        match dra.cleanup(&self.uid, || false).await {
            Ok(()) => true,
            Err(error) => {
                eprintln!("node-agent: DRA cleanup {}: {error:#}", self.uid);
                false
            }
        }
    }

    fn stopped_notice(&self, csi_released: bool, dra_released: bool) -> Message {
        Message::PodTerminated {
            namespace: self.ns.clone(),
            name: self.name.clone(),
            uid: self.uid.clone(),
            csi_released,
            dra_released,
        }
    }

    fn try_report_stopped(&self, link: &Link, csi_released: bool, dra_released: bool) {
        // A full or disconnected session leaves protection in place. The
        // worker retries while polling both drivers independently.
        let _ = link.tx.try_send(Frame::Control(self.stopped_notice(csi_released, dra_released)));
    }

    async fn release_completed_resources(&mut self, report_link: Option<&Link>) {
        use crate::kube::controllers::{csi, dra};

        let csi_protected = csi::pod_protected(&self.pod);
        let dra_protected = dra::pod_protected(&self.pod);
        let release_dra = dra_protected
            || self.agent.dra.as_ref().is_some_and(|dra| dra.has_claims(&self.uid));
        if !csi_protected && !release_dra {
            return;
        }
        // Report each release as its driver completes so a pending unpublish
        // cannot hold a DRA claim after the sandbox and devices are released.
        tokio::join!(
            async {
                if !csi_protected {
                    return;
                }
                if let Some(csi) = &self.agent.csi
                    && let Err(error) = csi.cleanup_with_link(&self.uid, report_link, false).await
                {
                    eprintln!("node-agent: CSI cleanup {}: {error:#}", self.uid);
                    return;
                }
                if self.csi_cleanup_confirmed() && let Some(link) = report_link {
                    self.try_report_stopped(link, true, false);
                }
            },
            async {
                if release_dra && self.release_dra().await && dra_protected && let Some(link) = report_link {
                    self.try_report_stopped(link, false, true);
                }
            },
        );
        // Retry unfinished local cleanup and notices awaiting acknowledgement.
        self.wake_in(CLEANUP_RETRY);
    }

    fn volumes_cover_mounts(&self) -> bool {
        let Some(volumes) = &self.volumes else { return false };
        volumes::mounted_volume_names(&self.pod).iter().all(|name| volumes.contains_key(name))
    }

    // Match kubelet's Pod-wide attach and mount wait. A timeout alone
    // never rejects a Pod. Query the current binding over the live session.
    async fn attachment_exhausted(&mut self) -> bool {
        const WAIT: Duration = Duration::from_secs(123);
        if self.sandbox.is_some() || self.microvm || self.deleting() || self.phase() != "Pending"
            || self.volume_wait_started.is_none_or(|start| start.elapsed() < WAIT)
        {
            return false;
        }
        let (Some(csi), Some(link)) = (&self.agent.csi, self.agent.link()) else { return false };
        // Include queueing in the deadline. Never act on a reply from
        // a replaced session or turn an unavailable lookup into a verdict.
        let query = link.get_for_pod(&self.pod, super::csi::ATTACHMENT_EXHAUSTED, &self.ns, &self.name);
        let result = tokio::time::timeout(Duration::from_secs(5), query).await;
        if !self.agent.link().is_some_and(|current| Arc::ptr_eq(&link, &current)) {
            return false;
        }
        self.volume_wait_started = Some(Instant::now());
        if !matches!(result, Ok(Ok(Some(Value::Bool(true))))) {
            return false;
        }
        csi.refresh_limits.notify_one();
        true
    }

    async fn prepare_volumes(&self) -> Result<HashMap<String, Prepared>, String> {
        let mut volumes = self.agent.prepare_volumes(&self.pod, &self.dir, &self.node, self.microvm).await?;
        volumes.extend(self.image_volumes.clone());
        Ok(volumes)
    }

    /// Keep registry traffic off the Pod worker. Deletion can cancel setup
    /// before any mount is published, or clean up a completed mount by UID.
    fn image_volumes_ready(&mut self) -> bool {
        let images = volumes::image_volumes(&self.pod);
        let missing: Vec<_> = images.filter(|(name, _)| !self.image_volumes.contains_key(*name)).collect();
        if missing.is_empty() {
            return true;
        }
        let mounted = volumes::mounted_volume_names(&self.pod);
        let names: Vec<_> = missing.into_iter().map(|(name, _)| name)
            .filter(|name| mounted.contains(*name)).map(str::to_owned).collect();
        if names.is_empty() {
            return true;
        }
        if let Some((due, message)) = &self.image_volume_retry
            && *due > Instant::now()
        {
            self.blocked = Some(("ContainerCreating".into(), message.clone()));
            self.wake_in(due.saturating_duration_since(Instant::now()));
            return false;
        }
        if self.image_volume_setup.is_none() {
            let agent = self.agent.clone();
            let pod = self.pod.clone();
            self.image_volume_setup = Some(tokio::spawn(async move { agent.prepare_image_volumes(&pod, &names).await }));
        }
        self.blocked = Some(("ContainerCreating".into(), "Preparing image volumes".into()));
        false
    }

    async fn cancel_image_volume_setup(&mut self) {
        if let Some(setup) = self.image_volume_setup.take() {
            setup.abort();
            let _ = setup.await;
        }
    }

    /// Retire Pods in process order. A runtime can report a sandbox as
    /// stopped before its CNI/IPAM cleanup has succeeded. Keep retrying
    /// that step and retain all exited workload containers for logs.
    async fn release_terminal_sandbox(&mut self) {
        if self.sandbox_stopped {
            return;
        }
        let result = self.stop_runtime_sandboxes().await;
        match result {
            Ok(()) => {
                self.sandbox_stopped = true;
                self.agent.config().devices.release(&self.uid);
            }
            Err(error) => {
                eprintln!("node-agent: stopping terminal pod {}/{}: {error:#}", self.ns, self.name);
                self.wake_in(TERMINAL_RELEASE_RETRY);
            }
        }
    }

    async fn stop_runtime_sandboxes(&self) -> anyhow::Result<()> {
        let runtime = self.agent.runtime();
        let containers = runtime.list().await?;
        if self.terminal {
            self.publish_terminal_logs(&containers);
        }
        let ours = |container: &&RuntimeContainer| container.labels.get(LABEL_POD_UID) == Some(&self.uid);
        let grace = Duration::from_secs(1);
        for container in containers.iter().filter(ours).filter(|c| !is_sandbox(c) && (c.state.may_be_running())) {
            runtime.stop(&container.id, grace).await?;
        }
        let stopped = runtime.list().await?;
        for created in stopped.iter().filter(ours).filter(|c| !is_sandbox(c) && c.state == RuntimeContainerState::Created) {
            runtime.stop(&created.id, grace).await?;
            if let Some(info) = runtime.inspect(&created.id).await? {
                match info.state {
                    RuntimeContainerState::Created => {
                        anyhow::ensure!(
                            !self.main.iter().chain(&self.init).any(|c| c.id.as_ref() == Some(&created.id) && c.exit_code().is_some()),
                            "runtime still lists an exited workload as Created"
                        );
                        runtime.remove(&created.id).await?;
                    }
                    RuntimeContainerState::Exited => {}
                    _ => anyhow::bail!("Pod still has an active container"),
                }
            }
        }
        let confirmed = runtime.list().await?;
        anyhow::ensure!(
            !confirmed.iter().filter(ours).any(|c| !is_sandbox(c) && c.state.is_active()),
            "Pod still has running containers"
        );
        if self.terminal {
            self.publish_terminal_logs(&confirmed);
        }
        if let Some(policy) = self.agent.netpol() {
            policy.unregister(&self.uid);
        }
        for sandbox in confirmed.iter().filter(ours).filter(|c| is_sandbox(c)) {
            runtime.release_terminal_sandbox(&sandbox.id).await?;
            if crate::kube::egress::selected(&self.pod) {
                super::netpol::release_egress(&sandbox.id).await?;
            }
        }
        // An already recorded sandbox may no longer appear in the runtime list.
        if let Some(sandbox) = &self.sandbox
            && !confirmed.iter().any(|c| c.id == sandbox.id)
        {
            runtime.release_terminal_sandbox(&sandbox.id).await?;
            if crate::kube::egress::selected(&self.pod) {
                super::netpol::release_egress(&sandbox.id).await?;
            }
        }
        let remaining = runtime.list().await?;
        anyhow::ensure!(
            !remaining.iter().filter(ours).any(|c| c.state.is_active()),
            "Pod sandbox teardown is still pending"
        );
        // Unlike normal completion, eviction must return writable layers
        // and scratch space even if the user retains the failed Pod object.
        if self.failed.as_ref().is_some_and(|(reason, _)| reason == "Evicted") || self.pod["status"]["reason"] == "Evicted" {
            for container in remaining.iter().filter(ours).filter(|c| !is_sandbox(c)) {
                runtime.remove(&container.id).await?;
            }
            for (_, prepared) in self.volumes.iter().flatten() {
                if let Prepared::Named { volume, claim: None, .. } = prepared {
                    runtime.remove_volume(volume).await?;
                }
            }
        }
        Ok(())
    }

    /// Rebuild current and previous logs from distinct attempts after restart.
    fn publish_terminal_logs(&self, containers: &[RuntimeContainer]) {
        let mut chosen: HashMap<&str, BTreeMap<u32, &RuntimeContainer>> = HashMap::new();
        for container in containers {
            if container.labels.get(LABEL_POD_UID) != Some(&self.uid) || is_sandbox(container)
                || container.state == RuntimeContainerState::Created
            {
                continue;
            }
            let Some(name) = container.labels.get(LABEL_CONTAINER).filter(|name| !name.is_empty()) else {
                continue;
            };
            let attempt = runtime_attempt(container);
            chosen.entry(name).or_default().entry(attempt)
                .and_modify(|current| {
                    if (container.state == RuntimeContainerState::Running, &container.id)
                        > (current.state == RuntimeContainerState::Running, &current.id) {
                        *current = container;
                    }
                })
                .or_insert(container);
        }
        let mut view = self.pod_view();
        if let Some(previous) = self.agent.views.lock().unwrap().get(&self.uid).filter(|v| v.terminal) {
            view.containers.clone_from(&previous.containers);
        }
        for (name, attempts) in chosen {
            let mut attempts = attempts.into_values().rev();
            let current = attempts.next().unwrap();
            if let Some(slot) = self.main.iter().chain(&self.init).find(|c| c.name == *name)
                && slot.id.is_some() && slot.exit_code().is_some()
                && slot.attempts.saturating_sub(1) >= runtime_attempt(current)
            {
                view.containers.insert(name.to_string(), (slot.id.clone(), slot.previous_id.clone()));
                continue;
            }
            let current = Some(current.id.clone());
            let mut previous = attempts.next().map(|container| container.id.clone());
            if previous.is_none()
                && let Some((old_current, old_previous)) = view.containers.get(name)
                && *old_current == current
            {
                previous.clone_from(old_previous);
            }
            view.containers.insert(name.to_string(), (current, previous));
        }
        for c in self.main.iter().chain(self.init.iter()) {
            let (current, previous) = view.containers.entry(c.name.clone()).or_default();
            if current.is_none() {
                current.clone_from(&c.id);
            }
            if previous.is_none() && *current == c.id && *current != c.previous_id {
                previous.clone_from(&c.previous_id);
            }
        }
        self.agent.set_view(&self.uid, view);
    }

    fn wake_in(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.wake_at = Some(self.wake_at.map_or(at, |w| w.min(at)));
    }

    async fn prepare_dra(&self) -> anyhow::Result<super::dra::Prepared> {
        let dra = self.agent.dra.as_ref().context("DRA is disabled on this node")?;
        let link = self.agent.link().context("not connected to the API server")?;
        let request = json!({"name": self.name, "uid": self.uid});
        let response = link.get("dra-claim-context", &self.ns, &request.to_string()).await?
            .context("DRA claim context is unavailable")?;
        if let Some(error) = response["error"].as_str() {
            anyhow::bail!("{error}");
        }
        let claims = serde_json::from_value(response["claims"].clone()).context("invalid DRA claim context")?;
        dra.prepare(&self.uid, claims).await
    }

    fn restart_policy(&self) -> &str {
        match s(&self.pod, "/spec/restartPolicy") {
            "" => "Always",
            p => p,
        }
    }

    fn host_network(&self) -> bool {
        self.pod.pointer("/spec/hostNetwork").and_then(Value::as_bool) == Some(true)
    }

    fn pod_ip(&self) -> String {
        if self.host_network() {
            return self.agent.config().node_ip.clone();
        }
        self.sandbox.as_ref().and_then(|s| s.ip.clone()).unwrap_or_default()
    }

    fn container_hash(spec: &Value) -> String {
        hash_of(spec)
    }

    fn deleting(&self) -> bool {
        self.pod.pointer("/metadata/deletionTimestamp").is_some_and(|value| !value.is_null())
    }

    fn sandbox_supports_resize(&self) -> bool {
        !self.microvm && self.agent.runtime().supports_resize()
    }

    fn resize_hash(spec: &Value) -> String {
        let mut immutable = spec.clone();
        if let Some(fields) = immutable.as_object_mut() {
            fields.remove("resources");
        }
        format!("resize:{}", Self::container_hash(&immutable))
    }

    fn container_matches(pod: &Value, slot: &Container, container: &RuntimeContainer, resize: bool) -> bool {
        let Some(hash) = container.labels.get(LABEL_HASH) else { return false };
        if !resize {
            return *hash == Self::container_hash(&slot.spec);
        }
        if hash.starts_with("resize:") {
            return *hash == Self::resize_hash(&slot.spec);
        }
        if *hash == Self::container_hash(&slot.spec) {
            return true;
        }
        // Before its first resize an older attempt is identified by the
        // full spec with the resources that were reported for that ID.
        let field = if slot.init { "initContainerStatuses" } else { "containerStatuses" };
        let Some(status) = resize::status_for(pod, field, &slot.spec["name"]) else { return false };
        if s(status, "/containerID").strip_prefix("crun://") != Some(&container.id) {
            return false;
        }
        let Some(resources) = status.get("resources") else { return false };
        let mut original = slot.spec.clone();
        original["resources"] = resources.clone();
        *hash == Self::container_hash(&original)
    }

    fn spec_hash_mismatch(&self, container: &RuntimeContainer) -> bool {
        let Some(name) = container.labels.get(LABEL_CONTAINER) else { return false };
        let resize = self.agent.runtime().supports_resize_for(&container.id);
        self.main.iter().chain(&self.init).any(|slot| {
            slot.name == *name && !Self::container_matches(&self.pod, slot, container, resize)
        })
    }

    fn container_name(&self, c: &Container) -> String {
        format!("k8s_{}_{}_{}_{}_{}", c.name, self.name, self.ns, &self.uid[..8.min(self.uid.len())], c.attempts)
    }

    fn labels(&self) -> HashMap<String, String> {
        HashMap::from([
            (LABEL_POD_UID.to_string(), self.uid.clone()),
            (LABEL_POD_NAME.to_string(), self.name.clone()),
            (LABEL_POD_NAMESPACE.to_string(), self.ns.clone()),
            (LABEL_NODE.to_string(), self.agent.config().node_name.clone()),
        ])
    }

    async fn remove_retired(runtime: Arc<R>, id: String) -> (String, bool) {
        let result = runtime.remove(&id).await;
        // A lost reply can hide success, and a runtime may acknowledge a
        // removal still in progress. Only forget a confirmed absence.
        let gone = matches!(runtime.inspect(&id).await, Ok(None));
        if !gone && let Err(error) = result {
            eprintln!("node-agent: removing old container {id}: {error:#}");
        }
        (id, gone)
    }

    fn supplemental_groups_policy(&self) -> Result<Option<SupplementalGroupsPolicy>, String> {
        let supported = self.agent.runtime().runtime_handlers().supports_supplemental_groups_policy();
        match self.pod.pointer("/spec/securityContext/supplementalGroupsPolicy").filter(|v| !v.is_null()) {
            None => Ok(supported.then_some(SupplementalGroupsPolicy::Merge)),
            Some(v) if v == "Merge" => Ok(supported.then_some(SupplementalGroupsPolicy::Merge)),
            Some(v) if v == "Strict" && supported => Ok(Some(SupplementalGroupsPolicy::Strict)),
            Some(v) => Err(format!("SupplementalGroupsPolicy={v} is not supported on this node")),
        }
    }

    fn admission_failure(&self) -> Option<(String, String)> {
        let requested = s(&self.pod, "/spec/os/name");
        let os = s(&self.node, "/status/nodeInfo/operatingSystem");
        if !requested.is_empty() && requested != os {
            return Some(("PodOSNotSupported".into(), format!("Pod OS {requested} does not match node OS {os}")));
        }
        if let Err(message) = self.supplemental_groups_policy() {
            return Some(("SupplementalGroupsPolicyNotSupported".into(), message));
        }
        // The resize controller arbitrates changes to an existing allocation.
        if self.resize_requested || !s(&self.pod, "/status/startTime").is_empty() {
            return None;
        }
        let cpu = resources::milli_units(resources::request_nanos(&self.pod["spec"], "cpu"));
        let allocatable = self.agent.resources.lock().unwrap().as_ref()
            .and_then(super::pressure::Report::allocatable_cpu_milli).map(i128::from)
            .or_else(|| quantity::milli_of(&self.node["status"]["allocatable"]["cpu"]))?;
        (cpu > allocatable).then(|| ("OutOfcpu".into(), format!("Pod requests {cpu}m CPU, node has {allocatable}m allocatable")))
    }

    /// Pick up a sandbox and container attempts left by a previous agent
    /// (the API server restarted with its pods intact).
    async fn adopt(&mut self) -> anyhow::Result<()> {
        let runtime = self.agent.runtime().clone();
        let strict = runtime.reports_runtime_health();
        let mut mine: Vec<_> = runtime.list().await?.into_iter()
            .filter(|c| c.labels.get(LABEL_POD_UID) == Some(&self.uid))
            .collect();
        if self.terminal {
            self.publish_terminal_logs(&mine);
            return Ok(());
        }
        // A direct node assignment bypasses scheduling. Check admission before
        // the first sandbox, without disturbing adoption or deletion cleanup.
        if mine.is_empty() && !self.deleting() && matches!(s(&self.pod, "/status/phase"), "" | "Pending")
            && let Some(failure) = self.admission_failure()
        {
            self.failed = Some(failure);
            return Ok(());
        }
        if mine.iter().any(|sandbox| is_sandbox(sandbox) && sandbox.state == RuntimeContainerState::Unknown
            && runtime.container_scheme(&sandbox.id) == "microvm") {
            if self.deleting() {
                return Ok(());
            }
            anyhow::bail!("microVM sandbox inventory is temporarily unavailable");
        }
        let mut running_sandboxes = mine.iter().filter(|c| is_sandbox(c) && c.state == RuntimeContainerState::Running);
        let class = s(&self.pod, "/spec/runtimeClassName");
        let shared = !microvm_shared::class_uid(&self.pod).is_null();
        let dedicated = microvm_shared::dedicated(&self.pod) || microvm_shared::agent_run(&self.pod);
        let incompatible = |sandbox: &RuntimeContainer| {
            let vm = runtime.container_scheme(&sandbox.id) == "microvm";
            let handler = sandbox.labels.get(LABEL_RUNTIME_HANDLER).map(String::as_str);
            if dedicated {
                // A CRI handler is opaque to this node. Preserve ordinary CRI
                // forwarding, but never treat it as evidence for an agent run.
                let external = matches!(runtime.runtime_handlers(), RuntimeHandlers::External);
                shared || handler != Some("microvm") || (!vm && !external)
                    || (microvm_shared::agent_run(&self.pod) && (!vm || !self.untrusted()))
            } else if shared {
                !vm || handler != Some(microvm_shared::HANDLER)
            } else {
                vm && handler == Some(microvm_shared::HANDLER)
            }
        };
        if running_sandboxes.clone().any(incompatible) {
            if !self.deleting() {
                self.remove_runtime_objects(Duration::from_secs(MIN_STOP_GRACE_SECONDS)).await?;
            }
            return Ok(());
        }
        // Before local handler selection, a process sandbox could be created
        // even when the class requested isolation the node did not provide.
        // CRI always forwarded named handlers. An unlabelled local sandbox
        // needs a present, compatible class before it can start workloads.
        if !class.is_empty()
            && let Some(process_handler) = runtime.runtime_handlers().legacy_process_handler()
            && running_sandboxes.clone().any(|s| !s.labels.contains_key(LABEL_RUNTIME_HANDLER))
        {
            if self.deleting() {
                // Teardown can remove owned attempts without running hooks
                // inside a sandbox whose handler has not been verified.
                return Ok(());
            }
            let link = self.agent.link().context("disconnected from the API server")?;
            // An empty lookup can also mean the API could not obtain a
            // current snapshot. Retain the old attempts while retrying.
            let runtime_class = self.lookup_runtime_class(&link, class).await?
                .with_context(|| format!("cannot verify RuntimeClass {class:?} for the existing sandbox"))?;
            if !self.check_runtime_class_handler(class, &runtime_class).is_ok_and(|handler| handler == process_handler)
                || self.runtime_class_node_mismatch(&link, class, &runtime_class).await?.is_some()
            {
                self.remove_runtime_objects(Duration::from_secs(MIN_STOP_GRACE_SECONDS)).await?;
                return Ok(());
            }
        }
        let mut adopted = None;
        if let Some(sandbox) = running_sandboxes.next() {
            let address = runtime.sandbox_ips(&sandbox.id).await;
            if runtime.container_scheme(&sandbox.id) == "microvm" {
                // Inventory and the boot identity check are separate RPCs. A
                // transient failure must not bypass policy registration or
                // retire a workload whose guest is still running.
                match microvm_address(address) {
                    Ok(address) => adopted = Some((sandbox, address)),
                    Err(_) if self.deleting() => return Ok(()),
                    Err(error) => return Err(error),
                }
            } else if !strict || address.as_ref().is_ok_and(|(ip, _)| self.host_network() || ip.is_some()) {
                adopted = Some((sandbox, address.unwrap_or_default()));
            } else {
                // A temporarily unreachable runtime can still own a healthy
                // sandbox. Wait for it before removing inconsistent state.
                runtime.runtime_health().await?;
            }
        }
        let mut stopped_exits = HashMap::new();
        if let Some((sandbox, (ip, ip_v6))) = adopted {
            let sandbox = SandboxInfo { id: sandbox.id.clone(), ip, ip_v6 };
            if !self.deleting() {
                let stale: BTreeSet<_> = mine.iter().filter(|c| c.state.is_active() && self.spec_hash_mismatch(c)).map(|c| c.id.clone()).collect();
                for id in &stale {
                    runtime.remove(id).await.context("spec-hash-mismatched container is still present")?;
                }
                if !stale.is_empty() {
                    let current = runtime.list().await?;
                    anyhow::ensure!(!current.iter().any(|c| stale.contains(&c.id)), "spec-hash-mismatched container is still present");
                    mine.retain(|c| !stale.contains(&c.id));
                }
            }
            let protection = self.protect_sandbox(&sandbox).await;
            if let Err(error) = protection {
                if self.untrusted() && !self.deleting() {
                    self.stop_runtime_sandboxes().await?;
                    self.failed = Some(("WorkloadGuardUnavailable".into(), error.to_string()));
                    return Ok(());
                }
                eprintln!("node-agent: network policy of pod {}/{}: {error:#}", self.ns, self.name);
            }
            self.agent.track_container(&sandbox.id, &self.uid);
            self.microvm = runtime.container_scheme(&sandbox.id) == "microvm";
            self.sandbox = Some(sandbox);
        } else if !mine.is_empty() {
            if self.deleting() {
                return Ok(());
            }
            // A list result can lag a Start or an exit. Inspect each workload
            // before cleanup, and quiesce active attempts without deleting logs.
            for c in mine.iter_mut().filter(|c| !is_sandbox(c)) {
                let mut info = runtime.inspect(&c.id).await?;
                if info.as_ref().is_some_and(|i| i.state.is_active()) {
                    runtime.stop(&c.id, Duration::from_secs(MIN_STOP_GRACE_SECONDS)).await?;
                    info = runtime.inspect(&c.id).await?;
                }
                if let Some(info) = info {
                    anyhow::ensure!(!info.state.may_be_running(), "workload {} is still running", c.id);
                    c.state = info.state;
                    if info.state == RuntimeContainerState::Exited {
                        stopped_exits.insert(c.id.clone(), info);
                    }
                }
            }
            if stopped_exits.is_empty() {
                self.remove_runtime_objects(Duration::from_secs(MIN_STOP_GRACE_SECONDS)).await?;
                return Ok(());
            }
        }
        let stopped = self.sandbox.is_none();
        // An active process takes precedence over a stray Created attempt.
        // Otherwise use the newest attempt, preferring its exit to a duplicate
        // Created ID with the same attempt number.
        mine.sort_unstable_by(|a, b| {
            let key = |c: &RuntimeContainer| (
                c.state.may_be_running(), runtime_attempt(c),
                c.state == RuntimeContainerState::Exited,
                c.state == RuntimeContainerState::Running,
            );
            key(b).cmp(&key(a)).then_with(|| a.id.cmp(&b.id))
        });
        let generation = |c: &RuntimeContainer| c.labels.get(RESTART_GENERATION).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        self.restart_generation = mine.iter().map(generation).max().unwrap_or(0);
        let mut kept = HashSet::new();
        for slot in self.main.iter_mut().chain(self.init.iter_mut()) {
            let named = || mine.iter().filter(|c| !is_sandbox(c)
                && c.labels.get(LABEL_CONTAINER) == Some(&slot.name));
            let Some(current) = named().find(|c| {
                if stopped {
                    stopped_exits.contains_key(&c.id)
                } else {
                    Self::container_matches(&self.pod, slot, c, runtime.supports_resize_for(&c.id))
                }
            }) else {
                continue;
            };
            if stopped && slot.id.as_ref() == Some(&current.id) && slot.exit_code().is_some() {
                // Cleanup can retry without recording the same exit again.
                continue;
            }
            let attempt = runtime_attempt(current);
            let previous = named().find(|c| c.state == RuntimeContainerState::Exited
                && runtime_attempt(c) < attempt && (!stopped || stopped_exits.contains_key(&c.id)));
            kept.insert(&current.id);
            slot.attempts = attempt.saturating_add(1);
            if !slot.ephemeral && current.state == RuntimeContainerState::Exited && generation(current) < self.restart_generation {
                // This slot has not started in the new generation. Its old
                // exit cannot complete initialization or trigger another reset.
                slot.previous_id = Some(current.id.clone());
                continue;
            }
            slot.id = Some(current.id.clone());
            slot.pending_start = Some(PendingStart::Adopted);
            self.agent.track_container(&current.id, &self.uid);
            if let Some(previous) = previous {
                kept.insert(&previous.id);
                slot.previous_id = Some(previous.id.clone());
            }
        }
        // Re-list overflow after this batch drains. Never await old removals
        // on the Pod worker, including during adoption.
        for c in mine.iter().filter(|c| !stopped && !is_sandbox(c) && !kept.contains(&c.id)) {
            anyhow::ensure!(self.retired.len() < MAX_RETIRED_ATTEMPTS, "old container removals still pending");
            self.retired.insert(c.id.clone(), Instant::now());
        }
        // A later attempt proves that preceding plain init containers ran.
        // Their allocations may already be shared with that attempt.
        // Retained log attempts from a different VM cannot establish that
        // this guest has populated its memory-backed volumes.
        let vm_prefix = self.sandbox.as_ref().filter(|_| self.microvm).map(|sandbox| format!("{}.", sandbox.id));
        let in_sandbox = |c: &Container| c.id.as_deref().is_some_and(|id|
            vm_prefix.as_ref().is_none_or(|prefix| id.starts_with(prefix)));
        let inits_completed_before = if self.main.iter().any(|c| !c.ephemeral && in_sandbox(c)) {
            self.initialized = true;
            self.init.len()
        } else {
            self.init.iter().rposition(in_sandbox).unwrap_or(0)
        };
        for c in self.init[..inits_completed_before].iter_mut().filter(|c| !c.sidecar && c.id.is_none() && c.exit_code().is_none()) {
            c.state = State::Terminated {
                exit_code: 0,
                reason: "Completed",
                message: None,
                started_at: Some(now_str()),
                finished_at: now_str(),
                id: String::new(),
            };
        }
        let indices: Vec<(bool, usize)> = self
            .main
            .iter()
            .enumerate()
            .filter(|(_, c)| c.pending_start.is_some() || c.previous_id.is_some())
            .map(|(i, _)| (false, i))
            .chain(self.init.iter().enumerate().filter(|(_, c)| c.pending_start.is_some() || c.previous_id.is_some()).map(|(i, _)| (true, i)))
            .collect();
        for (init, i) in indices {
            let slot = if init { &self.init[i] } else { &self.main[i] };
            if let Some(previous) = mine.iter().find(|c| Some(&c.id) == slot.previous_id.as_ref()) {
                let info = if stopped {
                    stopped_exits.remove(&previous.id)
                } else {
                    runtime.inspect(&previous.id).await.ok().flatten().filter(|info| info.state == RuntimeContainerState::Exited)
                };
                if let Some(info) = info {
                    let state = self.terminated_state(slot, &previous.id, runtime_attempt(previous), info).await;
                    let slot = if init { &mut self.init[i] } else { &mut self.main[i] };
                    slot.last_state = Some(state);
                }
            }
            if (if init { &self.init[i] } else { &self.main[i] }).pending_start.is_none() {
                continue;
            }
            if stopped {
                let slot = if init { &mut self.init[i] } else { &mut self.main[i] };
                let id = slot.id.clone().expect("adopted exit has an ID");
                let info = stopped_exits.remove(&id).expect("adopted exit was inspected");
                slot.image_id.clone_from(&info.image_id);
                self.record_exit(&id, Some(info)).await;
            } else {
                self.reconcile_pending_start(init, i, StartPreparation::Observe).await;
            }
        }
        if self.microvm {
            for c in self.init[inits_completed_before..].iter_mut().filter(|c| !c.sidecar && !in_sandbox(c)) {
                c.reset_completed_init();
            }
        }
        if stopped && !mine.is_empty() {
            let policy = self.restart_policy();
            if !self.restart_all && let Some(init) = self.init.iter().find(|c| c.exit_code().is_some_and(|code| code != 0 && !c.should_restart(policy, code))) {
                self.failed = Some(("Failed".into(), format!("init container {} failed", init.name)));
            } else if !self.restart_all && policy == "Never" && !matches!(self.phase(), "Succeeded" | "Failed")
                && self.main.iter().any(|c| !c.ephemeral && c.exit_code().is_some())
                && !self.main.iter().any(|c| c.exit_code().is_some_and(|code| c.should_restart(policy, code)))
            {
                self.failed = Some(("PodSandboxLost".into(), "Pod sandbox stopped before all containers finished".into()));
            }
            if !matches!(self.phase(), "Succeeded" | "Failed") {
                self.stop_runtime_sandboxes().await?;
                if mine.iter().any(|c| is_sandbox(c) && runtime.container_scheme(&c.id) == "microvm") {
                    self.reset_microvm_init();
                }
            }
        }
        Ok(())
    }

    async fn update(&mut self, pod: Value) {
        if self.terminal {
            self.pod = pod;
            self.publish_terminal_logs(&[]);
            return;
        }
        let mut superseded = Vec::new();
        let mut replacements = Vec::new();
        let can_resize = self.sandbox_supports_resize();
        if can_resize && !resize::resources_equal(&self.pod["spec"]["resources"], &pod["spec"]["resources"]) {
            self.resize_requested = true;
            self.resize_grant = None;
        }
        for (containers, field) in [(&mut self.main, "/spec/containers"), (&mut self.init, "/spec/initContainers")] {
            let Some(specs) = pod.pointer(field).and_then(Value::as_array) else { continue };
            for (index, c) in containers.iter_mut().enumerate().filter(|(_, c)| !c.ephemeral) {
                let Some(spec) = specs.iter().find(|spec| s(spec, "/name") == c.name) else { continue };
                if can_resize && !resize::resources_equal(&c.spec["resources"], &spec["resources"]) {
                    if let Some(fields) = c.spec.as_object_mut() {
                        fields.insert("resources".into(), spec["resources"].clone());
                    }
                    self.resize_requested = true;
                    self.resize_grant = None;
                }
                // A plain init attempt that already started keeps its image.
                if c.init && !c.sidecar && c.pending_start.is_none() && (c.id.is_some() || matches!(c.state, State::Terminated { .. })) {
                    continue;
                }
                if c.image_stop_deadline.is_some() || s(spec, "/image") == c.image() {
                    continue;
                }
                c.image_pull = None;
                if let Some(id) = &c.id {
                    if let Some(pending) = c.pending_start {
                        if !matches!(pending, PendingStart::Superseded { .. }) {
                            c.pending_start = Some(PendingStart::Superseded { stop_confirmed: false });
                        }
                        c.state = State::Waiting { reason: "ContainerCreating".into(), message: None };
                        superseded.push(id.clone());
                    } else if c.running() {
                        // Keep the old attempt's hooks and ports until its
                        // preStop has run, even when the new spec differs.
                        replacements.push((c.init, index, id.clone()));
                        c.ready = false;
                        c.stop_probes();
                        continue;
                    }
                }
                c.spec = spec.clone();
                c.next_start = None;
                c.backoff = Duration::ZERO;
            }
        }
        for (init, index, id) in replacements {
            if self.agent.workers.lock().unwrap().get(&self.uid).is_some_and(|w| *w.force_delete.borrow()) {
                break;
            }
            // Each replacement gets its own grace period, even if an earlier
            // container used its entire budget.
            let deadline = teardown_deadline(&self.pod, false);
            let c = if init { &mut self.init[index] } else { &mut self.main[index] };
            c.image_stop_deadline = Some(deadline);
            let c = if init { &self.init[index] } else { &self.main[index] };
            let _ = self.stop_for_replacement(c, &id, true, deadline).await;
            // A successful stop may precede actual exit. Inspect even if the
            // runtime lost the stop reply or the exit notification.
            self.retry_exit(&id);
        }
        for id in superseded {
            self.retry_exit(&id);
        }
        for ec in pod.pointer("/spec/ephemeralContainers").and_then(Value::as_array).into_iter().flatten() {
            let name = s(ec, "/name");
            if !self.main.iter().any(|c| c.name == name) {
                let mut c = Container::new(ec, false);
                c.ephemeral = true;
                self.main.push(c);
            }
        }
        let metadata_changed = ["/metadata/labels", "/metadata/annotations"].iter().any(|p| self.pod.pointer(p) != pod.pointer(p));
        self.pod = pod;
        // downwardAPI volumes show labels and annotations: refresh them.
        if metadata_changed && self.volumes.is_some() && self.pod.pointer("/spec/volumes").is_some_and(|v| v.to_string().contains("\"fieldRef\"")) {
            if let Ok(v) = self.prepare_volumes().await {
                self.volumes = Some(v);
            }
        }
    }

    fn applied_budget(&self) -> &Value {
        self.applied_budget.as_deref().unwrap_or(&Value::Null)
    }

    /// Recovery and OOM scoring must use the same grants as new attempts.
    fn start_spec(&self) -> anyhow::Result<std::borrow::Cow<'_, Value>> {
        let spec = &self.pod["spec"];
        if !self.resize_requested && self.resize_condition.is_none() {
            return Ok(std::borrow::Cow::Borrowed(spec));
        }
        let mut granted = spec.clone();
        granted["resources"] = self.applied_budget().clone();
        for (field, slots) in [("containers", &self.main), ("initContainers", &self.init)] {
            for (index, slot) in slots.iter().filter(|slot| !slot.ephemeral).enumerate() {
                granted[field][index]["resources"] = slot.start_resources.clone()
                    .context("waiting for Pod resource allocation")?;
            }
        }
        Ok(std::borrow::Cow::Owned(granted))
    }

    fn prepare_pod_cgroup(&mut self) -> anyhow::Result<()> {
        if self.pod_cgroup_ready || !self.sandbox_supports_resize() {
            return Ok(());
        }
        self.agent.runtime().apply_pod_cgroup(&self.uid, self.start_spec()?.as_ref())?;
        self.pod_cgroup_ready = true;
        Ok(())
    }

    async fn reconcile_resource_resize(&mut self) {
        if !self.sandbox_supports_resize() || self.main.iter().chain(&self.init).any(|c| c.image_stop_deadline.is_some()) {
            return;
        }
        let mut work = Vec::new();
        let mut restarting = false;
        for (init, slots) in [(true, &self.init), (false, &self.main)] {
            for (index, c) in slots.iter().enumerate().filter(|(_, c)| !c.ephemeral) {
                restarting |= c.restarting_for_resize;
                if !c.running() && c.pending_start.is_none() {
                    continue;
                }
                let actual = c.effective_resources.as_ref().or(c.start_resources.as_ref());
                let limits = ContainerLimits::resolve(&c.spec["resources"], &self.pod["spec"]["resources"]);
                let interrupted = c.restarting_for_resize || c.resource_update_pending;
                if !interrupted && c.applied_limits == limits
                    && actual.is_some_and(|r| resize::resources_equal(r, &c.spec["resources"])) {
                    continue;
                }
                let desired = resize::requirements(&c.spec);
                if interrupted || c.applied_limits != limits || actual.is_none_or(|r| !resize::resources_equal(r, &desired)) {
                    let release = actual.and_then(|r| c.resize_release(r, &desired, limits));
                    work.push((init, index, desired, limits, release));
                }
            }
        }
        if work.is_empty() && !self.resize_requested && !restarting && self.resize_condition.is_none() {
            return;
        }

        let revision = resize::revision(&self.pod);
        if self.resize_grant.as_ref() != Some(&revision) {
            let grant = if let Some(link) = self.agent.link() {
                let request = json!({"name": self.name, "uid": self.uid, "revision": revision});
                link.get(resize::RESOURCE, &self.ns, &request.to_string()).await.ok().flatten()
            } else {
                None
            };
            let reason = match grant.as_ref().and_then(|result| result["reason"].as_str()) {
                Some("Infeasible") => Some("Infeasible"),
                Some(_) => Some("Deferred"),
                None if grant.is_none() => Some("Deferred"),
                None => None,
            };
            if let Some(reason) = reason {
                let message = grant.as_ref().and_then(|result| result["message"].as_str())
                    .unwrap_or("Waiting for resource allocation from the API server");
                self.resize_condition = Some(("PodResizePending", Some(reason), message.into()));
                self.wake_in(Duration::from_secs(if reason == "Infeasible" { 15 } else { 2 }));
                return;
            }
            self.resize_grant = Some(revision);
            self.resize_requested = false;
        }

        let entered_progress = self.resize_condition.as_ref().is_none_or(|(condition, _, _)| *condition != "PodResizeInProgress");
        self.resize_condition = Some(("PodResizeInProgress", None, String::new()));
        if entered_progress {
            self.report().await;
        }
        if let Err(error) = self.agent.runtime().check_pod_resize(&self.uid, &self.pod["spec"]) {
            self.resource_resize_error(error);
            return;
        }
        let mut releasing = false;
        for (init, index, desired, limits, release) in &work {
            let (init, index) = (*init, *index);
            let slot = if init { &self.init[index] } else { &self.main[index] };
            if slot.resource_update_pending && slot.running() && !slot.restarting_for_resize {
                // An interrupted crun update may have applied only some fields.
                // Restore the last committed settings before using them to plan releases.
                let id = slot.id.as_ref().expect("running container has an ID");
                let actual = slot.effective_resources.as_ref().expect("running crun container has resources");
                let actual = ResourceTarget { declared: actual, limits: slot.applied_limits };
                if let Err(error) = self.agent.runtime().update_resources(id, actual, actual, &Self::resize_hash(&slot.spec)).await {
                    self.resource_resize_error(error);
                    return;
                }
                let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
                slot.resource_update_pending = false;
            }
            if let Some((release, stage)) = release {
                let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
                // Decide against the final target so a mixed change requires
                // at most one restart, with no intermediate attempt.
                let restart = slot.needs_resize_restart(desired, *limits);
                slot.start_resources = (!restart).then(|| release.clone());
                if let Err(error) = self.apply_resource_resize(init, index, release, *stage, restart).await {
                    self.resource_resize_error(error);
                    releasing = true;
                }
                let slot = if init { &self.init[index] } else { &self.main[index] };
                releasing |= slot.restarting_for_resize && slot.running();
            }
            // The cgroup may still be alive while an earlier start is being confirmed.
            let slot = if init { &self.init[index] } else { &self.main[index] };
            releasing |= slot.pending_start.is_some();
        }
        // Confirm the releases before increasing another container's memory,
        // including when the increase would be applied by a new attempt.
        if releasing {
            self.wake_in(Duration::from_secs(2));
            return;
        }
        // Release child memory before shrinking the parent, and raise
        // the parent ceiling before granting any larger attempts.
        if let Err(error) = self.agent.runtime().apply_pod_cgroup(&self.uid, &self.pod["spec"]) {
            self.resource_resize_error(error);
            return;
        }
        self.pod_cgroup_ready = true;
        self.applied_budget = self.pod["spec"].get("resources").filter(|r| r.is_object()).cloned().map(Box::new);
        for slot in self.init.iter_mut().chain(&mut self.main).filter(|c| !c.ephemeral) {
            slot.start_resources = Some(resize::requirements(&slot.spec));
        }
        for (init, index, desired, limits, _) in work {
            let slot = if init { &self.init[index] } else { &self.main[index] };
            let restart = slot.needs_resize_restart(&desired, limits);
            if let Err(error) = self.apply_resource_resize(init, index, &desired, limits, restart).await {
                self.resource_resize_error(error);
            }
        }
        if self.resize_condition.as_ref().is_some_and(|(_, reason, _)| reason.is_none())
            && !self.init.iter().chain(&self.main).any(|c| c.restarting_for_resize)
        {
            self.resize_condition = None;
        }
    }

    fn resource_resize_error(&mut self, error: anyhow::Error) {
        self.resize_condition = Some(("PodResizeInProgress", Some("Error"), format!("{error:#}")));
        self.wake_in(Duration::from_secs(2));
    }

    async fn apply_resource_resize(&mut self, init: bool, index: usize, desired: &Value, limits: ContainerLimits, restart: bool) -> anyhow::Result<()> {
        let slot = if init { &self.init[index] } else { &self.main[index] };
        if !slot.running() {
            return Ok(());
        }
        let id = slot.id.as_ref().expect("running container has an ID");
        let actual = slot.effective_resources.as_ref().expect("running crun container has resources");
        if restart {
            return self.restart_for_resource_resize(init, index, &id.clone()).await;
        }
        if slot.applied_limits == limits && resize::resources_equal(actual, desired) {
            return Ok(());
        }
        let result = self.agent.runtime().update_resources(id,
            ResourceTarget { declared: actual, limits: slot.applied_limits },
            ResourceTarget { declared: desired, limits }, &Self::resize_hash(&slot.spec)).await;
        let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
        slot.resource_update_pending = result.is_err();
        if result.is_ok() {
            slot.effective_resources = Some(desired.clone());
            slot.applied_limits = limits;
        }
        result
    }

    async fn stop_for_replacement(&self, c: &Container, id: &str, first: bool, deadline: Instant) -> anyhow::Result<()> {
        let force = self.agent.workers.lock().unwrap().get(&self.uid).map(|w| w.force_delete.subscribe());
        let work = self.run_replacement_stop(c, id, first, deadline);
        let Some(mut force) = force else { return work.await };
        tokio::select! {
            biased;
            _ = force.wait_for(|forced| *forced) => anyhow::bail!("Pod force-deleted during container replacement"),
            result = work => result,
        }
    }

    async fn run_replacement_stop(&self, c: &Container, id: &str, first: bool, deadline: Instant) -> anyhow::Result<()> {
        let rt = self.agent.runtime();
        if first && deadline > Instant::now() && let Some(hook) = c.spec.pointer("/lifecycle/preStop").filter(|v| v.is_object()) {
            let target = self.hook_target(c, id);
            let _ = tokio::time::timeout_at(deadline, probe::run_handler(&**rt, hook, &target, deadline.saturating_duration_since(Instant::now()))).await;
        }
        rt.stop(id, deadline.saturating_duration_since(Instant::now())).await
    }

    async fn restart_for_resource_resize(&mut self, init: bool, index: usize, id: &str) -> anyhow::Result<()> {
        let rt = self.agent.runtime().clone();
        let c = if init { &mut self.init[index] } else { &mut self.main[index] };
        let first = !c.restarting_for_resize;
        rt.mark_resize_restart(id)?;
        c.restarting_for_resize = true;
        let c = if init { &self.init[index] } else { &self.main[index] };
        self.stop_for_replacement(c, id, first, teardown_deadline(&self.pod, false)).await?;
        self.on_exit(id).await;
        if (if init { &self.init[index] } else { &self.main[index] }).running() {
            self.wake_in(Duration::from_secs(2));
        }
        Ok(())
    }

    /// Restart in the same sandbox. Stop application containers before
    /// sidecars and never launch a replacement while any old attempt is
    /// active or its exit is uncertain. Keep the ordinary log rotation.
    async fn reset_containers(&mut self) {
        let rt = self.agent.runtime().clone();
        let mut targets = Vec::new();
        for c in self.main.iter_mut().chain(self.init.iter_mut().rev()).filter(|c| !c.ephemeral) {
            c.stop_probes();
            c.ready = false;
            if (c.running() || c.pending_start.is_some()) && let Some(id) = &c.id {
                targets.push(id.clone());
            }
        }
        for id in targets {
            let _ = rt.stop(&id, Duration::ZERO).await;
            let mut status = rt.inspect(&id).await;
            if matches!(&status, Ok(Some(info)) if info.state == RuntimeContainerState::Created) {
                let _ = rt.remove(&id).await;
                status = rt.inspect(&id).await;
            }
            match status {
                Ok(info) if info.as_ref().is_none_or(|c| !c.state.is_active()) => {
                    self.pending_exits.remove(&id);
                    self.record_container_exit(&id, info).await;
                }
                _ => {
                    self.wake_in(TERMINAL_RELEASE_RETRY);
                    return;
                }
            }
        }
        let delay = self.last_reset.filter(|(at, _)| at.elapsed() < Duration::from_secs(600))
            .map_or(Duration::ZERO, |(_, next)| next);
        let next = if delay.is_zero() { Duration::from_secs(10) } else { (delay * 2).min(MAX_BACKOFF) };
        self.last_reset = Some((Instant::now(), next));
        self.restart_generation = self.restart_generation.saturating_add(1);
        self.restart_all = false;
        self.initialized = self.init.is_empty();
        for c in self.main.iter_mut().chain(&mut self.init).filter(|c| !c.ephemeral) {
            c.state = State::Waiting { reason: "RestartingAllContainers".into(), message: None };
            c.running_since = None;
            c.started = false;
            c.next_start = Some(Instant::now() + delay);
            c.backoff = Duration::ZERO;
        }
        self.wake_in(delay);
    }

    async fn step(&mut self) {
        // spec.activeDeadlineSeconds: the pod fails once it has been active
        // that long, and its containers are stopped.
        if self.failed.is_none() && !self.succeeded() {
            if let Some(deadline) = self.pod.pointer("/spec/activeDeadlineSeconds").and_then(Value::as_i64) {
                let started = chrono::DateTime::parse_from_rfc3339(&self.start_time).map(|t| t.with_timezone(&chrono::Utc)).unwrap_or_else(|_| chrono::Utc::now());
                let left = deadline - (chrono::Utc::now() - started).num_seconds();
                if left <= 0 {
                    self.failed = Some(("DeadlineExceeded".into(), format!("Pod was active on the node longer than the specified deadline")));
                } else {
                    self.wake_in(Duration::from_secs(left as u64));
                }
            }
        }
        if matches!(self.phase(), "Succeeded" | "Failed") {
            return;
        }
        self.blocked = None;
        if self.restart_all {
            self.report().await;
            self.reset_containers().await;
            return;
        }
        if let Err(error) = self.rollback_rejected_sandbox().await {
            self.failed_sandbox(error).await;
            return;
        }
        if self.sandbox.is_none() {
            // A dead sandbox can leave its workloads alive. Preserve their
            // log slots and confirm their exits before launching replacements.
            let lost: Vec<_> = self.init.iter().chain(&self.main)
                .filter(|c| c.running()).filter_map(|c| c.id.clone()).collect();
            for id in lost {
                let _ = self.agent.runtime().stop(&id, Duration::from_secs(1)).await;
                self.on_exit(&id).await;
            }
            // StopContainer can succeed before the process exits.
            if self.init.iter().chain(&self.main).any(Container::running) {
                self.wake_in(TERMINAL_RELEASE_RETRY);
                return;
            }
            if matches!(self.phase(), "Succeeded" | "Failed") {
                return;
            }
        }
        // Check replacement sandboxes too. Leave running sandboxes alone
        // during adoption and allow normal teardown of older Pods.
        let sysctls = if self.sandbox.is_none() {
            match sandbox_sysctls(&self.pod, s(&self.node, "/status/nodeInfo/kernelVersion")) {
                Ok(sysctls) => sysctls,
                Err(message) => {
                    self.failed = Some(("SysctlForbidden".into(), message));
                    return;
                }
            }
        } else {
            Vec::new()
        };
        if self.untrusted() {
            let guarded = self.agent.runtime().scheme() == "crun"
                && self.agent.netpol().is_some_and(|policy| policy.guard_ready(&self.uid))
                && self.sandbox.as_ref().is_none_or(|sandbox| sandbox.ip_v6.is_none());
            if !guarded {
                let message = "the required IPv4 crun workload guard is unavailable";
                if self.sandbox.is_some() {
                    self.failed = Some(("WorkloadGuardUnavailable".into(), message.into()));
                } else {
                    self.blocked = Some(("CreateContainerConfigError".into(), message.into()));
                    self.wake_in(Duration::from_secs(2));
                }
                return;
            }
        }
        if crate::kube::egress::selected(&self.pod) {
            if !self.untrusted() || !self.agent.netpol().is_some_and(|policy| policy.gateway_ready(&self.uid)) {
                self.failed = Some(("WorkloadGuardUnavailable".into(), "restricted egress requires the gateway guard".into()));
                return;
            }
            if let Some(sandbox) = &self.sandbox {
                let ip = sandbox.ip.as_deref().unwrap_or_default();
                if let Err(error) = super::netpol::protect_egress(&self.pod, &sandbox.id, self.agent.runtime().sandbox_netdev(&sandbox.id), ip).await {
                    self.failed = Some(("WorkloadGuardUnavailable".into(), error.to_string()));
                    return;
                }
            }
            self.wake_in(Duration::from_secs(3));
        }
        if !self.agent.external_policy_ready() {
            self.blocked = Some(("ContainerCreating".into(), "The selected kube-router NetworkPolicy provider is unready".into()));
            self.wake_in(Duration::from_secs(3));
            return;
        }
        // A reconnect snapshot is one list. Starting now would bake in the
        // empty or partial Service links from the previous connection.
        if !self.agent.service_links_ready() {
            self.blocked = Some(("ContainerCreating".into(), "waiting for the Service environment from the API server".into()));
            return;
        }
        if let Err(error) = self.agent.runtime().validate_pod(&self.pod) {
            self.blocked = Some(("CreateContainerConfigError".into(), error.to_string()));
            return;
        }
        if self.sandbox.is_some() && !crate::kube::microvm_shared::class_uid(&self.pod).is_null() {
            let grant = match self.agent.link() {
                Some(link) => self.read_shared_vm_grant(&link, s(&self.pod, "/spec/runtimeClassName")).await,
                None => Ok(None),
            };
            match grant {
                Ok(Some(reply)) if reply["error"].is_string() => {
                    self.failed = Some(("SharedMicrovmGrantRevoked".into(), s(&reply, "/error").into()));
                    return;
                }
                Ok(Some(reply)) if reply["class_uid"] == *crate::kube::microvm_shared::class_uid(&self.pod) => {}
                _ => {
                    self.blocked = Some(("ContainerCreating".into(), "waiting for the current shared microVM group grant".into()));
                    self.wake_in(Duration::from_secs(3));
                    return;
                }
            }
        }
        let (runtime_handler, shared_vm) = if self.sandbox.is_none() {
            match self.resolve_runtime_handler().await {
                Ok(handler) => handler,
                Err(error) => {
                    self.failed_sandbox(error).await;
                    return;
                }
            }
        } else {
            (String::new(), None)
        };
        if self.sandbox.is_none() {
            let microvm = matches!(runtime_handler.as_str(), "microvm" | "microvm-shared")
                && matches!(self.agent.runtime().runtime_handlers(), RuntimeHandlers::CrunWithMicrovm);
            if microvm != self.microvm {
                // A replacement RuntimeClass must not reuse backing storage prepared for another backend.
                self.volumes = None;
                self.microvm = microvm;
            }
        }
        if !self.devices_admitted {
            if self.init.iter().chain(self.main.iter()).any(|c| c.id.is_some()) {
                self.devices_admitted = true;
            } else {
                match self.admit_devices().await {
                    Ok(()) => self.devices_admitted = true,
                    Err(message) => {
                        self.blocked = Some(("CreateContainerConfigError".into(), message));
                        self.wake_in(Duration::from_secs(3));
                        return;
                    }
                }
            }
        }
        if self.dra.is_none() && crate::kube::controllers::dra::needs_preparation(&self.pod) {
            match self.prepare_dra().await {
                Ok(prepared) => self.dra = Some(prepared),
                Err(error) => {
                    // Only the local identity conflict has a message safe
                    // to publish. Driver errors can contain private details.
                    let warning = error.downcast_ref::<super::dra::PreviousClaim>()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "Failed to prepare dynamic resources for this Pod".into());
                    self.agent.pod_event(
                        &self.ns, &self.name, &self.uid, "Warning",
                        "FailedPrepareDynamicResources", warning,
                    ).await;
                    self.blocked = Some(("ContainerCreating".into(), format!("DRA preparation failed: {error:#}")));
                    self.wake_in(Duration::from_secs(3));
                    return;
                }
            }
        }
        if !self.volumes_cover_mounts() {
            if !self.image_volumes_ready() {
                return;
            }
            if self.sandbox.is_none() && self.agent.csi.is_some()
                && crate::kube::controllers::csi::claims(&self.pod).next().is_some()
            {
                self.volume_wait_started.get_or_insert_with(Instant::now);
            }
            match self.prepare_volumes().await {
                Ok(v) => {
                    self.volume_wait_started = None;
                    self.volumes = Some(v);
                }
                Err(e) => {
                    if self.attachment_exhausted().await {
                        let reason = "VolumeAttachmentLimitExceeded";
                        let message = "Pod was rejected: the node reached its CSI volume attachment limit";
                        self.failed = Some((reason.into(), message.into()));
                        self.agent.pod_event(&self.ns, &self.name, &self.uid, "Warning", reason, message.into()).await;
                        return;
                    }
                    self.blocked = Some(("ContainerCreating".into(), format!("MountVolume.SetUp failed: {e}")));
                    self.wake_in(Duration::from_secs(2));
                    return;
                }
            }
        }
        if self.sandbox.is_none() {
            match self.run_sandbox(runtime_handler, shared_vm, sysctls).await {
                Ok(sb) => {
                    self.sandbox = Some(sb);
                    self.pod_cgroup_ready = false;
                }
                Err(error) => {
                    self.failed_sandbox(error).await;
                    return;
                }
            }
        }

        self.reconcile_resource_resize().await;
        if let Err(error) = self.prepare_pod_cgroup() {
            self.blocked = Some(("ContainerCreating".into(), format!("Pod cgroup setup failed: {error:#}")));
            self.wake_in(Duration::from_secs(2));
            return;
        }
        if !self.initialized {
            for i in 0..self.init.len() {
                let c = &self.init[i];
                if c.sidecar {
                    if !c.running() && c.due() {
                        if !self.start(true, i).await {
                            return;
                        }
                    } else if !c.running() {
                        self.wake_until(true, i);
                        return;
                    }
                    if !self.init[i].started {
                        return;
                    }
                    continue;
                }
                match c.exit_code() {
                    Some(0) => continue,
                    Some(code) if !c.should_restart(self.restart_policy(), code) => {
                        self.failed = Some(("Failed".into(), format!("init container {} failed", c.name)));
                        return;
                    }
                    _ if c.running() => return,
                    _ => {
                        if c.due() {
                            self.start(true, i).await;
                        } else {
                            self.wake_until(true, i);
                        }
                        return;
                    }
                }
            }
            self.initialized = true;
        }

        let policy = self.restart_policy().to_string();
        for i in 0..self.main.len() {
            let c = &self.main[i];
            if self.sandbox_supports_resize() && !c.ephemeral && c.start_resources.is_none() {
                continue;
            }
            let wants_start = match &c.state {
                State::Running { .. } => false,
                State::Waiting { .. } => !c.ephemeral || c.attempts == 0,
                State::Terminated { exit_code, .. } => c.should_restart(&policy, *exit_code),
            };
            if wants_start {
                let first = c.attempts == 0 && !c.ephemeral;
                if c.due() {
                    // Like the kubelet, containers first start in order: one
                    // still pulling its image holds back the ones after it.
                    let pulling = |c: &Container| matches!(&c.state, State::Waiting { reason, .. } if reason == "ContainerCreating");
                    if !self.start(false, i).await && first && pulling(&self.main[i]) {
                        break;
                    }
                } else {
                    self.wake_until(false, i);
                }
            }
        }
        // Sidecars restart too, once the pod is up.
        for i in 0..self.init.len() {
            let c = &self.init[i];
            if c.sidecar && !c.running() {
                if c.due() {
                    self.start(true, i).await;
                } else {
                    self.wake_until(true, i);
                }
            }
        }
    }

    fn wake_until(&mut self, init: bool, i: usize) {
        let c = if init { &self.init[i] } else { &self.main[i] };
        if let Some(t) = c.next_start {
            let delay = t.saturating_duration_since(Instant::now());
            self.wake_in(delay);
        }
    }

    /// A fresh, world-writable file for this attempt's termination message.
    fn termination_file(&self, c: &Container) -> Option<PathBuf> {
        let dir = self.dir.join("termination");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(format!("{}-{}", c.name, c.attempts));
        std::fs::write(&path, b"").ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777));
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666));
        }
        Some(path)
    }

    /// The message of a container that just exited: its termination message
    /// file, or with `FallbackToLogsOnError` the end of its log on failure.
    async fn termination_message(&self, c: &Container, id: &str, attempt: u32, exit_code: i64) -> Option<String> {
        let path = self.dir.join("termination").join(format!("{}-{attempt}", c.name));
        let text = termination_text(&path).unwrap_or_default();
        if !text.is_empty() {
            return Some(text);
        }
        if exit_code == 0 || s(&c.spec, "/terminationMessagePolicy") != "FallbackToLogsOnError" {
            return None;
        }
        use futures_util::StreamExt;
        let mut logs = self.agent.runtime().logs(id, super::runtime::LogOptions { follow: false, tail_lines: Some(80), timestamps: false, since_seconds: None });
        let mut out = Vec::new();
        while let Some(Ok((_, chunk))) = logs.next().await {
            append_termination_log(&mut out, &chunk);
        }
        Some(String::from_utf8_lossy(&out).into_owned()).filter(|m| !m.is_empty())
    }

    /// Kubelet-style `/etc/hosts` and `/etc/resolv.conf` for the pod's
    /// containers (mounted by [`Self::container_spec`]). Docker's own would
    /// show its embedded DNS server (127.0.0.11) and miss the managed header.
    fn write_pod_files(&self, spec: &SandboxSpec, ip: Option<&str>, gateway: &str) {
        let _ = std::fs::create_dir_all(&self.dir);
        let mut hosts = String::from("# Kubernetes-managed hosts file.\n127.0.0.1\tlocalhost\n::1\tlocalhost ip6-localhost ip6-loopback\n");
        hosts.push_str("fe00::0\tip6-localnet\nfe00::0\tip6-mcastprefix\nfe00::1\tip6-allnodes\nfe00::2\tip6-allrouters\n");
        if let Some(ip) = ip {
            match &spec.fqdn {
                None => hosts.push_str(&format!("{ip}\t{}\n", spec.hostname)),
                Some(fqdn) => hosts.push_str(&format!("{ip}\t{fqdn}\t{}\n", spec.hostname)),
            }
        }
        let mut aliases = String::new();
        for entry in &spec.extra_hosts {
            if let Some((name, addr)) = entry.rsplit_once(':') {
                let addr = if addr == "host-gateway" { gateway } else { addr };
                let line = format!("{addr}\t{name}\n");
                if self.pod.pointer("/spec/hostAliases").and_then(Value::as_array).into_iter().flatten().any(|a| s(a, "/ip") == addr) {
                    aliases.push_str(&line);
                } else {
                    hosts.push_str(&line);
                }
            }
        }
        if !aliases.is_empty() {
            hosts.push_str("\n# Entries added by HostAliases.\n");
            hosts.push_str(&aliases);
        }
        let _ = std::fs::write(self.dir.join("etc-hosts"), hosts);
        if !spec.dns_servers.is_empty() || !spec.dns_search.is_empty() {
            let mut r = String::new();
            for ns in &spec.dns_servers {
                r.push_str(&format!("nameserver {ns}\n"));
            }
            if !spec.dns_search.is_empty() {
                r.push_str(&format!("search {}\n", spec.dns_search.join(" ")));
            }
            if !spec.dns_options.is_empty() {
                r.push_str(&format!("options {}\n", spec.dns_options.join(" ")));
            }
            let _ = std::fs::write(self.dir.join("resolv.conf"), r);
        }
    }

    fn succeeded(&self) -> bool {
        self.phase() == "Succeeded"
    }

    async fn protect_sandbox(&self, sandbox: &SandboxInfo) -> anyhow::Result<()> {
        let policy = self.agent.netpol();
        if self.untrusted() {
            anyhow::ensure!(self.agent.runtime().scheme() == "crun" && sandbox.ip_v6.is_none(),
                "the untrusted workload requires the built-in IPv4 crun guard");
            let policy = policy.context("the required Pod network guard is unavailable")?;
            let ip = sandbox.ip.as_deref().context("the untrusted Pod has no IPv4 address")?;
            policy.register_guarded(&self.uid, ip).await?;
            if crate::kube::egress::selected(&self.pod) {
                anyhow::ensure!(policy.gateway_ready(&self.uid), "restricted egress requires the gateway guard");
                super::netpol::protect_egress(&self.pod, &sandbox.id, self.agent.runtime().sandbox_netdev(&sandbox.id), ip).await?;
            }
            return Ok(());
        }
        if let (Some(policy), Some(ip)) = (policy, sandbox.ip.as_deref()) {
            policy.register(&self.uid, ip).await?;
        }
        Ok(())
    }

    async fn lookup_runtime_class(&self, link: &Link, class: &str) -> anyhow::Result<Option<Value>> {
        link.get_for_pod(&self.pod, "runtimeclasses", "", class)
            .await.map(|object| object.filter(Value::is_object))
            .with_context(|| format!("reading RuntimeClass {class:?}"))
    }

    fn check_runtime_class_handler<'a>(&self, class: &str, runtime_class: &'a Value) -> anyhow::Result<&'a str> {
        let handler = s(runtime_class, "/handler");
        anyhow::ensure!(!handler.is_empty(), "RuntimeClass {class:?} has no handler");
        anyhow::ensure!(
            self.agent.runtime().runtime_handlers().supports(handler),
            "RuntimeClass {class:?} requires runtime handler {handler:?}, which is unavailable on this node"
        );
        Ok(handler)
    }

    async fn resolve_runtime_handler(&self) -> anyhow::Result<(String, Option<super::runtime::SharedVmSpec>)> {
        let class = s(&self.pod, "/spec/runtimeClassName");
        if class.is_empty() {
            microvm_shared::check_dedicated(&self.pod, None).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(microvm_shared::class_uid(&self.pod).is_null(), "missing shared microVM RuntimeClass");
            return Ok((String::new(), None));
        }
        let link = self.agent.link().context("disconnected from the API server")?;
        let runtime_class = self.lookup_runtime_class(&link, class).await?
            .with_context(|| format!("RuntimeClass {class:?} not found"))?;
        microvm_shared::check_dedicated(&self.pod, Some(&runtime_class)).map_err(anyhow::Error::msg)?;
        if microvm_shared::agent_run(&self.pod) {
            anyhow::ensure!(self.untrusted() && matches!(self.agent.runtime().runtime_handlers(), RuntimeHandlers::CrunWithMicrovm),
                "agent runs require a dedicated bundled microVM and the untrusted workload guard");
        }
        let handler = self.check_runtime_class_handler(class, &runtime_class)?;
        let shared = if handler == crate::kube::microvm_shared::HANDLER {
            anyhow::ensure!(crate::kube::microvm_shared::class_uid(&self.pod).is_string(),
                "Pod was not admitted for a shared microVM RuntimeClass");
            Some(self.shared_vm_grant(&link, class).await?)
        } else {
            anyhow::ensure!(crate::kube::microvm_shared::class_uid(&self.pod).is_null(),
                "the shared microVM runtime is unavailable on this node");
            None
        };
        self.agent.runtime().validate_runtime_pod(&self.pod, handler)?;
        if let Some(mismatch) = self.runtime_class_node_mismatch(&link, class, &runtime_class).await? {
            return Err(mismatch);
        }
        Ok((handler.to_owned(), shared))
    }

    async fn shared_vm_grant(&self, link: &Link, class: &str) -> anyhow::Result<super::runtime::SharedVmSpec> {
        let reply = self.read_shared_vm_grant(link, class).await?
            .context("could not confirm the shared microVM group grant")?;
        if let Some(error) = reply["error"].as_str() {
            anyhow::bail!("{error}");
        }
        serde_json::from_value(reply).context("invalid shared microVM group grant")
    }

    async fn read_shared_vm_grant(&self, link: &Link, class: &str) -> anyhow::Result<Option<Value>> {
        link.get_for_pod(&self.pod, crate::kube::microvm_shared::RESOURCE, "", class).await
    }

    /// Return a mismatch only when the Node was read successfully.
    async fn runtime_class_node_mismatch(&self, link: &Link, class: &str, runtime_class: &Value) -> anyhow::Result<Option<anyhow::Error>> {
        // Bindings can bypass the scheduler. Include the selector copied
        // into the Pod at admission and the class's current requirement.
        let eligibility = (matches!(runtime_class["handler"].as_str(), Some("microvm" | "microvm-shared"))
            && matches!(self.agent.runtime().runtime_handlers(), RuntimeHandlers::CrunWithMicrovm))
            .then(|| json!({(super::MICROVM_NODE_LABEL): "true"}));
        let mut requirements = [
            self.pod.pointer("/spec/nodeSelector"),
            runtime_class.pointer("/scheduling/nodeSelector"),
            eligibility.as_ref(),
        ].into_iter().flatten().filter_map(Value::as_object).flatten().peekable();
        if requirements.peek().is_some() {
            let node_name = &self.agent.config().node_name;
            let node = link.get_for_pod(&self.pod, "nodes", "", node_name).await?
                .filter(|node| s(node, "/metadata/name") == node_name && !crate::kube::controllers::util::is_deleting(node))
                .with_context(|| format!("reading current Node {node_name:?} for RuntimeClass {class:?}"))?;
            let labels = &node["metadata"]["labels"];
            for (key, required) in requirements {
                if !required.is_string() || labels.get(key) != Some(required) {
                    return Ok(Some(anyhow::anyhow!(
                        "Node {node_name:?} does not match the node selector for Pod RuntimeClass {class:?}: requires {key}={required}"
                    )));
                }
            }
        }
        Ok(None)
    }

    async fn failed_sandbox(&mut self, error: anyhow::Error) {
        let message = format!("Failed to create pod sandbox: {error:#}");
        self.agent.pod_event(&self.ns, &self.name, &self.uid, "Warning", "FailedCreatePodSandBox", message.clone()).await;
        self.blocked = Some(("ContainerCreating".into(), message));
        self.wake_in(Duration::from_secs(3));
    }

    async fn rollback_rejected_sandbox(&mut self) -> anyhow::Result<()> {
        let Some(id) = &self.rejected_sandbox else { return Ok(()) };
        self.agent.runtime().remove(id).await.context("rolling back a rejected sandbox")?;
        if crate::kube::egress::selected(&self.pod) {
            super::netpol::release_egress(id).await?;
        }
        if let Some(policy) = self.agent.netpol() {
            policy.unregister(&self.uid);
        }
        self.rejected_sandbox = None;
        Ok(())
    }

    async fn run_sandbox(
        &mut self, runtime_handler: String, shared_vm: Option<super::runtime::SharedVmSpec>, sysctls: Vec<(String, String)>,
    ) -> anyhow::Result<SandboxInfo> {
        let mut labels = self.labels();
        labels.insert(LABEL_ROLE.into(), "sandbox".into());
        labels.insert(LABEL_RUNTIME_HANDLER.into(), runtime_handler.clone());
        let endpoint = self.agent.api_endpoint();
        let mut extra_hosts = Vec::new();
        if self.agent.config().service_dataplane.is_builtin() {
            let api_host = endpoint.as_ref().map(|e| e.host.as_str()).unwrap_or("host-gateway");
            extra_hosts.extend(["kubernetes.default.svc", "kubernetes.default", "kubernetes", "kubernetes.default.svc.cluster.local"]
                .into_iter().map(|h| format!("{h}:{api_host}")));
        }
        for alias in self.pod.pointer("/spec/hostAliases").and_then(Value::as_array).into_iter().flatten() {
            let ip = s(alias, "/ip");
            let hosts: Vec<&str> = alias.get("hostnames").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            // One line per alias, `ip<TAB>name<TAB>name` as the kubelet writes
            // it; both runtimes write `ip<TAB>name` for each entry.
            if !hosts.is_empty() && !ip.is_empty() {
                extra_hosts.push(format!("{}:{ip}", hosts.join("\t")));
            }
        }
        let (hostname, fqdn) = sandbox_hostname(&self.pod, &self.name, &self.ns)?;
        let mut host_ports = Vec::new();
        let mut host_port_ips = Vec::new();
        for c in self.pod.pointer("/spec/containers").and_then(Value::as_array).into_iter().flatten() {
            for p in c.get("ports").and_then(Value::as_array).into_iter().flatten() {
                if let Some(hp) = p.get("hostPort").and_then(Value::as_u64).filter(|h| *h > 0) {
                    let cp = p.get("containerPort").and_then(Value::as_u64).unwrap_or(hp);
                    host_ports.push((cp as u16, hp as u16, p.get("protocol").and_then(Value::as_str).unwrap_or("TCP").to_string()));
                    host_port_ips.push(s(p, "/hostIP").to_string());
                }
            }
        }
        let cluster_dns = match endpoint.as_ref().and_then(|e| e.dns_host.as_deref()) {
            None => ClusterDns::Off,
            Some(host) => match self.agent.resolve_host(host).await {
                Some(ip) => ClusterDns::At(ip),
                None => ClusterDns::Unresolved(host.to_string()),
            },
        };
        let cluster_dns = match crate::kube::egress::endpoint(&self.pod) {
            Some(endpoint) => ClusterDns::At(endpoint.ip().to_string()),
            None => cluster_dns,
        };
        let PodDns { servers: dns_servers, search: dns_search, options: dns_options, kube_dns } = pod_dns(&self.pod, &self.ns, self.host_network(), &cluster_dns)?;
        if let Some(dns) = kube_dns {
            for name in ["kube-dns.kube-system.svc.cluster.local", "kube-dns.kube-system.svc", "kube-dns.kube-system"] {
                extra_hosts.push(format!("{name}:{dns}"));
            }
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let vm_budget = self.microvm
            .then(|| super::microvm::budget(&self.pod["spec"])).transpose()?;
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        let vm_budget: Option<super::runtime::VmBudget> = None;
        // The sandbox mounts the pod's runtime volumes to prepare them.
        let mut mounts = Vec::new();
        let mut fresh = Vec::new();
        let mut guest_memory_volumes = Vec::new();
        for (name, prepared) in self.volumes.iter_mut().flatten() {
            if matches!(prepared, Prepared::Named { claim: Some(_), .. }) {
                self.agent.refresh_claim_mount(&self.pod, name, prepared, self.microvm).await.map_err(anyhow::Error::msg)?;
            }
            match prepared {
                Prepared::Named { volume, fresh: is_fresh, claim, read_only, .. } => {
                    let target = format!("/.litek8s/volumes/{name}");
                    let read_only = self.microvm && (*read_only || claim.as_ref().is_some_and(|claim| claim.read_only));
                    mounts.push(MountSpec { source: MountSource::Volume { name: volume.clone(), subpath: None }, target: target.clone(), read_only, propagation: Propagation::Private });
                    // The native runtime already set up group inheritance for this emptyDir.
                    let grouped = !self.microvm && matches!(self.agent.runtime().scheme(), "crun" | "containerd")
                        && volume.starts_with("litek8s-ed-")
                        && self.pod.pointer("/spec/securityContext/fsGroup").and_then(Value::as_u64).is_some();
                    if grouped {
                        // CRI rechecks fresh volumes at container start. A second
                        // chmod 0777 would clear the setgid bit set by fsGroup.
                        *is_fresh = false;
                    } else if !read_only && (*is_fresh || (!self.microvm && claim.is_none())) {
                        fresh.push((target, volume.clone()));
                    }
                }
                Prepared::GuestMemory { size_limit, fs_group } => {
                    let budget = vm_budget.context("memory emptyDir requires a microVM budget")?;
                    let guest_limit = budget.workload_memory_bytes(shared_vm.as_ref());
                    guest_memory_volumes.push(GuestMemoryVolume {
                        name: name.clone(), size_bytes: size_limit.unwrap_or(guest_limit).min(guest_limit), fs_group: *fs_group,
                    });
                }
                _ => {}
            }
        }
        guest_memory_volumes.sort_by(|a, b| a.name.cmp(&b.name));
        let shared_vm_requests = shared_vm.as_ref().map(|_| crate::kube::microvm_shared::requests(&self.pod["spec"]));
        let filesystem_group = self.pod.pointer("/spec/securityContext/fsGroup").and_then(Value::as_u64)
            .and_then(|gid| u32::try_from(gid).ok()).filter(|_| self.microvm).map(|gid| super::runtime::FilesystemGroup {
                gid, only_on_mismatch: s(&self.pod, "/spec/securityContext/fsGroupChangePolicy") == "OnRootMismatch",
            });
        let boot_cancel = if self.microvm {
            self.agent.workers.lock().unwrap().get(&self.uid)
                .and_then(|worker| worker.cancel_boot.as_ref().map(watch::Sender::subscribe))
        } else {
            None
        };
        let spec = SandboxSpec {
            selinux: super::selinux::labels(&self.pod, &Value::Null, &self.dir,
                !self.microvm && matches!(self.agent.runtime().scheme(), "crun" | "containerd"))?,
            boot_cancel: super::runtime::BootCancellation(boot_cancel),
            name: format!("k8s_POD_{}_{}_{}", self.name, self.ns, &self.uid[..8.min(self.uid.len())]),
            fqdn,
            hostname,
            labels,
            host_network: self.host_network(),
            host_pid: self.pod["spec"]["hostPID"].as_bool().unwrap_or_default(),
            host_ipc: self.pod["spec"]["hostIPC"].as_bool().unwrap_or_default(),
            share_process_namespace: self.pod["spec"]["shareProcessNamespace"].as_bool().unwrap_or_default(),
            privileged: self.init.iter().chain(&self.main).any(|container| container.spec["securityContext"]["privileged"] == true),
            runtime_handler,
            vm_budget,
            shared_vm,
            shared_vm_requests,
            extra_hosts,
            host_ports,
            host_port_ips,
            dns_servers,
            dns_search,
            dns_options,
            mounts,
            filesystem_group,
            guest_memory_volumes,
            sysctls,
        };
        let reservation = if let Some(group) = &spec.shared_vm {
            let link = self.agent.link().context("disconnected from the API server")?;
            let intent = self.agent.shared_starts.begin(&self.uid, group)?;
            intent.publish(&link).await?;
            let grant = self.read_shared_vm_grant(&link, s(&self.pod, "/spec/runtimeClassName")).await?
                .context("could not confirm the shared microVM assignment")?;
            anyhow::ensure!(grant["reserved"] == true && serde_json::from_value::<super::runtime::SharedVmSpec>(grant)? == *group,
                "shared microVM group reservation was not confirmed");
            Some(intent)
        } else {
            None
        };
        let sandbox = self.agent.runtime().run_sandbox(&spec).await?;
        drop(reservation);
        if spec.boot_cancel.cancelled() {
            // A delete may have raced an already-completed launch. The
            // normal teardown path removes runtime objects by Pod UID.
            anyhow::bail!("microVM startup cancelled during Pod teardown");
        }
        // The pod's NetworkPolicy chains exist before any container runs.
        if let Err(error) = self.protect_sandbox(&sandbox).await {
            // A timeout may have committed the nft batch. Retain it if
            // removal fails, otherwise undo both tables before retrying.
            self.rejected_sandbox = Some(sandbox.id);
            self.rollback_rejected_sandbox().await?;
            return Err(error.context("network policy"));
        }
        self.agent.track_container(&sandbox.id, &self.uid);
        if !self.agent.runtime().writes_pod_files() && !spec.host_network {
            let gateway = self.agent.resolve_host("host-gateway").await.unwrap_or_default();
            self.write_pod_files(&spec, sandbox.ip.as_deref(), &gateway);
        }
        // emptyDir volumes are world-writable in Kubernetes, and fresh
        // persistent volumes start out that way too (like local-path).
        // Their subPaths are made when each container starts, after the
        // init containers that may have written them (container_spec).
        if !fresh.is_empty() && spec.filesystem_group.is_none() {
            let result = self.agent.runtime().prepare_sandbox_dirs(&sandbox.id, fresh, Vec::new()).await;
            if result.is_ok() && (self.microvm || self.agent.runtime().scheme() == "containerd") {
                for (_, prepared) in self.volumes.iter_mut().flatten() {
                    if let Prepared::Named { fresh, .. } = prepared {
                        *fresh = false;
                    }
                }
            }
        }
        Ok(sandbox)
    }

    /// The pod's pull Secrets, read once (again after a failed pull, so one
    /// created or fixed since is used). Missing ones are skipped with the
    /// kubelet's warning.
    async fn pull_secrets(&mut self) -> &[Value] {
        if self.pull_secrets.is_none() {
            self.pull_secrets = Some(self.agent.read_pod_pull_secrets(&self.pod).await);
        }
        self.pull_secrets.as_deref().unwrap_or_default()
    }

    /// Start (or restart) a container. Returns whether the runtime accepted an attempt.
    async fn start(&mut self, init: bool, i: usize) -> bool {
        // Debug containers can be appended after sandbox admission. Reject
        // unsupported settings before a pull or any host-side mount setup.
        if self.microvm && !init && self.main[i].ephemeral {
            let c = &mut self.main[i];
            if let Err(error) = super::crun::validate_microvm_container(&c.spec, &format!("ephemeral container {}", c.name)) {
                c.state = State::Waiting { reason: "CreateContainerConfigError".into(), message: Some(error.to_string()) };
                return false;
            }
        }
        let (image, policy, new_pull) = {
            let c = if init { &self.init[i] } else { &self.main[i] };
            // Bound cleanup during a prolonged runtime outage without
            // dropping an ID. A successful retry wakes reconciliation.
            if c.id.is_some() && c.previous_id.is_some() && self.retired.len() >= MAX_RETIRED_ATTEMPTS {
                return false;
            }
            if self.sandbox_supports_resize() && !c.ephemeral && c.start_resources.is_none() {
                return false;
            }
            (c.image().to_string(), c.pull_policy(), c.image_pull.is_none())
        };
        if new_pull {
            let auth = if policy == ImagePullPolicy::Never {
                None
            } else {
                super::pull_secrets::credentials_for(&image, self.pull_secrets().await)
            };
            // A short-lived source may already have exited at the first
            // inspection. Join peers to the same pull so they can start in
            // this sync, in spec order, before acting on the exit. Each
            // still goes through its own image authorization and start.
            if !init && self.main[i].attempts == 0 && !self.main[i].ephemeral
                && self.main[i].spec["restartPolicyRules"].as_array().into_iter().flatten()
                    .any(|rule| rule["action"] == "RestartAllContainers")
            {
                for peer in self.main.iter_mut().skip(i + 1).filter(|c| !c.ephemeral && c.attempts == 0
                    && c.image_pull.is_none() && c.image() == image && c.pull_policy() == policy)
                {
                    peer.image_pull = Some(self.agent.request_pod_image(&self.pod, &image, policy, auth.clone(), &self.tx));
                }
            }
            let c = if init { &mut self.init[i] } else { &mut self.main[i] };
            c.image_pull = Some(self.agent.request_pod_image(&self.pod, &image, policy, auth, &self.tx));
        }
        let c = if init { &mut self.init[i] } else { &mut self.main[i] };
        let result = match c.image_pull.as_mut().unwrap().try_recv() {
            Ok(result) => result,
            Err(oneshot::error::TryRecvError::Empty) => {
                if !matches!(c.state, State::Terminated { .. }) {
                    let action = if policy == ImagePullPolicy::Never { "Checking for" } else { "Pulling" };
                    c.state = State::Waiting { reason: "ContainerCreating".into(), message: Some(format!("{action} image {image:?}")) };
                }
                return false;
            }
            Err(oneshot::error::TryRecvError::Closed) => Err(ImageError {
                reason: "ErrImagePull",
                message: "image request ended without a result".into(),
            }),
        };
        c.image_pull = None;
        if let Err(ImageError { reason, message }) = result {
            let reason = if reason == "ErrImagePull"
                && matches!(&c.state, State::Waiting { reason, .. } if reason == "ErrImagePull" || reason == "ImagePullBackOff")
            {
                "ImagePullBackOff"
            } else {
                reason
            };
            c.state = State::Waiting { reason: reason.into(), message: Some(message) };
            self.pull_secrets = None;
            self.wake_in(Duration::from_secs(10));
            return false;
        }
        let approval = result.unwrap_or_default();
        let Some((service_generation, services)) = self.agent.service_environment(&self.ns) else {
            self.wake_in(Duration::ZERO);
            return false;
        };
        let spec = match self.refresh_start_mounts(init, i).await {
            Ok(()) => self.container_spec(init, i, self.service_env(&services)).await,
            Err(message) => Err(message),
        };
        if self.agent.service_generation() != service_generation {
            // A reconnect retired the snapshot while envFrom or env looked
            // up an object. Build the environment again with the new list.
            self.wake_in(Duration::ZERO);
            return false;
        }
        let spec = match spec {
            Ok(spec) => spec,
            Err(message) => {
                let c = if init { &mut self.init[i] } else { &mut self.main[i] };
                c.state = State::Waiting { reason: "CreateContainerConfigError".into(), message: Some(message) };
                self.wake_in(Duration::from_secs(3));
                return false;
            }
        };
        if let Err(error) = self.agent.recheck_images(&self.pod, approval.as_ref(), &self.image_volumes).await {
            let slot = if init { &mut self.init[i] } else { &mut self.main[i] };
            slot.state = State::Waiting { reason: "ImageAuthorizationFailed".into(), message: Some(error.to_string()) };
            self.wake_in(Duration::from_secs(5));
            return false;
        }
        if self.agent.service_generation() != service_generation {
            self.wake_in(Duration::ZERO);
            return false;
        }
        let mut spec = spec;
        if let Some(grant) = &approval {
            spec.image.clone_from(&grant.image);
        }
        let sandbox = self.sandbox.as_ref().map(|s| s.id.clone()).unwrap_or_default();
        let result = self.agent.runtime().run_container(&sandbox, &spec).await;
        let uid = self.uid.clone();
        let c = if init { &mut self.init[i] } else { &mut self.main[i] };
        match result {
            Ok(id) => {
                if let Some(current) = c.id.take()
                    && let Some(old) = c.previous_id.replace(current)
                {
                    self.agent.untrack_container(&old);
                    self.retired.insert(old, Instant::now());
                }
                c.attempts += 1;
                self.agent.track_container(&id, &uid);
                c.id = Some(id.clone());
                c.initial_user = None;
                c.state = State::Waiting { reason: "ContainerCreating".into(), message: None };
                c.next_start = None;
                c.ready = false;
                c.started = false;
                c.pending_start = Some(PendingStart::Launched);
                c.approval = approval;
                self.reconcile_pending_start(init, i, StartPreparation::Prepared).await;
                true
            }
            Err(e) => {
                let reason = if e.is::<super::crun::subpath::SetupError>() {
                    "CreateContainerConfigError"
                } else {
                    "CreateContainerError"
                };
                c.state = State::Waiting { reason: reason.into(), message: Some(format!("{e:#}")) };
                c.next_start = Some(Instant::now() + Duration::from_secs(5));
                self.wake_in(Duration::from_secs(5));
                false
            }
        }
    }

    /// Inspect and start only after the ID is registered for exit delivery.
    /// A lost start reply leaves the same attempt pending for the next check.
    async fn reconcile_pending_start(&mut self, init: bool, index: usize, preparation: StartPreparation) {
        let slot = if init { &self.init[index] } else { &self.main[index] };
        let (Some(id), Some(mut pending)) = (slot.id.clone(), slot.pending_start) else { return };
        if let PendingStart::Superseded { stop_confirmed } = pending {
            if !self.terminal {
                self.retire_pending_start(init, index, &id, stop_confirmed).await;
            }
            return;
        }
        let runtime = self.agent.runtime().clone();
        let mut result = runtime.inspect(&id).await;
        if let Ok(Some(info)) = &result
            && info.state == RuntimeContainerState::Created
            && !matches!(pending, PendingStart::Confirmed)
            && preparation != StartPreparation::Observe
            && !self.terminal && !self.deleting() && !self.restart_all
            && self.sandbox.is_some() && self.volumes_cover_mounts()
            && (self.dra.is_some() || !crate::kube::controllers::dra::needs_preparation(&self.pod))
            && self.agent.external_policy_ready()
            && let Some((generation, services)) = self.agent.service_environment(&self.ns)
        {
            if let Err(message) = self.refresh_start_mounts(init, index).await {
                self.start_waiting_for_config(init, index, &id, message);
                return;
            }
            let slot = if init { &self.init[index] } else { &self.main[index] };
            let stale = async {
                // An adopted, unstarted container has no in-memory proof.
                // Discard it and authorize a fresh attempt before starting.
                if self.agent.image_trust.is_some() && slot.approval.is_none() {
                    return Ok(true);
                }
                if runtime.supports_resize_for(&id) && !slot.ephemeral {
                    let Some(allowed) = &slot.start_resources else {
                        return Ok(true);
                    };
                    if info.pod_resources.as_ref().is_some_and(|configured| !resize::resources_equal(configured, allowed))
                        || info.applied_limits.is_some_and(|limits| limits != ContainerLimits::resolve(allowed, self.applied_budget())) {
                        return Ok(true);
                    }
                }
                let mounts_changed = self.created_volume_sources_changed(slot, info);
                let Some(hash) = &info.unstarted_service_env_hash else {
                    return if mounts_changed {
                        Err("waiting for a previous start with a different PVC backing to resolve".into())
                    } else {
                        Ok(false)
                    };
                };
                if matches!(pending, PendingStart::DiscardUnstarted) || mounts_changed {
                    return Ok(true);
                }
                let service_env = self.service_env(&services);
                let current = if hash.starts_with(EFFECTIVE_SERVICE_ENV) {
                    self.container_env(&slot.spec, service_env).await?.1
                } else {
                    // Older records captured the raw Service environment.
                    service_env_hash(&service_env)
                };
                Ok::<_, String>(*hash != current)
            }.await;
            let stale = match stale {
                Ok(stale) => stale,
                Err(message) => {
                    self.start_waiting_for_config(init, index, &id, message);
                    return;
                }
            };
            if self.agent.service_generation() != generation {
                self.retry_exit(&id);
                return;
            }
            if stale {
                pending = PendingStart::DiscardUnstarted;
                let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
                slot.pending_start = Some(pending);
                let _ = runtime.remove_unstarted(&id).await;
                result = runtime.inspect(&id).await;
            } else if !matches!(pending, PendingStart::DiscardUnstarted) {
                if preparation == StartPreparation::Resume
                    && let Some(plugins) = &self.agent.device_plugins
                    && let Err(error) = plugins.manager.resume(&self.uid, &slot.name, &slot.spec).await
                {
                    self.start_waiting_for_config(init, index, &id, format!("{error:#}"));
                    return;
                }
                if let Err(error) = self.agent.recheck_images(&self.pod, slot.approval.as_ref(), &self.image_volumes).await {
                    self.start_waiting_for_config(init, index, &id, error.to_string());
                    return;
                }
                if self.agent.service_generation() != generation {
                    self.retry_exit(&id);
                    return;
                }
                let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
                slot.pending_start = Some(PendingStart::Launched);
                if let Err(error) = runtime.start_created(&id).await {
                    slot.state = State::Waiting { reason: "RunContainerError".into(), message: Some(format!("{error:#}")) };
                    self.retry_exit(&id);
                    return;
                }
                pending = PendingStart::Confirmed;
                slot.pending_start = Some(pending);
                self.post_start(init, index);
                result = runtime.inspect(&id).await;
            }
        }

        let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
        match result {
            Ok(Some(info)) if info.state == RuntimeContainerState::Running => {
                slot.image_id = info.image_id;
                slot.initial_user = info.initial_user;
                let finishing_resize_restart = slot.restarting_for_resize && !info.restarting_for_resize;
                if runtime.supports_resize_for(&id) && !slot.ephemeral {
                    let field = if init { "initContainerStatuses" } else { "containerStatuses" };
                    slot.effective_resources = info.pod_resources.or_else(|| {
                        resize::status_for(&self.pod, field, &slot.spec["name"])
                            .filter(|status| s(status, "/containerID").strip_prefix("crun://") == Some(&id))
                            .and_then(|status| status.get("resources").cloned())
                    }).or_else(|| slot.start_resources.clone())
                        .or_else(|| Some(resize::requirements(&slot.spec)));
                    // Older crun journals only stored declared requirements.
                    slot.applied_limits = info.applied_limits.unwrap_or_else(|| {
                        ContainerLimits::resolve(slot.effective_resources.as_ref().unwrap(),
                            self.applied_budget.as_deref().unwrap_or(&Value::Null))
                    });
                    slot.restarting_for_resize = info.restarting_for_resize;
                    slot.resource_update_pending = info.resource_update_pending;
                } else if runtime.container_scheme(&id) == "microvm" {
                    slot.effective_resources = info.pod_resources;
                }
                slot.state = State::Running { started_at: info.started_at.as_deref().map(normalize_time).unwrap_or_else(now_str) };
                slot.running_since = Some(Instant::now());
                slot.pending_start = None;
                if finishing_resize_restart {
                    self.wake_in(Duration::ZERO);
                }
                if !self.terminal {
                    self.start_probes(init, index);
                    if matches!(pending, PendingStart::Launched) {
                        self.post_start(init, index);
                    }
                }
            }
            Ok(Some(info)) if info.state.is_active() => {
                slot.image_id = info.image_id;
                self.retry_exit(&id);
            }
            // A microVM host journals an attempt before delivering it to the
            // guest. A confirmed absence after serialized inspection means
            // retry the same journaled ID, including for Never Pods.
            Ok(None) if matches!(pending, PendingStart::DiscardUnstarted)
                || matches!(pending, PendingStart::Adopted) && runtime.container_scheme(&id) == "microvm" => {
                self.agent.untrack_container(&id);
                slot.id = None;
                slot.attempts = slot.attempts.saturating_sub(1);
                slot.pending_start = None;
                slot.image_id.clear();
                slot.state = State::Waiting { reason: "ContainerCreating".into(), message: None };
                self.wake_in(Duration::ZERO);
            }
            Ok(info) => {
                if let Some(info) = &info {
                    slot.image_id.clone_from(&info.image_id);
                }
                self.record_exit(&id, info).await;
                self.wake_in(Duration::ZERO);
            }
            Err(_) => self.retry_exit(&id),
        }
    }

    fn start_waiting_for_config(&mut self, init: bool, index: usize, id: &str, message: String) {
        let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
        slot.state = State::Waiting { reason: "CreateContainerConfigError".into(), message: Some(message) };
        self.retry_exit(id);
    }

    /// Revalidate the bindings this attempt uses before comparing mount sources.
    async fn refresh_start_mounts(&mut self, init: bool, index: usize) -> Result<(), String> {
        let slot = if init { &self.init[index] } else { &self.main[index] };
        let Some(volumes) = &mut self.volumes else { return Err("pod volumes are not prepared".into()) };
        let used: BTreeSet<_> = ["volumeMounts", "volumeDevices"].into_iter()
            .flat_map(|key| slot.spec[key].as_array().into_iter().flatten())
            .map(|mount| s(mount, "/name"))
            .collect();
        for name in used {
            let prepared = volumes.get_mut(name).ok_or_else(|| format!("volume {name:?} not found"))?;
            self.agent.refresh_claim_mount(&self.pod, name, prepared, self.microvm).await?;
            if self.agent.runtime().scheme() == "containerd"
                && let Some(sandbox) = &self.sandbox
                && let Prepared::Named { volume, fresh, .. } = prepared
                && *fresh
            {
                // A Ready sandbox can outlive a claim's initial backing.
                self.agent.runtime().prepare_sandbox_dirs(
                    &sandbox.id, vec![(format!("/.litek8s/volumes/{name}"), volume.clone())], Vec::new(),
                ).await.map_err(|e| format!("prepare volume {name:?}: {e:#}"))?;
                *fresh = false;
            }
        }
        Ok(())
    }

    /// Capture the backing source as well as the Pod's mount declaration.
    /// A CSI subpath slot can have the same host path after a PVC rebind.
    fn volume_sources_hash(&self, spec: &Value) -> String {
        let mounted: BTreeSet<_> = ["volumeMounts", "volumeDevices"].into_iter()
            .flat_map(|key| spec[key].as_array().into_iter().flatten())
            .map(|mount| s(mount, "/name"))
            .collect();
        let sources: BTreeMap<_, _> = self.pod["spec"]["volumes"].as_array().into_iter().flatten()
            .filter(|volume| crate::kube::controllers::csi::claim_name(&self.pod, volume).is_some())
            .filter_map(|volume| {
                let name = s(volume, "/name");
                let prepared = self.volumes.as_ref()?.get(name)?;
                if !mounted.contains(name) {
                    return None;
                }
                let source = match prepared {
                    Prepared::Named { volume, claim: Some(claim), .. } => json!(["named", volume, claim.read_only]),
                    #[cfg(target_os = "linux")]
                    Prepared::Nfs { publication, claim: Some(claim) } => json!(["nfs", publication.export, claim.pv_uid, claim.read_only]),
                    #[cfg(target_os = "linux")]
                    Prepared::Media { publication, claim: Some(claim) } => json!(["local-ext4", publication.identity(), claim.pv_uid, claim.read_only]),
                    #[cfg(target_os = "linux")]
                    Prepared::Device { publication, claim } => json!(["device", publication.identity(), claim.pv_uid, claim.read_only]),
                    Prepared::Static { path, host_path_type, claim, .. } => json!(["static", path, host_path_type, claim.read_only]),
                    Prepared::Csi { path, read_only, .. } => json!(["csi", path.to_string_lossy(), read_only]),
                    #[cfg(target_os = "linux")]
                    Prepared::LocalBlock { raw, claim } => json!(["local-block", raw.identity(), claim.pv_uid, claim.read_only]),
                    Prepared::CsiBlock { path, read_only, .. } => json!(["csi-block", path.to_string_lossy(), read_only]),
                    _ => return None,
                };
                Some((name, source))
            })
            .collect();
        hex::encode(Sha256::digest(serde_json::to_vec(&sources).expect("serialize PVC sources")))
    }

    fn created_volume_sources_changed(&self, slot: &Container, info: &ContainerInfo) -> bool {
        if let Some(hash) = &info.volume_sources_hash {
            return *hash != self.volume_sources_hash(&slot.spec);
        }
        // Older CRI records can still prove a mismatch when the runtime
        // reports a direct mount from the previous PVC binding.
        slot.spec["volumeMounts"].as_array().into_iter().flatten().any(|mount| {
            let subpath = !s(mount, "/subPath").is_empty() || !s(mount, "/subPathExpr").is_empty();
            let name = s(mount, "/name");
            let Some(prepared) = self.volumes.as_ref().and_then(|volumes| volumes.get(name)) else {
                return false;
            };
            let expected = match prepared {
                #[cfg(target_os = "linux")]
                Prepared::Nfs { publication, .. } if !subpath => publication.target.clone(),
                #[cfg(target_os = "linux")]
                Prepared::Media { publication, .. } if !subpath => publication.target.clone(),
                #[cfg(target_os = "linux")]
                Prepared::Device { publication, .. } if !subpath => publication.target.clone(),
                Prepared::Static { path, .. } if !subpath => PathBuf::from(path),
                Prepared::Named { volume, claim: Some(_), .. } => {
                    let Some(path) = self.agent.runtime().volume_path(volume).and_then(|path| path.canonicalize().ok()) else {
                        return false;
                    };
                    path
                }
                Prepared::Csi { path, .. } if !subpath => path.clone(),
                _ => return false,
            };
            let mut sources = info.configured_mounts.iter().filter(|(target, _)| target == s(mount, "/mountPath"));
            sources.next().is_some_and(|(_, source)| {
                let path = Path::new(source);
                if !path.is_absolute() {
                    return false;
                }
                if subpath {
                    // CRI records the complete named-volume path. A sibling
                    // root sharing a string prefix is still a different volume.
                    !path.strip_prefix(&expected).is_ok_and(|relative| {
                        relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
                    })
                } else {
                    path != expected
                }
            }) && sources.next().is_none()
        })
    }

    /// StopContainer can leave a Created attempt intact. Keep it owned and
    /// fenced from StartContainer until the runtime confirms its removal.
    async fn retire_pending_start(&mut self, init: bool, index: usize, id: &str, mut stop_confirmed: bool) {
        let runtime = self.agent.runtime();
        let slot = if init { &mut self.init[index] } else { &mut self.main[index] };
        let mut status = runtime.inspect(id).await;
        if let Ok(Some(info)) = &status
            && (info.state.is_active() || stop_confirmed)
        {
            if info.state.is_active() {
                if runtime.stop(id, Duration::from_secs(10)).await.is_err() {
                    self.retry_exit(id);
                    return;
                }
                stop_confirmed = true;
                slot.pending_start = Some(PendingStart::Superseded { stop_confirmed });
            }
            let _ = runtime.remove(id).await;
            status = runtime.inspect(id).await;
        }
        match status {
            Ok(Some(info)) if !stop_confirmed && info.state == RuntimeContainerState::Exited => {
                // Without a confirmed stop, the exit still follows restartPolicy.
                slot.image_id.clone_from(&info.image_id);
                self.record_exit(id, Some(info)).await;
                self.wake_in(Duration::ZERO);
                return;
            }
            Ok(Some(_)) | Err(_) => {
                self.retry_exit(id);
                return;
            }
            Ok(None) => {}
        }
        self.agent.untrack_container(id);
        slot.id = None;
        slot.image_id.clear();
        slot.pending_start = None;
    }

    /// Where a container's hooks and probes connect.
    fn hook_target(&self, c: &Container, id: &str) -> ProbeTarget {
        let rt = self.agent.runtime();
        ProbeTarget {
            container: c.name.clone(),
            container_id: id.to_string(),
            sandbox_id: self.sandbox.as_ref().map(|s| s.id.clone()).filter(|_| !rt.reaches_pods_directly()),
            host_network: self.host_network(),
            host: if self.host_network() { "127.0.0.1".to_string() } else { self.pod_ip() },
            ports: c
                .spec
                .get("ports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| Some((s(p, "/name").to_string(), p.get("containerPort")?.as_u64()? as u16)))
                .collect(),
        }
    }

    /// Run the container's postStart hook; a failed hook kills the container.
    fn post_start(&self, init: bool, i: usize) {
        let c = if init { &self.init[i] } else { &self.main[i] };
        let (Some(hook), Some(id)) = (c.spec.pointer("/lifecycle/postStart").filter(|h| h.is_object()).cloned(), c.id.clone()) else {
            return;
        };
        let target = self.hook_target(c, &id);
        let rt = self.agent.runtime().clone();
        tokio::spawn(async move {
            let ok = probe::run_handler(&*rt, &hook, &target, Duration::from_secs(120)).await;
            if !ok {
                let _ = rt.stop(&id, Duration::from_secs(2)).await;
            }
        });
    }

    fn start_probes(&mut self, init: bool, i: usize) {
        let host = if self.host_network() { "127.0.0.1".to_string() } else { self.pod_ip() };
        let rt = self.agent.runtime().clone();
        let tx = self.tx.clone();
        let sandbox_id = self.sandbox.as_ref().map(|s| s.id.clone());
        let host_network = self.host_network();
        let c = if init { &mut self.init[i] } else { &mut self.main[i] };
        c.stop_probes();
        let Some(id) = c.id.clone() else { return };
        let (started_tx, started_rx) = watch::channel(false);
        let ports: Vec<(String, u16)> = c
            .spec
            .get("ports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| Some((s(p, "/name").to_string(), p.get("containerPort")?.as_u64()? as u16)))
            .collect();
        let probes = [
            (ProbeKind::Startup, "startupProbe"),
            (ProbeKind::Readiness, "readinessProbe"),
            (ProbeKind::Liveness, "livenessProbe"),
        ];
        // Plain init containers are not probed.
        if !c.init || c.sidecar {
            for (kind, field) in probes {
                if let Some(probe) = c.spec.get(field).filter(|p| p.is_object()) {
                    let target = ProbeTarget {
                        container: c.name.clone(),
                        container_id: id.clone(),
                        // Probes need the sandbox only to work around a node
                        // that cannot reach the pod.
                        sandbox_id: sandbox_id.clone().filter(|_| !rt.reaches_pods_directly()),
                        host_network,
                        host: host.clone(),
                        ports: ports.clone(),
                    };
                    let task = probe::run(rt.clone(), kind, probe.clone(), target, started_rx.clone(), tx.clone());
                    c.probes.insert(kind, tokio::spawn(task));
                }
            }
        }
        if c.spec.get("startupProbe").is_none_or(|p| !p.is_object()) {
            c.started = true;
            let _ = started_tx.send(true);
        }
        if c.spec.get("readinessProbe").is_none_or(|p| !p.is_object()) {
            c.ready = c.started;
        }
        c.started_tx = Some(started_tx);
    }

    async fn on_probe(&mut self, r: ProbeResult) {
        let Some(c) = self
            .main
            .iter_mut()
            .chain(self.init.iter_mut())
            .find(|c| c.name == r.container && c.id.as_deref() == Some(r.container_id.as_str()))
        else {
            return;
        };
        // A probe queued before cancellation belongs to the retiring attempt.
        if c.image_stop_deadline.is_some() || !c.probes.contains_key(&r.kind) {
            return;
        }
        let result = if r.outcome.ok() { "successful" } else { "failed" };
        let kind = match r.kind {
            ProbeKind::Startup => "Startup",
            ProbeKind::Readiness => "Readiness",
            ProbeKind::Liveness => "Liveness",
        };
        *self.agent.probe_counts.lock().unwrap().entry(self.uid.clone()).or_default()
            .entry((r.container.clone(), kind, result)).or_default() += 1;
        let probe_field = match r.kind {
            ProbeKind::Startup => "startupProbe",
            ProbeKind::Readiness => "readinessProbe",
            ProbeKind::Liveness => "livenessProbe",
        };
        let probe = c.spec.get(probe_field).cloned().unwrap_or(Value::Null);
        let success_threshold = probe.get("successThreshold").and_then(Value::as_u64).unwrap_or(1).max(1) as u32;
        let failure_threshold = probe.get("failureThreshold").and_then(Value::as_u64).unwrap_or(3).max(1) as u32;
        let counter = c.counters.entry(r.kind).or_insert((0, 0));
        if r.outcome.ok() {
            *counter = (counter.0 + 1, 0);
        } else {
            *counter = (0, counter.1 + 1);
        }
        let (succ, fail) = *counter;
        // (type, reason, message), sent once the container is no longer borrowed.
        let mut events: Vec<(&str, &str, String)> = Vec::new();
        if let probe::Outcome::Warning(message) = &r.outcome {
            let mut message = format!("{} probe warning: {message}", r.kind.title());
            // The hub rejects events larger than 1024 bytes.
            while message.len() > 1024 {
                message.pop();
            }
            events.push(("Warning", "ProbeWarning", message));
        } else if !r.outcome.ok() {
            let running_for = c.running_since.map(|t| t.elapsed()).unwrap_or_default();
            if probe::report_failure(r.kind, c.ready, failure_threshold, running_for, &probe) {
                events.push(("Warning", "Unhealthy", format!("{} probe failed: {}", r.kind.title(), probe::describe(&probe))));
            }
        }
        match r.kind {
            ProbeKind::Readiness => {
                if succ >= success_threshold {
                    c.ready = true;
                } else if fail >= failure_threshold || (fail > 0 && !c.ready) {
                    c.ready = false;
                }
            }
            ProbeKind::Startup => {
                if r.outcome.ok() && !c.started {
                    c.started = true;
                    if let Some(tx) = &c.started_tx {
                        let _ = tx.send(true);
                    }
                    if c.spec.get("readinessProbe").is_none_or(|p| !p.is_object()) {
                        c.ready = true;
                    }
                } else if !c.started && fail >= failure_threshold {
                    if let Some(id) = c.id.clone() {
                        events.push(("Normal", "Killing", format!("Container {} failed startup probe, will be restarted", c.name)));
                        c.stop_probes();
                        let grace = Duration::from_secs(probe.get("terminationGracePeriodSeconds").and_then(Value::as_u64).unwrap_or(2));
                        let rt = self.agent.runtime().clone();
                        tokio::spawn(async move { rt.stop(&id, grace).await });
                    }
                }
            }
            ProbeKind::Liveness => {
                if fail >= failure_threshold {
                    if let Some(id) = c.id.clone() {
                        events.push(("Normal", "Killing", format!("Container {} failed liveness probe, will be restarted", c.name)));
                        c.stop_probes();
                        c.ready = false;
                        let grace = Duration::from_secs(
                            s(&self.pod, "/spec/terminationGracePeriodSeconds").parse().ok().unwrap_or(2u64).min(10),
                        );
                        let rt = self.agent.runtime().clone();
                        tokio::spawn(async move { rt.stop(&id, grace).await });
                    }
                }
            }
        }
        // Teardown only needs the readiness update. Waiting for space in the
        // event queue could prevent a force delete from shortening the grace.
        if self.deleting() {
            return;
        }
        for (event_type, reason, message) in events {
            self.agent.pod_event(&self.ns, &self.name, &self.uid, event_type, reason, message).await;
        }
    }

    fn retry_exit(&mut self, id: &str) {
        self.pending_exits.insert(id.to_string());
        self.exit_retry_at.get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
    }

    async fn on_exit(&mut self, id: &str) {
        self.pending_exits.remove(id);
        let starting = |c: &Container| c.id.as_deref() == Some(id) && c.pending_start.is_some();
        if let Some(index) = self.main.iter().position(starting) {
            self.reconcile_pending_start(false, index, StartPreparation::Resume).await;
            return;
        }
        if let Some(index) = self.init.iter().position(starting) {
            self.reconcile_pending_start(true, index, StartPreparation::Resume).await;
            return;
        }
        if self.sandbox.as_ref().is_none_or(|s| s.id != id)
            && !self.main.iter().chain(&self.init).any(|c| c.running() && c.id.as_deref() == Some(id))
        {
            return;
        }
        let info = match self.agent.runtime().inspect(id).await {
            Ok(Some(info)) if info.state == RuntimeContainerState::Running => {
                if let Some((c, deadline)) = self.main.iter().chain(&self.init)
                    .find(|c| c.id.as_deref() == Some(id)).and_then(|c| Some((c, c.image_stop_deadline?)))
                {
                    let _ = self.stop_for_replacement(c, id, false, deadline).await;
                    self.retry_exit(id);
                }
                return;
            }
            Ok(Some(info)) if info.state.is_active() => {
                self.retry_exit(id);
                return;
            }
            Ok(info) => info,
            Err(_) => {
                self.retry_exit(id);
                return;
            }
        };
        self.record_exit(id, info).await;
    }

    fn reset_microvm_init(&mut self) {
        // A replacement guest starts with empty tmpfs volumes. Keep the old
        // attempt IDs and log history but repeat init and native sidecar order.
        self.initialized = self.init.is_empty();
        for c in &mut self.init {
            c.reset_completed_init();
        }
    }

    async fn record_exit(&mut self, id: &str, info: Option<ContainerInfo>) {
        if self.sandbox.as_ref().is_some_and(|s| s.id == id) {
            if self.terminal {
                return;
            }
            // The sandbox died: recreate it and every container in it.
            self.agent.untrack_container(id);
            self.sandbox = None;
            if self.agent.runtime().container_scheme(id) == "microvm" {
                // The sandbox exit can precede its workload exits. Retire all
                // old running attempts before the next sandbox can be created.
                let lost: Vec<_> = self.init.iter().chain(&self.main)
                    .filter(|c| c.running() || c.pending_start.is_some())
                    .filter_map(|c| c.id.clone()).collect();
                for cid in lost {
                    self.record_container_exit(&cid, Some(ContainerInfo {
                        state: RuntimeContainerState::Exited, error: Some("microVM sandbox lost".into()),
                        ..Default::default()
                    })).await;
                }
                if !matches!(self.phase(), "Succeeded" | "Failed") {
                    self.reset_microvm_init();
                }
            }
            return;
        }
        self.record_container_exit(id, info).await;
    }

    async fn record_container_exit(&mut self, id: &str, info: Option<ContainerInfo>) {
        let Some(index) = self.main.iter().chain(&self.init)
            .position(|c| c.id.as_deref() == Some(id) && (c.running() || c.pending_start.is_some()))
        else {
            return;
        };
        let c = self.main.iter().chain(&self.init).nth(index).unwrap();
        let mut info = info.unwrap_or_default();
        let initial_user = info.initial_user.take();
        let resize_restart = c.restarting_for_resize || info.restarting_for_resize;
        let effective = info.pod_resources.clone();
        let confirmed = info.state == RuntimeContainerState::Exited && info.exit_code.is_some();
        let terminated = self.terminated_state(c, id, c.attempts.saturating_sub(1), info).await;
        // Count the attempt before restart policy can replace its status. A
        // lost sandbox's fallback 137 is not an observed runtime exit.
        if confirmed && let State::Terminated { exit_code, reason, .. } = &terminated
            && !matches!(&c.last_state, Some(State::Terminated { id: previous, .. }) if previous == id)
        {
            let (kind, statuses) = if c.init {
                ("init_container", "initContainerStatuses")
            } else if c.ephemeral {
                ("ephemeral_container", "ephemeralContainerStatuses")
            } else {
                ("container", "containerStatuses")
            };
            // An adopted attempt may have been reported by a previous worker.
            let reported = matches!(c.pending_start, Some(PendingStart::Adopted))
                && resize::status_for(&self.pod, statuses, &c.spec["name"]).is_some_and(|status| {
                    ["state", "lastState"].iter().any(|field| status[*field]["terminated"]["containerID"]
                        .as_str().and_then(|value| value.split_once("://")).is_some_and(|(_, prior)| prior == id))
                });
            if !reported {
                let mut counts = self.agent.terminated_containers.lock().unwrap();
                *counts.entry((kind, *exit_code, *reason)).or_default() += 1;
            }
        }
        let policy = self.restart_policy().to_string();
        let deleting = self.deleting();
        let c = self.main.iter_mut().chain(&mut self.init).nth(index).unwrap();
        if initial_user.is_some() {
            c.initial_user = initial_user;
        }
        c.pending_start = None;
        c.stop_probes();
        c.ready = false;
        c.started = false;
        if c.attempts > 1 {
            c.previous_exit = c.last_state.take().map(Box::new);
        }
        c.last_state = Some(terminated.clone());
        c.state = terminated;
        if deleting {
            // Neither normal retries nor pending replacements can run now.
            c.next_start = None;
            return;
        }
        let image_restart = c.image_stop_deadline.take().is_some();
        if image_restart {
            let field = if c.init { "initContainers" } else { "containers" };
            if let Some(updated) = self.pod["spec"][field].as_array().into_iter().flatten().find(|spec| s(spec, "/name") == c.name) {
                c.spec = updated.clone();
            }
            c.backoff = Duration::ZERO;
            c.next_start = None;
        }
        if effective.is_some() {
            c.effective_resources = effective;
        }
        // A requested replacement is independent of restartPolicy.
        if (resize_restart || image_restart) && self.sandbox.is_some() {
            c.restarting_for_resize = resize_restart;
            c.running_since = None;
            c.state = State::Waiting { reason: "ContainerCreating".into(), message: None };
            c.backoff = Duration::ZERO;
            c.next_start = None;
            self.wake_in(Duration::ZERO);
            return;
        }
        let exit_code = c.exit_code().unwrap();
        if !self.terminal && confirmed && c.matching_restart_action(exit_code) == Some("RestartAllContainers") {
            self.restart_all = true;
            self.wake_in(Duration::ZERO);
            return;
        }
        if c.should_restart(&policy, exit_code) {
            // Back off 0s, 10s, 20s, ... up to 5 minutes; a container that ran
            // for 10 minutes starts over.
            if c.running_since.is_some_and(|t| t.elapsed() > Duration::from_secs(600)) {
                c.backoff = Duration::ZERO;
            }
            let delay = c.backoff;
            c.backoff = if c.backoff.is_zero() { Duration::from_secs(10) } else { (c.backoff * 2).min(MAX_BACKOFF) };
            c.next_start = Some(Instant::now() + delay);
        }
        c.running_since = None;
    }

    async fn terminated_state(&self, c: &Container, id: &str, attempt: u32, info: ContainerInfo) -> State {
        let exit_code = info.exit_code.unwrap_or(137);
        let reason = if info.oom_killed {
            "OOMKilled"
        } else if exit_code == 0 {
            "Completed"
        } else {
            "Error"
        };
        let started_at = info.started_at.as_deref().map(normalize_time).or_else(|| match &c.state {
            State::Running { started_at } => Some(started_at.clone()),
            _ => None,
        });
        let message = self.termination_message(c, id, attempt, exit_code).await.or(info.error);
        State::Terminated {
            exit_code,
            reason,
            message,
            started_at,
            finished_at: info.finished_at.as_deref().map(normalize_time).unwrap_or_else(now_str),
            id: id.to_string(),
        }
    }

    fn service_env(&self, services: &[Value]) -> Vec<(String, String)> {
        let mut env = Vec::new();
        if let Some(api) = self.agent.api_endpoint() {
            let (host, port) = if self.agent.config().service_dataplane.is_builtin() {
                ("kubernetes.default.svc", api.port)
            } else {
                (crate::kube::server::KUBERNETES_SERVICE_IP, 443)
            };
            let port = port.to_string();
            for (k, v) in [
                ("KUBERNETES_SERVICE_HOST", host.to_string()),
                ("KUBERNETES_SERVICE_PORT", port.clone()),
                ("KUBERNETES_SERVICE_PORT_HTTPS", port.clone()),
                ("KUBERNETES_PORT", format!("tcp://{host}:{port}")),
                (&format!("KUBERNETES_PORT_{port}_TCP"), format!("tcp://{host}:{port}")),
                (&format!("KUBERNETES_PORT_{port}_TCP_PROTO"), "tcp".into()),
                (&format!("KUBERNETES_PORT_{port}_TCP_PORT"), port.clone()),
                (&format!("KUBERNETES_PORT_{port}_TCP_ADDR"), host.to_string()),
            ] {
                set_env(&mut env, k.to_string(), v);
            }
        }
        // Docker-link style variables for the namespace's Services.
        if self.pod.pointer("/spec/enableServiceLinks").and_then(Value::as_bool) != Some(false) {
            for svc in services {
                let ip = s(svc, "/spec/clusterIP");
                // The API server's variables were set above.
                if ip.is_empty() || ip == "None" || (self.ns == "default" && s(svc, "/metadata/name") == "kubernetes") {
                    continue;
                }
                let prefix = s(svc, "/metadata/name").to_uppercase().replace('-', "_");
                let ports: Vec<&Value> = svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten().collect();
                let Some(first) = ports.first() else { continue };
                let first_port = first.get("port").and_then(Value::as_u64).unwrap_or(0);
                let proto_of = |p: &Value| match s(p, "/protocol") {
                    "" => "tcp".to_string(),
                    other => other.to_lowercase(),
                };
                set_env(&mut env, format!("{prefix}_SERVICE_HOST"), ip.to_string());
                set_env(&mut env, format!("{prefix}_SERVICE_PORT"), first_port.to_string());
                set_env(&mut env, format!("{prefix}_PORT"), format!("{}://{ip}:{first_port}", proto_of(first)));
                for p in &ports {
                    let port = p.get("port").and_then(Value::as_u64).unwrap_or(0);
                    let proto = proto_of(p);
                    if !s(p, "/name").is_empty() {
                        set_env(&mut env, format!("{prefix}_SERVICE_PORT_{}", s(p, "/name").to_uppercase().replace('-', "_")), port.to_string());
                    }
                    let base = format!("{prefix}_PORT_{port}_{}", proto.to_uppercase());
                    set_env(&mut env, base.clone(), format!("{proto}://{ip}:{port}"));
                    set_env(&mut env, format!("{base}_PROTO"), proto.clone());
                    set_env(&mut env, format!("{base}_PORT"), port.to_string());
                    set_env(&mut env, format!("{base}_ADDR"), ip.to_string());
                }
            }
        }
        env
    }

    /// Resolve container overrides and track the final values that depend on Services.
    async fn container_env(&self, spec: &Value, mut env: Vec<(String, String)>) -> Result<(Vec<String>, String), String> {
        let mut service_keys: BTreeSet<_> = env.iter().map(|(key, _)| key.clone()).collect();
        let link = self.agent.link().ok_or("not connected to the API server")?;
        let b64 = base64::engine::general_purpose::STANDARD;
        let decode = |v: &Value| -> String {
            let raw = v.as_str().unwrap_or_default();
            b64.decode(raw).ok().and_then(|b| String::from_utf8(b).ok()).unwrap_or_default()
        };
        for from in spec.get("envFrom").and_then(Value::as_array).into_iter().flatten() {
            let prefix = s(from, "/prefix");
            let (resource, name, optional) = if let Some(r) = from.get("configMapRef") {
                ("configmaps", s(r, "/name"), r.get("optional").and_then(Value::as_bool) == Some(true))
            } else if let Some(r) = from.get("secretRef") {
                ("secrets", s(r, "/name"), r.get("optional").and_then(Value::as_bool) == Some(true))
            } else {
                continue;
            };
            match link.get_for_pod(&self.pod, resource, &self.ns, name).await.map_err(|e| e.to_string())? {
                Some(obj) => {
                    for (k, v) in obj.get("data").and_then(Value::as_object).into_iter().flatten() {
                        let value = if resource == "secrets" { decode(v) } else { v.as_str().unwrap_or_default().to_string() };
                        let name = format!("{prefix}{k}");
                        service_keys.remove(&name);
                        set_env(&mut env, name, value);
                    }
                }
                None if optional => {}
                None => return Err(format!("{} \"{name}\" not found", &resource[..resource.len() - 1])),
            }
        }
        let host_ips = self.agent.host_ips();
        let pod_ips = if self.host_network() {
            host_ips.clone()
        } else {
            self.sandbox.iter().flat_map(|s| s.ip.iter().chain(&s.ip_v6)).map(String::as_str).collect()
        };
        for e in spec.get("env").and_then(Value::as_array).into_iter().flatten() {
            let name = s(e, "/name").to_string();
            let mut uses_service = false;
            let value = if let Some(v) = e.get("value").and_then(Value::as_str) {
                expand_with(v, |key| {
                    uses_service |= service_keys.contains(key);
                    env_value(&env, key)
                })
            } else if let Some(from) = e.get("valueFrom") {
                if let Some(f) = from.pointer("/fieldRef/fieldPath").and_then(Value::as_str) {
                    volumes::field_ref(&self.pod, f, &pod_ips, &host_ips).unwrap_or_default()
                } else if let Some(r) = from.get("resourceFieldRef") {
                    let cname = match s(r, "/containerName") {
                        "" => s(spec, "/name"),
                        n => n,
                    };
                    volumes::env_resource_ref(&self.pod, cname, s(r, "/resource"), r.get("divisor"), &self.node)
                } else if let Some(selector) = from.get("fileKeyRef").filter(|v| !v.is_null()) {
                    let Some(value) = volumes::env_file::resolve(
                        self.agent.runtime().as_ref(), &self.pod, self.volumes.as_ref(), selector,
                    ).await? else { continue };
                    value
                } else {
                    let (resource, r) = match (from.get("configMapKeyRef"), from.get("secretKeyRef")) {
                        (Some(r), _) => ("configmaps", r),
                        (_, Some(r)) => ("secrets", r),
                        _ => continue,
                    };
                    let optional = r.get("optional").and_then(Value::as_bool) == Some(true);
                    let (obj_name, key) = (s(r, "/name"), s(r, "/key"));
                    let obj = link.get_for_pod(&self.pod, resource, &self.ns, obj_name).await.map_err(|e| e.to_string())?;
                    let value = obj.as_ref().and_then(|o| o.pointer(&format!("/data/{}", key.replace('~', "~0").replace('/', "~1"))));
                    match value {
                        Some(v) if resource == "secrets" => decode(v),
                        Some(v) => v.as_str().unwrap_or_default().to_string(),
                        None if optional => continue,
                        None if obj.is_none() => return Err(format!("{} \"{obj_name}\" not found", &resource[..resource.len() - 1])),
                        None => return Err(format!("couldn't find key {key} in {} {}/{obj_name}", &resource[..resource.len() - 1], self.ns)),
                    }
                }
            } else {
                String::new()
            };
            if uses_service {
                service_keys.insert(name.clone());
            } else {
                service_keys.remove(&name);
            }
            set_env(&mut env, name, value);
        }
        let mut effective: Vec<_> = env.iter().filter(|(key, _)| service_keys.contains(key)).cloned().collect();
        effective.sort_unstable();
        let hash = format!("{EFFECTIVE_SERVICE_ENV}{}", service_env_hash(&effective));
        Ok((env.into_iter().map(|(k, v)| format!("{k}={v}")).collect(), hash))
    }

    async fn admit_devices(&self) -> Result<(), String> {
        let Some(plugins) = &self.agent.device_plugins else { return Ok(()) };
        let init: Vec<(&str, &Value, bool)> = self.init.iter().map(|c| (c.name.as_str(), &c.spec, c.sidecar)).collect();
        let app: Vec<(&str, &Value)> = self.main.iter().map(|c| (c.name.as_str(), &c.spec)).collect();
        plugins.manager.admit(&self.uid, &init, &app).await.map_err(|err| format!("{err:#}"))
    }

    async fn container_spec(&self, init: bool, i: usize, service_env: Vec<(String, String)>) -> Result<ContainerSpec, String> {
        let c = if init { &self.init[i] } else { &self.main[i] };
        let spec = &c.spec;
        let (pod_env, service_hash) = self.container_env(spec, service_env).await?;
        let mut device_spec = ContainerSpec {
            cdi_devices: self.cdi_devices(init, i)?,
            ..ContainerSpec::default()
        };
        if let Some(plugins) = &self.agent.device_plugins {
            let reusable = self.init.iter().take(if init { i } else { self.init.len() })
                .filter(|c| !c.sidecar && c.exit_code() == Some(0))
                .map(|c| c.name.as_str()).collect::<Vec<_>>();
            plugins.manager.prepare(&self.uid, &c.name, spec, &reusable, &mut device_spec).await
                .map_err(|err| format!("{err:#}"))?;
        }
        let env = if device_spec.env.is_empty() {
            pod_env
        } else {
            let mut provided = device_spec.env;
            provided.retain(|entry| {
                let name = entry.split_once('=').map(|(key, _)| key);
                !pod_env.iter().any(|kv| kv.split_once('=').map(|(key, _)| key) == name)
            });
            provided.extend(pod_env);
            provided
        };
        let env_pairs: Vec<(String, String)> = env
            .iter()
            .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();
        let mut mounts = Vec::new();
        let volumes = self.volumes.as_ref();
        for (index, m) in spec
            .get("volumeMounts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let vname = s(m, "/name");
            let target = s(m, "/mountPath").to_string();
            let read_only = m.get("readOnly").and_then(Value::as_bool) == Some(true);
            let Some(prepared) = volumes.and_then(|v| v.get(vname)) else {
                return Err(format!("volume \"{vname}\" not found"));
            };
            let subpath_error = |error: &dyn std::fmt::Display| {
                format!(
                    "failed to prepare subPath for volumeMount \"{vname}\" of container \"{}\": {error}",
                    c.name
                )
            };
            let from_expr = m.get("subPathExpr").and_then(Value::as_str).filter(|e| !e.is_empty());
            let mut sub = mount_subpath(m, &env_pairs).map_err(|e| subpath_error(&e))?;
            if !matches!(prepared, Prepared::Csi { .. } | Prepared::Image(..)) {
                if from_expr.is_some_and(|expr| expr.contains('`')) {
                    return Err(subpath_error(&"subpath may not contain backticks"));
                }
                sub.truncate(sub.trim_end_matches('/').len());
            }
            let source = match prepared {
                Prepared::Image(path, _) => MountSource::Image {
                    path: path.clone(),
                    subpath: (!sub.is_empty()).then_some(sub),
                },
                Prepared::Dir(dir) => {
                    let path = if sub.is_empty() { dir.clone() } else { dir.join(&sub) };
                    if from_expr.is_some() && !self.microvm {
                        let _ = std::fs::create_dir_all(&path);
                    }
                    MountSource::Bind(path.to_string_lossy().to_string())
                }
                Prepared::Named { volume, .. } => {
                    // A missing subPath is made now, when the container
                    // starts (as the kubelet does): one an init container
                    // wrote, a file included, is used as it is.
                    if !sub.is_empty() && !self.microvm && self.agent.runtime().scheme() != "containerd" {
                        if let Some(sb) = self.sandbox.as_ref() {
                            let _ = self.agent.runtime().prepare_sandbox_dirs(&sb.id, Vec::new(), vec![format!("/.litek8s/volumes/{vname}/{sub}")]).await;
                        }
                    }
                    MountSource::Volume { name: volume.clone(), subpath: (!sub.is_empty()).then_some(sub.clone()) }
                }
                Prepared::GuestMemory { .. } => MountSource::GuestMemory {
                    name: vname.to_string(), subpath: (!sub.is_empty()).then_some(sub),
                },
                // Keep the base and relative path separate. Only the runtime
                // on the mount host can resolve and pin the selected object.
                #[cfg(target_os = "linux")]
                Prepared::Nfs { publication, .. } => {
                    publication.verify(&publication.export).map_err(|e| e.to_string())?;
                    let path = if sub.is_empty() {
                        publication.target.clone()
                    } else {
                        publication.pin(&c.name, index, &sub).await.map_err(|e| subpath_error(&e))?
                    };
                    MountSource::Nfs {
                        path: path.to_str().ok_or("non-UTF8 NFS mount")?.to_owned(),
                        noexec: publication.export.options.iter().any(|o| o == "noexec"),
                    }
                }
                #[cfg(target_os = "linux")]
                Prepared::Media { publication, .. } => {
                    let path = if sub.is_empty() {
                        publication.verify(publication.identity().0).map_err(|e| format!("{e:#}"))?;
                        publication.target.clone()
                    } else {
                        publication.pin(&c.name, index, &sub).map_err(|e| subpath_error(&e))?
                    };
                    let path = path.to_str().ok_or("non-UTF8 local mount")?.to_owned();
                    if publication.iscsi().is_some() && self.agent.runtime().scheme() == "containerd" {
                        // The worker verified the root or pinned the selected
                        // object above. Never pass an unresolved subPath to CRI.
                        MountSource::ExistingBind(path)
                    } else {
                        MountSource::LocalMedia { path, subpath: None }
                    }
                }
                #[cfg(target_os = "linux")]
                Prepared::Device { publication, .. } => {
                    publication.verify(&publication.source).map_err(|e| e.to_string())?;
                    let path = publication.target.to_str().ok_or("non-UTF8 device mount")?.to_owned();
                    if sub.is_empty() {
                        MountSource::Bind(path)
                    } else {
                        MountSource::HostPath { path, subpath: Some(sub), create_dir: false }
                    }
                }
                Prepared::HostPath(path) | Prepared::Static { path, host_path_type: None, .. } => {
                    #[cfg(target_os = "linux")]
                    let path = if super::selinux::enabled()
                        && let Prepared::Static { lease: Some(lease), .. } = prepared
                    {
                        let target = super::selinux::local_target(&self.dir, vname).map_err(|e| e.to_string())?;
                        if lease.matches(&target) {
                            target.to_str().ok_or("non-UTF8 local publication")?.to_owned()
                        } else if spec["securityContext"]["privileged"] == true && !target.exists() {
                            path.clone()
                        } else {
                            return Err("local volume publication changed".into());
                        }
                    } else { path.clone() };
                    if sub.is_empty() {
                        MountSource::Bind(path.clone())
                    } else {
                        MountSource::HostPath { path: path.clone(), subpath: Some(sub), create_dir: false }
                    }
                }
                Prepared::Static { path, host_path_type: Some(ty), .. } => {
                    MountSource::HostPath {
                        path: path.clone(),
                        subpath: (!sub.is_empty()).then_some(sub),
                        create_dir: ty == "DirectoryOrCreate",
                    }
                }
                Prepared::Csi { path, read_only: source_read_only, .. } => {
                    let bound;
                    let path = if sub.is_empty() {
                        path
                    } else {
                        let csi = self.agent.csi.as_ref().ok_or("CSI is disabled on this node")?;
                        bound = csi
                            .prepare_subpath(&self.uid, (path, *source_read_only), vname, &c.name, index, Path::new(&sub))
                            .await
                            .map_err(|e| subpath_error(&e))?;
                        &bound
                    };
                    MountSource::Bind(path.to_string_lossy().into_owned())
                }
                #[cfg(target_os = "linux")]
                Prepared::LocalBlock { .. } => return Err(format!("block volume {vname:?} requires volumeDevices")),
                Prepared::CsiBlock { .. } => {
                    return Err(format!("block volume {vname:?} requires volumeDevices"));
                }
            };
            // API data volumes are maintained by the agent and always read-only.
            let read_only = read_only || matches!(prepared, Prepared::Dir(_))
                || matches!(prepared, Prepared::Image(..) | Prepared::Csi { read_only: true, .. } | Prepared::Named { read_only: true, .. })
                || prepared.claim().is_some_and(|claim| claim.read_only);
            #[cfg(target_os = "linux")]
            let read_only = read_only || matches!(prepared, Prepared::Nfs { publication, .. } if publication.read_only)
                || matches!(prepared, Prepared::Media { publication, .. } if publication.read_only());
            let propagation = if matches!(prepared, Prepared::Image(..)) {
                Propagation::Private
            } else {
                Propagation::parse(s(m, "/mountPropagation"))
            };
            mounts.push(MountSpec { source, target, read_only, propagation });
        }
        let selinux = super::selinux::labels(&self.pod, spec, &self.dir,
            !self.microvm && matches!(self.agent.runtime().scheme(), "crun" | "containerd")).map_err(|e| format!("{e:#}"))?;
        if selinux.is_some() && spec["securityContext"]["privileged"] == true {
            self.agent.pod_event(&self.ns, &self.name, &self.uid, "Warning", "PrivilegedSELinux",
                format!("Container {} is privileged. SELinux volume labels apply, but the privileged process domain does not provide MCS isolation.", s(spec, "/name"))).await;
        }
        // The termination message file, read back when the container exits.
        if let Some(path) = self.termination_file(c) {
            if let Some(label) = &selinux {
                super::selinux::relabel(&path, &label.file).map_err(|e| format!("{e:#}"))?;
            }
            let target = match s(spec, "/terminationMessagePath") {
                "" => "/dev/termination-log".to_string(),
                t => t.to_string(),
            };
            if !mounts.iter().any(|m: &MountSpec| m.target == target) {
                mounts.push(MountSpec { source: MountSource::Bind(path.to_string_lossy().to_string()), target, read_only: false, propagation: Propagation::Private });
            }
        }
        for (file, target) in [("etc-hosts", "/etc/hosts"), ("resolv.conf", "/etc/resolv.conf")] {
            let path = self.dir.join(file);
            if path.exists() && !mounts.iter().any(|m: &MountSpec| m.target == target) {
                if let Some(label) = &selinux {
                    super::selinux::relabel(&path, &label.file).map_err(|e| format!("{e:#}"))?;
                }
                mounts.push(MountSpec { source: MountSource::Bind(path.to_string_lossy().to_string()), target: target.into(), read_only: false, propagation: Propagation::Private });
            }
        }
        let block_devices = volumes::block_devices(spec, volumes, &mounts)?;
        let security = spec.get("securityContext").cloned().unwrap_or(Value::Null);
        let pod_security = self.pod.pointer("/spec/securityContext").cloned().unwrap_or(Value::Null);
        let run_as_group = security.get("runAsGroup")
            .or_else(|| pod_security.get("runAsGroup"))
            .and_then(Value::as_i64);
        let user = security
            .get("runAsUser")
            .or_else(|| pod_security.get("runAsUser"))
            .and_then(Value::as_i64)
            .map(|u| {
                match run_as_group {
                    Some(g) => format!("{u}:{g}"),
                    None => u.to_string(),
                }
            });
        let caps = |field: &str| -> Vec<String> {
            security
                .pointer(&format!("/capabilities/{field}"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        let limit = |res: &str| spec.pointer(&format!("/resources/limits/{res}")).and_then(quantity::milli_of);
        let seccomp = |sc: &Value| sc.pointer("/seccompProfile/type").and_then(Value::as_str).map(str::to_string);
        let seccomp_type = seccomp(&security).or_else(|| seccomp(&pod_security));
        let mut supplemental_groups: Vec<u32> = pod_security
            .get("supplementalGroups")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_u64).map(|g| g as u32).collect())
            .unwrap_or_default();
        if let Some(g) = pod_security.get("fsGroup").and_then(Value::as_u64) {
            if !supplemental_groups.contains(&(g as u32)) {
                supplemental_groups.push(g as u32);
            }
        }
        for gid in volumes.into_iter().flat_map(|v| v.values())
            .filter_map(|volume| volume.claim()?.supplemental_gid)
        {
            if !supplemental_groups.contains(&gid) {
                supplemental_groups.push(gid);
            }
        }
        let mut plugin_mounts = device_spec.mounts;
        plugin_mounts.append(&mut mounts);
        if let Some(dra) = &self.dra {
            for device in dra.cdi_devices(spec) {
                if !device_spec.cdi_devices.contains(&device) {
                    device_spec.cdi_devices.push(device);
                }
            }
        }
        let mut labels = self.labels();
        labels.insert(LABEL_CONTAINER.into(), c.name.clone());
        labels.insert(LABEL_ATTEMPT.into(), c.attempts.to_string());
        if self.restart_generation > 0 && !c.ephemeral {
            labels.insert(RESTART_GENERATION.into(), self.restart_generation.to_string());
        }
        let can_resize = self.sandbox_supports_resize();
        let hash = if can_resize { Self::resize_hash(spec) } else { Self::container_hash(spec) };
        labels.insert(LABEL_HASH.into(), hash);
        labels.insert(LABEL_SERVICE_ENV_HASH.into(), service_hash);
        labels.insert(LABEL_VOLUME_SOURCES_HASH.into(), self.volume_sources_hash(spec));
        labels.insert(LABEL_ROLE.into(), if init { "init" } else { "container" }.into());
        if let Some(pod_labels) = self.pod.pointer("/metadata/labels").filter(|l| l.as_object().is_some_and(|o| !o.is_empty())) {
            labels.insert(crate::obs::logs::LABEL_POD_LABELS.into(), pod_labels.to_string());
        }
        let resources = if can_resize {
            Some(if c.ephemeral { resize::requirements(spec) } else {
                c.start_resources.clone().ok_or("waiting for resource allocation")?
            })
        } else if self.microvm {
            Some(resize::requirements(spec))
        } else {
            None
        };
        // Inherit limits for the runtime only. Keep the container's own
        // requirements in the resize journal and in containerStatuses.
        let budget = if can_resize { self.applied_budget() } else { &self.pod["spec"]["resources"] };
        let limits = resources.as_ref().map(|r| ContainerLimits::resolve(r, budget));
        let mut run = ContainerSpec {
            selinux,
            name: self.container_name(c),
            image: c.image().to_string(),
            entrypoint: None,
            cmd: None,
            env,
            working_dir: spec.get("workingDir").and_then(Value::as_str).filter(|w| !w.is_empty()).map(str::to_string),
            user,
            run_as_group,
            labels,
            mounts: plugin_mounts,
            block_devices,
            tty: spec.get("tty").and_then(Value::as_bool) == Some(true),
            stdin: spec.get("stdin").and_then(Value::as_bool) == Some(true),
            stdin_once: spec.get("stdinOnce").and_then(Value::as_bool) == Some(true),
            privileged: security.get("privileged").and_then(Value::as_bool) == Some(true),
            cap_add: caps("add"),
            cap_drop: caps("drop"),
            read_only_rootfs: security.get("readOnlyRootFilesystem").and_then(Value::as_bool) == Some(true),
            oom_score_adj: resources.as_ref().filter(|_| can_resize && !c.ephemeral).and_then(|granted| {
                let capacity = self.agent.resources.lock().unwrap().as_ref()
                    .and_then(super::pressure::Report::memory_capacity)
                    .or_else(|| self.node.pointer("/status/capacity/memory").and_then(quantity::positive_units)
                        .and_then(|bytes| u64::try_from(bytes).ok()));
                // A sidecar gets at least the protection of the smallest app.
                // Use granted resources even while a resize is pending.
                let minimum = if c.sidecar {
                    self.main.iter().filter(|app| !app.ephemeral)
                        .filter_map(|app| app.start_resources.as_ref())
                        .map(crate::kube::resources::memory_request_bytes).min()
                } else {
                    None
                };
                resources::oom_score_adj(self.start_spec().ok()?.as_ref(), granted, minimum, capacity)
            }),
            memory_limit: if let Some(limits) = limits {
                Some(limits.memory).filter(|n| *n > 0)
            } else {
                limit("memory").map(|m| (m / 1000) as i64)
                    .filter(|m| *m >= 6 * 1024 * 1024 || self.agent.runtime().scheme() == "containerd")
            },
            nano_cpus: if let Some(limits) = limits {
                Some(limits.nano_cpus).filter(|n| *n > 0)
            } else {
                limit("cpu").map(|m| (m * 1_000_000) as i64)
            },
            cpu_request_milli: if let Some(resources) = &resources {
                Some(limits.unwrap().cpu_request(resources))
            } else {
                spec.pointer("/resources/requests/cpu")
                    .or_else(|| spec.pointer("/resources/limits/cpu"))
                    .and_then(quantity::milli_of)
                    .map(|m| m as i64)
            },
            pod_resources: resources.filter(|_| !c.ephemeral),
            no_new_privileges: security.get("allowPrivilegeEscalation").and_then(Value::as_bool) == Some(false),
            seccomp_unconfined: seccomp_type.as_deref() == Some("Unconfined"),
            seccomp_strict: self.untrusted(),
            apparmor_profile: {
                let profile = |sc: &Value| sc.get("appArmorProfile").filter(|p| p.is_object()).cloned();
                profile(&security).or_else(|| profile(&pod_security)).and_then(|p| match p.get("type").and_then(Value::as_str) {
                    Some("RuntimeDefault") => Some(super::runtime::APPARMOR_DEFAULT.to_string()),
                    Some("Localhost") => p.get("localhostProfile").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string),
                    _ => None,
                })
            },
            run_as_non_root: security.get("runAsNonRoot").or_else(|| pod_security.get("runAsNonRoot")).and_then(Value::as_bool) == Some(true),
            pids_limit: self
                .pod
                .pointer("/metadata/annotations")
                .and_then(|a| a.get(crate::kube::podsecurity::PIDS_LIMIT))
                .and_then(Value::as_str)
                .and_then(|v| v.trim().parse::<i64>().ok())
                .filter(|n| *n > 0),
            supplemental_groups,
            supplemental_groups_policy: self.supplemental_groups_policy()?,
            // Namespaced sysctls belong to the sandbox's network namespace,
            // which joined containers cannot set; they are skipped.
            sysctls: HashMap::new(),
            share_process_namespace: self.pod.pointer("/spec/shareProcessNamespace").and_then(Value::as_bool) == Some(true),
            host_pid: self.pod.pointer("/spec/hostPID").and_then(Value::as_bool) == Some(true),
            cdi_devices: device_spec.cdi_devices,
            devices: device_spec.devices,
            annotations: device_spec.annotations,
        };
        let strings = |field: &str| -> Option<Vec<String>> {
            spec.get(field)
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(|x| expand(x, &env_pairs)).collect())
        };
        run.entrypoint = strings("command");
        run.cmd = strings("args");
        Ok(run)
    }

    /// The pod is of an untrusted namespace (the API server's annotation).
    fn untrusted(&self) -> bool {
        use crate::kube::podsecurity::{ISOLATION, UNTRUSTED};
        self.pod.pointer("/metadata/annotations").and_then(|a| a.get(ISOLATION)).and_then(Value::as_str) == Some(UNTRUSTED)
    }

    /// The CDI devices (GPUs...) the container gets for the node's CDI
    /// resources in its limits: its share of what the pod holds.
    fn cdi_devices(&self, init: bool, i: usize) -> Result<Vec<String>, String> {
        let devices = &self.agent.config().devices;
        let provides = |r: &str| devices.provides(r);
        let wants = |cs: &[Container]| -> Vec<_> { cs.iter().map(|c| cdi::container_requests(&c.spec, &provides)).collect() };
        let (init_wants, main_wants) = (wants(&self.init), wants(&self.main));
        let mine = if init { &init_wants[i] } else { &main_wants[i] };
        if mine.is_empty() {
            return Ok(Vec::new());
        }
        let mut held = std::collections::BTreeMap::new();
        for (kind, n) in cdi::pod_totals(&init_wants, &main_wants) {
            let names = devices.allocate(&self.uid, &kind, n).map_err(|e| format!("{e:#}"))?;
            held.insert(kind, names);
        }
        Ok(cdi::container_devices(&held, &main_wants, init, i, mine))
    }

    async fn evict(&mut self, message: String) {
        if !self.terminal && !self.deleting() {
            self.failed = Some(("Evicted".into(), message.clone()));
            self.agent.pod_event(&self.ns, &self.name, &self.uid, "Warning", "Evicted", message).await;
        }
    }

    fn phase(&self) -> &'static str {
        if self.failed.is_some() {
            return "Failed";
        }
        if self.restart_all || !self.initialized {
            return "Pending";
        }
        let policy = self.restart_policy();
        let regular = || self.main.iter().filter(|c| !c.ephemeral);
        let all_done = regular().next().is_some()
            && regular().all(|c| match c.exit_code() {
                Some(code) => self.terminal || !c.should_restart(policy, code),
                None => false,
            });
        if all_done {
            return if regular().all(|c| c.exit_code() == Some(0)) { "Succeeded" } else { "Failed" };
        }
        // A Created ID still counts as waiting. The kubelet treats a waiting
        // container with a prior termination as stopped for phase calculation.
        if regular().any(|c| matches!(c.state, State::Waiting { .. }) && c.last_state.is_none()) {
            return "Pending";
        }
        if regular().any(|c| c.running() || c.exit_code().is_some()) {
            "Running"
        } else {
            "Pending"
        }
    }

    fn container_status(&self, c: &Container) -> Value {
        let render = |state: &State| -> Value {
            match state {
                State::Waiting { reason, message } => {
                    let mut w = json!({"reason": reason});
                    if let Some(m) = message {
                        w["message"] = json!(m);
                    }
                    json!({"waiting": w})
                }
                State::Running { started_at } => json!({"running": {"startedAt": started_at}}),
                State::Terminated { exit_code, reason, message, started_at, finished_at, id } => {
                    let mut t = json!({"exitCode": exit_code, "reason": reason, "finishedAt": finished_at});
                    if let Some(started_at) = started_at {
                        t["startedAt"] = json!(started_at);
                    }
                    if !id.is_empty() {
                        t["containerID"] = json!(format!("{}://{id}", self.agent.runtime().container_scheme(id)));
                    }
                    if let Some(m) = message {
                        t["message"] = json!(m);
                    }
                    json!({"terminated": t})
                }
            }
        };
        // A container waiting to be restarted shows CrashLoopBackOff, with
        // the exit as its last state.
        let state = match (&c.state, c.next_start) {
            (State::Terminated { .. }, Some(t)) if t > Instant::now() => State::Waiting {
                reason: "CrashLoopBackOff".into(),
                message: Some(format!(
                    "back-off {}s restarting failed container={} pod={}_{}({})",
                    (c.backoff.as_secs() / 2).max(10),
                    c.name,
                    self.name,
                    self.ns,
                    self.uid
                )),
            },
            (s, _) => s.clone(),
        };
        let state = match (&state, &self.blocked) {
            (State::Waiting { .. }, Some((reason, message))) if c.id.is_none() => {
                State::Waiting { reason: reason.clone(), message: Some(message.clone()) }
            }
            (State::Waiting { .. }, None) if !c.init && !self.initialized => {
                State::Waiting { reason: "PodInitializing".into(), message: None }
            }
            (State::Waiting { reason, .. }, None) if init_shows_initializing(c.init, reason) => {
                State::Waiting { reason: "PodInitializing".into(), message: None }
            }
            _ => state,
        };
        let last_state = match (&c.last_state, &state) {
            (Some(last), State::Waiting { .. } | State::Running { .. }) => render(last),
            (_, State::Terminated { .. }) => c.previous_exit.as_deref().map(render).unwrap_or_else(|| json!({})),
            _ => json!({}),
        };
        let mut status = json!({
            "name": c.name,
            "image": c.image(),
            "imageID": c.image_id,
            // A plain init container that completed counts as ready.
            "ready": (c.ready && c.running()) || (c.init && !c.sidecar && c.exit_code() == Some(0)),
            "started": c.running() && c.started,
            "restartCount": c.attempts.saturating_sub(1),
            "state": render(&state),
            "lastState": last_state,
        });
        if let Some(id) = &c.id {
            status["containerID"] = json!(format!("{}://{id}", self.agent.runtime().container_scheme(id)));
            if let Some(user) = &c.initial_user {
                status["user"] = json!({"linux": user});
            }
        }
        if let Some(resources) = &c.effective_resources {
            status["resources"] = resources.clone();
            if let Some(requests) = resources["requests"].as_object().filter(|map| !map.is_empty()) {
                status["allocatedResources"] = Value::Object(requests.clone());
            }
        }
        status
    }

    fn condition_msg(&mut self, type_: &str, ok: bool, reason: Option<&str>, message: Option<String>) -> Value {
        let mut c = self.condition(type_, ok, reason);
        if let (Some(m), false) = (message, ok) {
            c["message"] = json!(m);
        }
        c
    }

    fn condition(&mut self, type_: &str, ok: bool, reason: Option<&str>) -> Value {
        let status = if ok { "True" } else { "False" };
        let entry = self
            .condition_times
            .entry(type_.to_string())
            .or_insert_with(|| (status.to_string(), now_str()));
        if entry.0 != status {
            *entry = (status.to_string(), now_str());
        }
        let mut c = json!({"type": type_, "status": status, "lastProbeTime": null, "lastTransitionTime": entry.1});
        if let (Some(r), false) = (reason, ok) {
            c["reason"] = json!(r);
        }
        c
    }

    fn status(&mut self) -> Value {
        let phase = self.phase();
        let terminal = matches!(phase, "Succeeded" | "Failed");
        let main_ready = self.main.iter().any(|c| !c.ephemeral)
            && self.main.iter().filter(|c| !c.ephemeral).all(|c| c.ready && c.running())
            && self.init.iter().filter(|c| c.sidecar).all(|c| c.ready && c.running());
        let containers_ready = main_ready && !terminal && !self.restart_all;
        let sandbox_ok = self.sandbox.is_some() && !terminal;
        let initialized = self.initialized;
        let incomplete: Vec<String> = self
            .init
            .iter()
            .filter(|c| if c.sidecar { !c.started } else { c.exit_code() != Some(0) })
            .map(|c| c.name.clone())
            .collect();
        let unready: Vec<String> = self
            .init
            .iter()
            .filter(|c| c.sidecar)
            .chain(self.main.iter().filter(|c| !c.ephemeral))
            .filter(|c| !(c.ready && c.running()))
            .map(|c| c.name.clone())
            .collect();
        let list = |what: &str, names: &[String]| (!names.is_empty()).then(|| format!("containers with {what} status: [{}]", names.join(" ")));
        let not_ready = if terminal { "PodCompleted" } else { "ContainersNotReady" };
        let unready_msg = list("unready", &unready);
        let mut conditions = vec![
            self.condition("PodReadyToStartContainers", sandbox_ok, None),
            self.condition_msg("Initialized", initialized, Some("ContainersNotInitialized"), list("incomplete", &incomplete)),
            self.condition_msg("Ready", containers_ready, Some(not_ready), unready_msg.clone()),
            self.condition_msg("ContainersReady", containers_ready, Some(not_ready), unready_msg),
        ];
        if self.restart_all || self.restart_generation > 0 {
            let mut condition = self.condition("AllContainersRestarting", self.restart_all && !terminal, None);
            if self.restart_all && !terminal {
                condition["reason"] = json!("RestartAllContainersStarted");
                condition["message"] = json!("container exited with restart policy rule");
            }
            conditions.push(condition);
        }
        if let Some((condition, reason, message)) = self.resize_condition.clone() {
            let mut resize_condition = self.condition(condition, true, None);
            if let Some(generation) = self.pod.pointer("/metadata/generation") {
                resize_condition["observedGeneration"] = generation.clone();
            }
            if let Some(reason) = reason {
                resize_condition["reason"] = json!(reason);
            }
            if !message.is_empty() {
                resize_condition["message"] = json!(message);
            }
            let other = if condition == "PodResizePending" { "PodResizeInProgress" } else { "PodResizePending" };
            self.condition_times.remove(other);
            conditions.push(resize_condition);
        } else {
            self.condition_times.remove("PodResizePending");
            self.condition_times.remove("PodResizeInProgress");
        }
        let pod_ip = self.pod_ip();
        let host_ip = self.agent.config().node_ip.clone();
        let host_ips: Vec<_> = self.agent.host_ips().into_iter().map(|ip| json!({"ip": ip})).collect();
        let observed_generation = self.pod.pointer("/metadata/generation").and_then(Value::as_i64).filter(|&generation| generation > 0);
        if let Some(generation) = observed_generation {
            for condition in &mut conditions {
                condition["observedGeneration"] = json!(generation);
            }
        }
        let mut status = json!({
            "phase": phase,
            "conditions": conditions,
            "hostIP": host_ip,
            "hostIPs": host_ips,
            "startTime": self.start_time,
            "containerStatuses": self.main.iter().filter(|c| !c.ephemeral).map(|c| self.container_status(c)).collect::<Vec<_>>(),
        });
        if self.sandbox_supports_resize() {
            // Before the first successful setup this is only the start target.
            // The hub retains any last confirmed budget during adoption.
            if self.pod_cgroup_ready && let Some(budget) = &self.applied_budget {
                status["resources"] = (**budget).clone();
            }
            let allocation = if self.resize_requested {
                self.pod["status"]["allocatedResources"].clone()
            } else {
                resources::allocation(&self.pod["spec"])
            };
            if allocation.as_object().is_some_and(|map| !map.is_empty()) {
                status["allocatedResources"] = allocation;
            }
        }
        if let Some(generation) = observed_generation {
            status["observedGeneration"] = json!(generation);
        }
        if self.main.iter().any(|c| c.ephemeral) {
            status["ephemeralContainerStatuses"] = json!(self.main.iter().filter(|c| c.ephemeral).map(|c| self.container_status(c)).collect::<Vec<_>>());
        }
        if !self.init.is_empty() {
            status["initContainerStatuses"] = json!(self.init.iter().map(|c| self.container_status(c)).collect::<Vec<_>>());
        }
        if !pod_ip.is_empty() {
            status["podIP"] = json!(pod_ip);
            status["podIPs"] = if self.host_network() {
                status["hostIPs"].clone()
            } else {
                let secondary = self.sandbox.as_ref().and_then(|s| s.ip_v6.as_deref());
                json!(std::iter::once(pod_ip.as_str()).chain(secondary).map(|ip| json!({"ip": ip})).collect::<Vec<_>>())
            };
        }
        if let Some((reason, message)) = &self.failed {
            status["message"] = json!(message);
            if reason != "Failed" {
                status["reason"] = json!(reason);
            }
        }
        status
    }

    // Release notices use the same link as the terminal status so the API
    // observes the phase change before it acts on cleanup.
    async fn report(&mut self) -> Option<Arc<Link>> {
        let status = self.status();
        let link = self.agent.link()?;
        let session = Arc::downgrade(&link);
        if self.last_sent.as_ref().is_some_and(|(last_link, last_status)| last_link.ptr_eq(&session) && *last_status == status) {
            return Some(link);
        }
        let msg = Message::PodStatus { namespace: self.ns.clone(), name: self.name.clone(), uid: self.uid.clone(), status: status.clone() };
        let sent = if self.terminal || self.deleting() {
            // Cleanup must continue while the session queue is full.
            link.tx.try_send(Frame::Control(msg)).is_ok()
        } else {
            link.send(msg).await
        };
        if sent {
            self.last_sent = Some((session, status));
            return Some(link);
        }
        if self.terminal {
            self.wake_in(CLEANUP_RETRY);
        }
        None
    }

    fn publish_view(&self) {
        if self.terminal {
            self.publish_terminal_logs(&[]);
            return;
        }
        let mut view = self.pod_view();
        view.ip = Some(self.pod_ip()).filter(|ip| !ip.is_empty());
        view.sandbox = self.sandbox.as_ref().map(|s| s.id.clone());
        for c in self.main.iter().chain(self.init.iter()) {
            view.containers.insert(c.name.clone(), (c.id.clone(), c.previous_id.clone()));
        }
        self.agent.set_view(&self.uid, view);
    }

    fn pod_view(&self) -> PodView {
        // An already completed Pod adopted for logs has no live attempts
        // from which to recompute its recorded terminal phase.
        let phase = match (self.terminal, s(&self.pod, "/status/phase")) {
            (true, "Succeeded") => "Succeeded",
            (true, "Failed") => "Failed",
            _ => self.phase(),
        };
        PodView {
            resource_containers: self.init.iter().filter(|c| c.sidecar)
                .chain(self.main.iter().filter(|c| !c.ephemeral))
                .map(|c| (c.name.clone(), self.dra.as_ref().map(|d| d.resources(&c.spec)).unwrap_or_default()))
                .collect(),
            start_time: self.start_time.clone(),
            started: self.main.iter().chain(&self.init).filter_map(|c| match &c.state {
                State::Running { started_at } => Some((c.name.clone(), started_at.clone())),
                _ => None,
            }).collect(),
            namespace: self.ns.clone(),
            name: self.name.clone(),
            phase,
            terminal: self.terminal,
            workload: super::pressure::Workload::of(&self.pod, self.volumes.as_ref()),
            labels: self
                .pod
                .pointer("/metadata/labels")
                .and_then(Value::as_object)
                .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
                .unwrap_or_default(),
            images: self.main.iter().chain(self.init.iter())
                .map(|c| (c.name.clone(), c.image().to_string()))
                .collect(),
            ..Default::default()
        }
    }

    /// Renew CSI publications, service-account tokens and Pod certificates independently.
    async fn refresh_projections(&mut self) {
        let deleting = self.deleting();
        let Some(volumes) = self.volumes.as_mut() else { return };
        if !deleting {
            for (name, volume) in volumes {
                let Prepared::Csi { republish_at: Some(mut due), .. } = *volume else { continue };
                if due <= Instant::now() {
                    let next = self.agent.republish_csi(&self.pod, name, volume).await
                        .unwrap_or_else(|_| Some(Instant::now() + Duration::from_secs(10)));
                    if let Prepared::Csi { republish_at, .. } = volume {
                        *republish_at = next;
                    }
                    let Some(next) = next else { continue };
                    due = next;
                }
                self.wake_at = Some(self.wake_at.map_or(due, |other| other.min(due)));
            }
        }
        let now = chrono::Utc::now().timestamp();
        if let Some(due) = self.agent.refresh_tokens(&self.pod, &self.dir, &self.node, now, self.microvm).await {
            self.wake_in(Duration::from_secs((due - now).clamp(1, 3600) as u64));
        }
        let Some(due) = podcert::next_due(&self.dir) else { return };
        if now >= due || std::mem::take(&mut self.certs_due_now) {
            if let Ok(v) = self.prepare_volumes().await {
                self.volumes = Some(v);
            }
        }
        if let Some(due) = podcert::next_due(&self.dir) {
            self.wake_in(Duration::from_secs((due - now).clamp(1, 3600) as u64));
        }
    }

    /// Inventory can find objects missing from the slots after an agent restart.
    /// Confirm removal before releasing devices or volumes.
    async fn remove_runtime_objects(&self, grace: Duration) -> anyhow::Result<()> {
        let runtime = self.agent.runtime();
        let ours = |container: &&RuntimeContainer| container.labels.get(LABEL_POD_UID) == Some(&self.uid);
        let containers = runtime.list().await?;
        for container in containers.iter().filter(ours).filter(|c| !is_sandbox(c)) {
            if container.state.may_be_running() {
                let _ = runtime.stop(&container.id, grace).await;
            }
            runtime.remove(&container.id).await?;
        }
        let confirmed = runtime.list().await?;
        anyhow::ensure!(
            confirmed.iter().filter(ours).all(is_sandbox),
            "Pod still has workload containers"
        );
        for sandbox in confirmed.iter().filter(ours) {
            runtime.remove(&sandbox.id).await?;
            if crate::kube::egress::selected(&self.pod) {
                super::netpol::release_egress(&sandbox.id).await?;
            }
        }
        if let Some(sandbox) = &self.sandbox
            && !confirmed.iter().any(|c| c.id == sandbox.id)
        {
            runtime.remove(&sandbox.id).await?;
            if crate::kube::egress::selected(&self.pod) {
                super::netpol::release_egress(&sandbox.id).await?;
            }
        }
        anyhow::ensure!(
            !runtime.list().await?.iter().any(|c| ours(&c)),
            "Pod still has runtime objects"
        );
        Ok(())
    }

    async fn teardown(&mut self, force: bool, mut removed: bool, messages: &mut mpsc::UnboundedReceiver<PodMsg>) {
        // Inventory cleanup below takes over any unfinished removal.
        self.retired_removal.shutdown().await;
        self.cancel_image_volume_setup().await;
        let rt = self.agent.runtime().clone();
        let initial_deadline = teardown_deadline(&self.pod, force);
        let (shorten, deadline) = watch::channel(initial_deadline);
        let (main_stops, main_stopped) = watch::channel(());
        let has_sidecars = self.init.iter().any(|c| c.sidecar && c.id.is_some());
        let mut previous_sidecar = None;
        let mut ids = Vec::new();
        let mut stops = Vec::new();
        // A terminating endpoint may still serve traffic. Keep its readiness
        // checks and their existing thresholds until the process stops, but
        // a startup or liveness failure must never restart it during grace.
        let terminating = !removed && !self.terminal && self.deleting();
        let draining = terminating && initial_deadline > Instant::now();
        let held = terminating && self.pod.pointer("/metadata/finalizers").and_then(Value::as_array).is_some_and(|f| !f.is_empty());
        for c in self.main.iter_mut().chain(&mut self.init) {
            if draining && c.running() && c.started {
                for kind in [ProbeKind::Startup, ProbeKind::Liveness] {
                    if let Some(task) = c.probes.remove(&kind) {
                        task.abort();
                    }
                }
            } else {
                c.stop_probes();
            }
        }
        for c in self.main.iter().chain(self.init.iter().rev()) {
            let pre_stop = c.id.as_deref().filter(|_| c.running() && c.image_stop_deadline.is_none()).and_then(|id| {
                let hook = c.spec.pointer("/lifecycle/preStop").filter(|h| h.is_object())?.clone();
                Some((hook, self.hook_target(c, id)))
            });
            for (id, hook, current) in [(c.id.clone(), pre_stop, true), (c.previous_id.clone(), None, false)] {
                let Some(id) = id else { continue };
                let mut prerequisites = [None, None];
                let stopped = if current && c.sidecar {
                    // A sidecar waits for the app containers and the next
                    // declared sidecar, up to the Pod's remaining grace.
                    prerequisites = [Some(main_stopped.clone()), previous_sidecar.take()];
                    let (stopped, signal) = watch::channel(());
                    previous_sidecar = Some(signal);
                    Some(stopped)
                } else if has_sidecars && current && !c.init && !c.ephemeral {
                    Some(main_stops.clone())
                } else {
                    None
                };
                ids.push(id.clone());
                let rt = rt.clone();
                let mut deadline = deadline.clone();
                let mut notify = (draining && current && c.running()).then(|| self.tx.clone());
                let inspect_exit = held && current && c.running();
                stops.push(tokio::spawn(async move {
                    if let Some((hook, target)) = hook {
                        let budget = deadline.borrow().saturating_duration_since(Instant::now());
                        if !budget.is_zero() {
                            let _ = before_teardown_deadline(&mut deadline, probe::run_handler(&*rt, &hook, &target, budget)).await;
                        }
                    }
                    if prerequisites.iter().any(Option::is_some) {
                        let _ = before_teardown_deadline(&mut deadline, async {
                            for mut prerequisite in prerequisites.into_iter().flatten() {
                                // A completed stop drops its sender.
                                let _ = prerequisite.changed().await;
                            }
                        }).await;
                    }
                    // Even zero-grace deletion gives the process its stop signal.
                    let mut stopped = stopped;
                    if stop_with_teardown_deadline(&*rt, &id, &mut deadline).await.is_ok() {
                        drop(stopped.take());
                        // The runtime exit stream can lag behind a successful
                        // stop. Do not keep checking this attempt during removal.
                        if let Some(tx) = notify.take() {
                            let _ = tx.send(PodMsg::Died(id.clone()));
                        }
                    }
                    // Removal discards the exit record. A completed stop alone
                    // does not prove the process exited or supply finishedAt.
                    let exit = if inspect_exit
                        && let Ok(Ok(Some(info))) = tokio::time::timeout(TERMINAL_RELEASE_RETRY, rt.inspect(&id)).await
                        && info.state == RuntimeContainerState::Exited && info.exit_code.is_some()
                    {
                        Some(info)
                    } else {
                        None
                    };
                    while let Err(error) = rt.remove(&id).await {
                        eprintln!("node-agent: removing container {id}: {error:#}");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    if let Some(tx) = notify {
                        let _ = tx.send(PodMsg::Died(id.clone()));
                    }
                    exit.map(|info| (id, info))
                }));
            }
        }
        drop(main_stops);
        let drained = async {
            let mut exits = Vec::new();
            for stop in stops {
                if let Ok(Some(exit)) = stop.await {
                    exits.push(exit);
                }
            }
            exits
        };
        tokio::pin!(drained);
        let exits = loop {
            let message = tokio::select! {
                exits = &mut drained => break exits,
                message = messages.recv() => message,
            };
            let next = match message {
                Some(PodMsg::Probe(result)) if draining && !removed && result.kind == ProbeKind::Readiness => {
                    self.on_probe(result).await;
                    self.report().await;
                    None
                }
                Some(PodMsg::Died(id)) if draining && !removed => {
                    if let Some(c) = self.main.iter_mut().chain(&mut self.init).find(|c| c.id.as_ref() == Some(&id)) {
                        c.stop_probes();
                        c.ready = false;
                        self.report().await;
                    }
                    None
                }
                Some(PodMsg::Delete { force }) => {
                    removed = true;
                    for c in self.main.iter_mut().chain(&mut self.init) {
                        c.stop_probes();
                    }
                    force.then(Instant::now)
                }
                Some(PodMsg::Update(pod)) if crate::kube::controllers::util::is_deleting(&pod) => {
                    let next = teardown_deadline(&pod, false);
                    self.pod = pod;
                    Some(next)
                }
                None => break drained.await,
                _ => None,
            };
            if let Some(next) = next {
                shorten.send_if_modified(|at| {
                    if next >= *at {
                        return false;
                    }
                    *at = next;
                    true
                });
            }
        };
        if !removed && !exits.is_empty() {
            // A finalizer may keep the Pod visible after cleanup. Publish
            // confirmed exits before sending the PodTerminated notice.
            for (id, info) in exits {
                self.record_container_exit(&id, Some(info)).await;
            }
            self.terminal = self.main.iter().filter(|c| !c.ephemeral).all(|c| c.exit_code().is_some());
            self.report().await;
        }
        for mut c in self.main.drain(..).chain(self.init.drain(..)) {
            c.stop_probes();
        }
        for id in &ids {
            self.agent.untrack_container(id);
        }
        if let Some(np) = self.agent.netpol() {
            // Before the address is released and given to another pod.
            np.unregister(&self.uid);
        }
        // A failed egress rollback can outlive the sandbox in runtime.list().
        while let Err(error) = self.rollback_rejected_sandbox().await {
            eprintln!("node-agent: rolling back sandbox of pod {}/{}: {error:#}", self.ns, self.name);
            tokio::time::sleep(TERMINAL_RELEASE_RETRY).await;
        }
        let grace = Duration::from_secs(MIN_STOP_GRACE_SECONDS);
        while let Err(error) = self.remove_runtime_objects(grace).await {
            eprintln!("node-agent: removing pod {}/{}: {error:#}", self.ns, self.name);
            tokio::time::sleep(TERMINAL_RELEASE_RETRY).await;
        }
        self.agent.config().devices.release(&self.uid);
        if let Some(sb) = self.sandbox.take() {
            self.agent.untrack_container(&sb.id);
        }
        self.finish_teardown(removed, messages).await;
    }
}

/// Docker reports nanosecond RFC 3339 times; Kubernetes uses seconds.
fn normalize_time(t: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(t)
        .map(|d| d.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|_| now_str())
}

fn expand(input: &str, env: &[(String, String)]) -> String {
    expand_with(input, |name| env_value(env, name))
}

fn env_value<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn set_env(env: &mut Vec<(String, String)>, name: String, value: String) {
    if let Some(slot) = env.iter_mut().find(|(key, _)| *key == name) {
        slot.1 = value;
    } else {
        env.push((name, value));
    }
}

fn service_env_hash(env: &[(String, String)]) -> String {
    hex::encode(Sha256::digest(serde_json::to_vec(env).expect("serialize Service environment")))
}

fn mount_subpath(mount: &Value, env: &[(String, String)]) -> anyhow::Result<String> {
    let literal = s(mount, "/subPath");
    let expr = s(mount, "/subPathExpr");
    anyhow::ensure!(
        literal.is_empty() || expr.is_empty(),
        "subPath and subPathExpr are mutually exclusive"
    );
    let path = if expr.is_empty() {
        literal.to_string()
    } else {
        let mut missing = BTreeSet::new();
        let expanded = expand_with(expr, |name| {
            let value = env_value(env, name).filter(|value| !value.is_empty());
            if value.is_none() {
                missing.insert(name.to_owned());
            }
            value
        });
        anyhow::ensure!(
            missing.is_empty(),
            "missing value for {}",
            missing.into_iter().collect::<Vec<_>>().join(", ")
        );
        expanded
    };
    anyhow::ensure!(
        !path.starts_with('/') && !path.split('/').any(|part| part == "..") && !path.contains('\0'),
        "subPath must be a relative path without '..' components or NUL bytes"
    );
    Ok(path)
}

/// Expand `$(VAR)` references; `$$` escapes a dollar sign.
fn expand_with<'a>(input: &str, mut lookup: impl FnMut(&str) -> Option<&'a str>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(stripped) = after.strip_prefix('$') {
            out.push('$');
            rest = stripped;
        } else if let Some(inner) = after.strip_prefix('(') {
            match inner.find(')') {
                Some(end) => {
                    let name = &inner[..end];
                    match lookup(name) {
                        Some(value) => out.push_str(value),
                        None => {
                            out.push_str("$(");
                            out.push_str(name);
                            out.push(')');
                        }
                    }
                    rest = &inner[end + 1..];
                }
                None => {
                    out.push('$');
                    rest = after;
                }
            }
        } else {
            out.push('$');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The cluster DNS as the server described it to this node.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ClusterDns {
    /// The server serves none: ClusterFirst falls back to the node's
    /// resolver, as the kubelet does without `clusterDNS`.
    Off,
    At(String),
    /// Served, but its address does not resolve here (yet).
    Unresolved(String),
}

fn sandbox_hostname(pod: &Value, name: &str, ns: &str) -> anyhow::Result<(String, Option<String>)> {
    if let Some(host) = pod["spec"]["hostnameOverride"].as_str() {
        // Recheck before writing /etc/hosts, including for stored Pods
        // admitted before hostnameOverride was validated. DNS names are ASCII.
        anyhow::ensure!(crate::kube::cel::lib::is_dns1123_subdomain(host).is_empty(), "invalid Pod hostnameOverride");
        let host = host.get(..63).map_or(host, |prefix| prefix.trim_end_matches(['-', '.']));
        return Ok((host.to_owned(), None));
    }
    let hostname = match s(pod, "/spec/hostname") {
        "" => name,
        h => h,
    };
    let hostname: String = hostname.chars().take(63).collect();
    let fqdn = match s(pod, "/spec/subdomain") {
        "" => None,
        sub => Some(format!("{hostname}.{sub}.{ns}.svc.{}", crate::kube::dns::DOMAIN)),
    };
    Ok((hostname, fqdn))
}

/// A pod's resolver: nameservers, search domains, options, and the address
/// `kube-dns` names stand for. Empty: the runtime gives the node's own.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PodDns {
    pub servers: Vec<String>,
    pub search: Vec<String>,
    pub options: Vec<String>,
    pub kube_dns: Option<String>,
}

/// What the kubelet puts in a pod's resolv.conf for its `dnsPolicy` and
/// `dnsConfig`. With a cluster DNS, ClusterFirst gets that server alone and
/// never the node's resolvers too: cluster names must not leak to the
/// Internet when the cluster DNS does not answer (a public resolver answers
/// `web` with 127.0.53.53).
pub(crate) fn pod_dns(pod: &Value, ns: &str, host_network: bool, cluster: &ClusterDns) -> anyhow::Result<PodDns> {
    let mut out = PodDns::default();
    let policy = s(pod, "/spec/dnsPolicy");
    let cluster_first = policy == "ClusterFirstWithHostNet" || (policy != "Default" && policy != "None" && !host_network);
    if cluster_first {
        match cluster {
            ClusterDns::Off => {}
            ClusterDns::Unresolved(host) => anyhow::bail!("the cluster DNS address {host} does not resolve on this node"),
            ClusterDns::At(dns) => {
                out.servers.push(dns.clone());
                let domain = crate::kube::dns::DOMAIN;
                out.search.extend([format!("{ns}.svc.{domain}"), format!("svc.{domain}"), domain.to_string()]);
                out.options.push("ndots:5".to_string());
                out.kube_dns = Some(dns.clone());
            }
        }
    }
    if policy == "None" {
        for n in pod.pointer("/spec/dnsConfig/nameservers").and_then(Value::as_array).into_iter().flatten() {
            out.servers.extend(n.as_str().map(str::to_string));
        }
    }
    for sr in pod.pointer("/spec/dnsConfig/searches").and_then(Value::as_array).into_iter().flatten() {
        out.search.extend(sr.as_str().map(str::to_string));
    }
    for opt in pod.pointer("/spec/dnsConfig/options").and_then(Value::as_array).into_iter().flatten() {
        let name = s(opt, "/name");
        let entry = match opt.get("value").and_then(Value::as_str) {
            Some(v) if !v.is_empty() => format!("{name}:{v}"),
            _ => name.to_string(),
        };
        let key = entry.split(':').next().unwrap_or_default().to_string();
        out.options.retain(|o| o.split(':').next() != Some(key.as_str()));
        out.options.push(entry);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::agent::{AgentConfig, Link, podcert_e2e::FakeRuntime};

    #[tokio::test]
    async fn host_network_downward_api_exposes_both_address_families() {
        let root = tempfile::tempdir().unwrap();
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "node".into(), root_dir: root.path().into(),
            node: json!({"metadata": {"name": "node"}, "status": {"addresses": [
                {"type": "InternalIP", "address": "10.0.0.1"},
                {"type": "Hostname", "address": "node"},
                {"type": "InternalIP", "address": "2001:db8::1"}
            ]}}), node_ip: "10.0.0.1".into(),
            devices: Default::default(), enable_csi: false, enable_dra: false,
            service_dataplane: Default::default(),
        });
        let _frames = agent.install_test_link();
        let env: Vec<_> = ["podIP", "podIPs", "hostIP", "hostIPs"].iter().map(|field| {
            json!({"name": field, "valueFrom": {"fieldRef": {"fieldPath": format!("status.{field}")}}})
        }).collect();
        agent.upsert(json!({
            "metadata": {"name": "app", "namespace": "default", "uid": "uid"},
            "spec": {"hostNetwork": true, "containers": [{
                "name": "app", "image": "cached:test", "imagePullPolicy": "Never", "env": env
            }]}
        }));
        until("host network container", || !agent.runtime().containers.lock().unwrap().is_empty()).await;
        let containers = agent.runtime().containers.lock().unwrap();
        let env = &containers.values().next().unwrap().env;
        for name in ["podIP", "hostIP"] {
            assert!(env.contains(&format!("{name}=10.0.0.1")));
            assert!(env.contains(&format!("{name}s=10.0.0.1,2001:db8::1")));
        }
    }

    #[tokio::test]
    async fn probe_nonlocal_redirect_warns_without_following_or_restarting() -> anyhow::Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "node".into(), root_dir: root.path().into(),
            node: json!({"metadata": {"name": "node"}}), node_ip: "10.0.0.1".into(),
            devices: Default::default(), enable_csi: false, enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        agent.pod_events.store(true, std::sync::atomic::Ordering::Relaxed);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        agent.upsert(json!({
            "metadata": {"name": "app", "namespace": "default", "uid": "uid"},
            "spec": {"containers": [{
                "name": "app", "image": "cached:test", "imagePullPolicy": "Never",
                "livenessProbe": {"httpGet": {"host": "127.0.0.1", "port": port, "path": "/redirect"}, "failureThreshold": 1}
            }]}
        }));
        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(&mut tcp).lines();
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.is_empty() {
                    break;
                }
            }
            let body = format!(r#"<a href="http://0.0.0.0/">Found</a>.{}"#, "é".repeat(1024));
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: //localhost:{port}/other\r\nContent-Length: {}\r\n\r\n{body}", body.len()
            );
            tcp.write_all(response.as_bytes()).await.unwrap();
            loop {
                let frame = tokio::select! {
                    _ = listener.accept() => panic!("probe followed a non-local redirect"),
                    frame = frames.recv() => frame.expect("agent disconnected"),
                };
                if let Frame::Control(Message::PodEvent { namespace, name, uid, event_type, reason, message }) = frame {
                    assert_eq!((namespace.as_str(), name.as_str(), uid.as_str()), ("default", "app", "uid"));
                    assert_eq!((event_type.as_str(), reason.as_str()), ("Warning", "ProbeWarning"));
                    assert!(message.starts_with(r#"Liveness probe warning: Probe terminated redirects, Response body: <a href="http://0.0.0.0/">Found</a>."#));
                    assert!((1023..=1024).contains(&message.len()));
                    break;
                }
            }
        }).await?;
        assert!(agent.runtime().stops.lock().unwrap().is_empty());
        agent.tell("uid", PodMsg::Delete { force: true });
        until("probe worker to stop", || !agent.has_worker("uid")).await;
        Ok(())
    }

    #[tokio::test]
    async fn runtime_class_selects_a_handler_and_never_falls_back_to_a_process_sandbox() -> anyhow::Result<()> {
        #[derive(Clone, Copy)]
        enum Sandbox {
            Absent,
            Legacy,
            Recorded,
            Mixed,
        }
        use Sandbox::*;

        #[derive(Clone, Copy)]
        enum Backend {
            Docker,
            Cri,
            Microvm,
            MicrovmWithSharedGrant,
            MicrovmWithDedicatedGrant,
            AgentRunCri,
            MicrovmWithoutGrant,
        }
        use Backend::*;

        for (backend, class, handler, existing, expected) in [
            (Docker, None, None, Absent, Ok(Some(""))),
            (MicrovmWithDedicatedGrant, Some("isolated"), Some("crun"), Absent, Err("dedicated microvm handler")),
            (MicrovmWithDedicatedGrant, Some("isolated"), Some("crun"), Mixed, Err("dedicated microvm handler")),
            (MicrovmWithDedicatedGrant, Some("isolated"), Some("microvm-shared"), Absent, Err("dedicated microvm handler")),
            (MicrovmWithDedicatedGrant, None, None, Absent, Err("dedicated microvm handler")),
            (AgentRunCri, Some("isolated"), Some("microvm"), Absent, Err("dedicated bundled microVM")),
            (Docker, Some("isolated"), Some("docker"), Absent, Ok(Some("docker"))),
            (Cri, Some("isolated"), Some("microvm"), Absent, Ok(Some("microvm"))),
            (Cri, Some("isolated"), Some("microvm-shared"), Absent, Err("handler \"microvm-shared\"")),
            (Microvm, Some("isolated"), Some("microvm-shared"), Absent, Err("Pod was not admitted for a shared microVM RuntimeClass")),
            (MicrovmWithSharedGrant, Some("isolated"), Some("crun"), Absent, Err("shared microVM runtime is unavailable")),
            (Docker, Some("isolated"), Some("microvm"), Absent, Err("handler \"microvm\"")),
            (Docker, Some("isolated"), Some("unknown"), Absent, Err("handler \"unknown\"")),
            (Docker, Some("isolated"), None, Absent, Err("RuntimeClass \"isolated\" not found")),
            (Docker, Some("isolated"), Some("microvm"), Legacy, Err("handler \"microvm\"")),
            (Docker, Some("isolated"), Some(""), Legacy, Err("RuntimeClass \"isolated\" has no handler")),
            (Docker, Some("isolated"), Some("microvm"), Mixed, Err("handler \"microvm\"")),
            (Docker, Some("isolated"), Some("docker"), Legacy, Ok(None)),
            (Microvm, Some("isolated"), Some("microvm"), Legacy, Ok(Some("microvm"))),
            (MicrovmWithoutGrant, Some("isolated"), Some("microvm"), Absent, Err(super::super::MICROVM_NODE_LABEL)),
            (Docker, Some("isolated"), None, Recorded, Ok(None)),
            (Cri, Some("isolated"), None, Legacy, Ok(None)),
        ] {
            let root = tempfile::tempdir()?;
            let mut runtime = FakeRuntime::default();
            runtime.cri = matches!(backend, Cri | AgentRunCri);
            runtime.microvm = matches!(backend, Microvm | MicrovmWithSharedGrant | MicrovmWithDedicatedGrant | MicrovmWithoutGrant);
            if matches!(existing, Recorded | Mixed) {
                let mut labels = HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into())]);
                labels.insert(LABEL_RUNTIME_HANDLER.into(), "docker".into());
                runtime.listed.lock().unwrap().push(RuntimeContainer {
                    id: "recorded-sandbox".into(),
                    labels,
                    state: RuntimeContainerState::Running,
                });
            }
            if matches!(existing, Legacy | Mixed) {
                runtime.listed.lock().unwrap().push(RuntimeContainer {
                    id: "existing-sandbox".into(),
                    labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into())]),
                    state: RuntimeContainerState::Running,
                });
            }
            let rejects_legacy = matches!(existing, Legacy | Mixed) && expected.is_err();
            if rejects_legacy {
                runtime.listed.lock().unwrap().extend([
                    RuntimeContainer {
                        id: "existing-workload".into(),
                        labels: HashMap::from([
                            (LABEL_POD_UID.into(), "uid".into()),
                            (LABEL_CONTAINER.into(), "app".into()),
                        ]),
                        state: RuntimeContainerState::Running,
                    },
                    RuntimeContainer {
                        id: "another-pod".into(),
                        labels: HashMap::from([
                            (LABEL_POD_UID.into(), "other".into()),
                            (LABEL_ROLE.into(), "sandbox".into()),
                        ]),
                        state: RuntimeContainerState::Running,
                    },
                ]);
            }
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "node".into(),
                root_dir: root.path().into(),
                node: json!({"metadata": {"name": "node"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut outgoing = agent.install_test_link();
            let link = agent.link().unwrap();
            agent.pod_events.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut pod = json!({
                "metadata": {"uid": "uid", "name": "pod", "namespace": "ns"},
                "spec": {
                    "nodeName": "node",
                    "restartPolicy": if matches!(backend, Microvm) { "Always" } else { "Never" },
                    "volumes": [{"name": "data", "emptyDir": {}}],
                    "containers": [{"name": "app", "image": "cached:test", "imagePullPolicy": "Never",
                        "volumeMounts": [{"name": "data", "mountPath": "/data"}]}],
                }
            });
            if let Some(class) = class {
                pod["spec"]["runtimeClassName"] = json!(class);
            }
            if matches!(backend, MicrovmWithDedicatedGrant | AgentRunCri) {
                pod["metadata"]["annotations"] = json!({(microvm_shared::DEDICATED): "true"});
                if matches!(backend, AgentRunCri) {
                    pod["metadata"]["annotations"][microvm_shared::RUN_KEYS[0]] = json!("run");
                }
            }
            if matches!(backend, MicrovmWithSharedGrant) {
                pod["metadata"]["annotations"] = json!({(crate::kube::microvm_shared::CLASS_UID): "old-class"});
            }
            agent.upsert(pod);
            let mut failure_event = false;
            let mut recreating_microvm = false;
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let frame = tokio::select! {
                        frame = outgoing.recv() => frame.expect("Pod status stream closed unexpectedly"),
                        _ = until("the replacement microVM sandbox", || agent.runtime().sandboxes.lock().unwrap().len() == 2),
                            if recreating_microvm => return,
                    };
                    match frame {
                        Frame::Control(Message::Get { id, resource, namespace, name, pod }) => {
                            assert!(namespace.is_empty());
                            let pod = pod.expect("RuntimeClass and Node lookups are scoped to the Pod");
                            assert_eq!((pod.namespace.as_str(), pod.name.as_str(), pod.uid.as_str()), ("ns", "pod", "uid"));
                            let object = match resource.as_str() {
                                "runtimeclasses" if Some(name.as_str()) == class => handler.map(|handler| json!({"handler": handler})),
                                "nodes" if name == "node" && matches!(backend, Microvm | MicrovmWithoutGrant) => {
                                    let eligible = if matches!(backend, Microvm) { "true" } else { "false" };
                                    Some(json!({"metadata": {"name": "node", "labels": {
                                        (super::super::MICROVM_NODE_LABEL): eligible
                                    }}}))
                                }
                                _ => panic!("unexpected lookup for {resource} {name}"),
                            };
                            let reply = link.pending.lock().unwrap().remove(&id).unwrap();
                            reply.send(object).unwrap();
                        }
                        Frame::Control(Message::PodEvent { event_type, reason, message, .. }) => {
                            assert_eq!((event_type.as_str(), reason.as_str()), ("Warning", "FailedCreatePodSandBox"));
                            assert!(message.contains(expected.unwrap_err()), "{message}");
                            failure_event = true;
                        }
                        Frame::Control(Message::PodStatus { status, .. }) => {
                            if let Err(detail) = expected {
                                let message = s(&status, "/containerStatuses/0/state/waiting/message");
                                assert_eq!(status["phase"], "Pending");
                                if message.contains(detail) {
                                    assert!(failure_event, "sandbox failure did not emit an event");
                                    return;
                                }
                            } else if status["phase"] == "Running" {
                                if !matches!(backend, Microvm) {
                                    return;
                                }
                                if !recreating_microvm {
                                    let sandbox = format!("sb-{}", agent.runtime().sandboxes.lock().unwrap()[0].name);
                                    let expected = (sandbox.clone(), volumes::microvm_empty_dir_volume("uid", "data"));
                                    assert_eq!(agent.runtime().prepared_volume_roots.lock().unwrap().as_slice(), [expected]);
                                    // The guest and its workload disappear together. The fake
                                    // runtime otherwise reports the old attempt as running forever.
                                    let id = agent.container_id("uid", "app", false).unwrap();
                                    agent.runtime().containers.lock().unwrap().remove(&id).unwrap();
                                    agent.workers.lock().unwrap()["uid"].send(PodMsg::Died(sandbox)).unwrap();
                                    recreating_microvm = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }).await?;
            let runtime = agent.runtime();
            let sandboxes = runtime.sandboxes.lock().unwrap();
            match expected {
                Ok(Some(handler)) => {
                    assert_eq!(sandboxes.len(), if recreating_microvm { 2 } else { 1 });
                    for sandbox in sandboxes.iter() {
                        assert_eq!(sandbox.runtime_handler, handler);
                        assert_eq!(sandbox.labels[LABEL_RUNTIME_HANDLER], handler);
                    }
                    if matches!(backend, Microvm) {
                        assert_eq!(runtime.removed.lock().unwrap().as_slice(), ["existing-sandbox"]);
                        assert_eq!(runtime.prepared_volume_roots.lock().unwrap().len(), 1,
                            "a replacement microVM must preserve existing emptyDir permissions");
                    }
                }
                Ok(None) => {
                    assert!(sandboxes.is_empty(), "the legacy sandbox should be adopted");
                    assert!(runtime.removed.lock().unwrap().is_empty());
                }
                Err(_) => {
                    assert!(sandboxes.is_empty());
                    assert!(runtime.containers.lock().unwrap().is_empty());
                    assert!(runtime.ensured.lock().unwrap().is_empty());
                    if rejects_legacy {
                        assert_eq!(runtime.stop_calls.lock().unwrap().as_slice(), ["existing-workload"]);
                        let removed = runtime.removed.lock().unwrap();
                        assert_eq!(removed.as_slice(), if matches!(existing, Mixed) {
                            &["existing-workload", "recorded-sandbox", "existing-sandbox"][..]
                        } else {
                            &["existing-workload", "existing-sandbox"][..]
                        });
                        let listed = runtime.listed.lock().unwrap();
                        assert_eq!(listed.len(), 1);
                        assert_eq!(listed[0].id, "another-pod");
                    } else {
                        assert!(runtime.removed.lock().unwrap().is_empty());
                    }
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn runtime_class_checks_current_node_labels_for_direct_binding() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "node".into(),
            root_dir: root.path().into(),
            node: json!({"metadata": {"name": "node", "labels": {"isolated": "true", "zone": "admitted"}}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut outgoing = agent.install_test_link();
        let link = agent.link().unwrap();
        agent.upsert(json!({
            "metadata": {"uid": "uid", "name": "pod", "namespace": "ns"},
            "spec": {
                "nodeName": "node",
                "nodeSelector": {"zone": "admitted"},
                "runtimeClassName": "class",
                "volumes": [{"name": "data", "emptyDir": {}}],
                "containers": [{"name": "app", "image": "cached:test", "imagePullPolicy": "Never",
                    "volumeMounts": [{"name": "data", "mountPath": "/data"}]}],
            }
        }));
        let labels = [
            json!({"zone": "admitted", "isolated": "false"}),
            json!({"zone": "other", "isolated": "true"}),
            json!({"zone": "admitted", "isolated": "true"}),
        ];
        let runtime = agent.runtime();
        let failures = tokio::time::timeout(Duration::from_secs(5), async {
            let mut failures = 0;
            while let Some(frame) = outgoing.recv().await {
                match frame {
                    Frame::Control(Message::Get { id, resource, namespace, name, pod }) => {
                        assert!(namespace.is_empty());
                        let pod = pod.expect("runtime inputs are scoped to the Pod");
                        assert_eq!((pod.namespace.as_str(), pod.name.as_str(), pod.uid.as_str()), ("ns", "pod", "uid"));
                        let object = match (resource.as_str(), name.as_str()) {
                            ("runtimeclasses", "class") => json!({"handler": "docker",
                                "scheduling": {"nodeSelector": {"isolated": "true"}}}),
                            ("nodes", "node") => json!({"metadata": {"name": "node", "labels": labels[failures]}}),
                            _ => panic!("unexpected lookup for {resource} {name}"),
                        };
                        let reply = link.pending.lock().unwrap().remove(&id).unwrap();
                        reply.send(Some(object)).unwrap();
                    }
                    Frame::Control(Message::PodStatus { status, .. }) if status["phase"] == "Running" => return failures,
                    Frame::Control(Message::PodStatus { status, .. }) => {
                        let message = s(&status, "/containerStatuses/0/state/waiting/message");
                        if message.contains("does not match the node selector") {
                            assert_eq!(status["phase"], "Pending");
                            assert!(message.contains(["isolated", "zone"][failures]), "{message}");
                            assert!(runtime.sandboxes.lock().unwrap().is_empty());
                            assert!(runtime.ensured.lock().unwrap().is_empty());
                            failures += 1;
                            agent.tell("uid", PodMsg::Wake);
                        }
                    }
                    _ => {}
                }
            }
            panic!("Pod status stream closed unexpectedly");
        }).await?;
        assert_eq!(failures, 2);
        assert_eq!(runtime.sandboxes.lock().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn microvm_adoption_requires_verified_ipv4() {
        assert!(microvm_address(Err(anyhow::anyhow!("guest Hello timed out"))).is_err());
        assert!(microvm_address(Ok((None, None))).is_err());
        assert!(microvm_address(Ok((Some("::1".into()), None))).is_err());
        let valid = (Some("10.42.0.2".into()), None);
        assert_eq!(microvm_address(Ok(valid.clone())).unwrap(), valid);
    }

    #[tokio::test]
    async fn microvm_adoption_replays_a_journaled_but_undelivered_attempt() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let mut runtime = FakeRuntime::default();
        runtime.microvm = true;
        let app = json!({"name": "app", "image": "cached:test"});
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer {
                id: "vm-active".into(), state: RuntimeContainerState::Running,
                labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into()),
                    (LABEL_RUNTIME_HANDLER.into(), "microvm".into())]),
            },
            RuntimeContainer {
                id: "vm-active.pending".into(), state: RuntimeContainerState::Unknown,
                labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_CONTAINER.into(), "app".into()),
                    (LABEL_ATTEMPT.into(), "0".into()), (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&app))]),
            },
        ]);
        runtime.inspect_results.lock().unwrap().insert("vm-active.pending".into(), [Ok(None)].into());
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "node".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "node"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false, enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        agent.upsert(json!({
            "metadata": {"uid": "uid", "name": "pod", "namespace": "ns"},
            "spec": {"nodeName": "node", "runtimeClassName": "microvm", "restartPolicy": "Never", "containers": [app]},
        }));
        wait_for_pod_status(&mut frames, "replayed attempt", |status| status["phase"] == "Running").await;
        let runtime = agent.runtime();
        let calls = runtime.create_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(runtime.containers.lock().unwrap()[&calls[0]].labels[LABEL_ATTEMPT], "0");
        assert!(runtime.removed.lock().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn microvm_loss_repeats_init_before_sidecar_and_app() -> anyhow::Result<()> {
        for (cold, notify) in [(false, true), (false, false), (true, false)] {
            let root = tempfile::tempdir()?;
            let mut runtime = FakeRuntime::default();
            runtime.microvm = true;
            let init = json!({"name": "init", "image": "cached:test"});
            let sidecar = json!({"name": "sidecar", "image": "cached:test", "restartPolicy": "Always"});
            let app = json!({"name": "app", "image": "cached:test"});
            let state = if cold { RuntimeContainerState::Exited } else { RuntimeContainerState::Running };
            runtime.listed.lock().unwrap().push(RuntimeContainer {
                id: "vm-old".into(), state,
                labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into()),
                    (LABEL_RUNTIME_HANDLER.into(), "microvm".into())]),
            });
            for spec in [&init, &sidecar, &app] {
                let name = s(spec, "/name");
                let id = format!("vm-old.{name}");
                let state = if name == "init" { RuntimeContainerState::Exited } else { state };
                runtime.listed.lock().unwrap().push(RuntimeContainer {
                    id: id.clone(), state, labels: HashMap::from([
                        (LABEL_POD_UID.into(), "uid".into()), (LABEL_CONTAINER.into(), name.into()),
                        (LABEL_ATTEMPT.into(), "0".into()), (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(spec)),
                    ]),
                });
                if name == "init" {
                    runtime.inspect_results.lock().unwrap().insert(id, [Ok(Some(ContainerInfo {
                        state, exit_code: Some(0), ..Default::default()
                    }))].into());
                }
            }
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "node".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "node"}}),
                node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false, enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut frames = agent.install_test_link();
            let link = agent.link().unwrap();
            agent.upsert(json!({
                "metadata": {"uid": "uid", "name": "pod", "namespace": "ns"},
                "spec": {"nodeName": "node", "runtimeClassName": "microvm", "restartPolicy": "Always",
                    "initContainers": [init, sidecar], "containers": [app]},
            }));
            if !cold {
                wait_for_pod_status(&mut frames, "initial app running", |status| status["phase"] == "Running").await;
                for entry in agent.runtime().listed.lock().unwrap().iter_mut() {
                    entry.state = RuntimeContainerState::Exited;
                }
                if notify {
                    agent.tell("uid", PodMsg::Died("vm-old".into()));
                }
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(frame) = frames.recv().await {
                    match frame {
                        Frame::Control(Message::Get { resource, id, .. }) => {
                            let object = match resource.as_str() {
                                "runtimeclasses" => json!({"handler": "microvm"}),
                                "nodes" => json!({"metadata": {"name": "node", "labels": {
                                    (super::super::MICROVM_NODE_LABEL): "true"
                                }}}),
                                _ => panic!("unexpected lookup for {resource}"),
                            };
                            link.pending.lock().unwrap().remove(&id).unwrap().send(Some(object)).unwrap();
                        }
                        Frame::Control(Message::PodStatus { status, .. })
                            if status.pointer("/initContainerStatuses/0/state/running").is_some() => return,
                        _ => {}
                    }
                }
                panic!("worker stopped before restarting init");
            }).await?;
            let runtime = agent.runtime();
            let created = runtime.create_calls.lock().unwrap().clone();
            assert_eq!(created.len(), 1);
            let init_id = created[0].clone();
            let labels = runtime.containers.lock().unwrap()[&init_id].labels.clone();
            assert_eq!(labels[LABEL_CONTAINER], "init");
            assert_eq!(labels[LABEL_ATTEMPT], "1");
            runtime.inspect_results.lock().unwrap().insert(init_id.clone(), [Ok(Some(ContainerInfo {
                state: RuntimeContainerState::Exited, exit_code: Some(0), ..Default::default()
            }))].into());
            agent.tell("uid", PodMsg::Died(init_id));
            until("replacement app", || runtime.create_calls.lock().unwrap().len() == 3).await;
            let calls = runtime.create_calls.lock().unwrap();
            let containers = runtime.containers.lock().unwrap();
            let order: Vec<_> = calls.iter().map(|id| containers[id].labels[LABEL_CONTAINER].as_str()).collect();
            assert_eq!(order, ["init", "sidecar", "app"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn unknown_microvm_inventory_preserves_existing_attempts_during_adoption() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let mut runtime = FakeRuntime::default();
        runtime.microvm = true;
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer {
                id: "vm-sandbox".into(),
                labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into())]),
                state: RuntimeContainerState::Unknown,
            },
            RuntimeContainer {
                id: "vm-active-attempt".into(),
                labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_CONTAINER.into(), "app".into())]),
                state: RuntimeContainerState::Running,
            },
        ]);
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "node".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "node"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false, enable_dra: false,
            service_dataplane: Default::default(),
        });
        let _link = agent.install_test_link();
        agent.upsert(json!({
            "metadata": {"uid": "uid", "name": "pod", "namespace": "ns"},
            "spec": {"nodeName": "node", "runtimeClassName": "microvm", "containers": [{"name": "app", "image": "cached:test"}]},
        }));
        tokio::time::timeout(Duration::from_secs(3), async {
            while *agent.runtime().list_calls.lock().unwrap() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await?;
        assert!(agent.runtime().stop_calls.lock().unwrap().is_empty());
        assert!(agent.runtime().removed.lock().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn runtime_class_adoption_waits_for_current_class_and_node() -> anyhow::Result<()> {
        let app = json!({"name": "app", "image": "cached:test"});
        let class = json!({"handler": "docker", "scheduling": {"nodeSelector": {"isolated": "true"}}});
        for (labels, mismatch) in [
            (json!({"isolated": "true", "zone": "admitted"}), None),
            (json!({"isolated": "false", "zone": "admitted"}), Some("isolated")),
            (json!({"isolated": "true", "zone": "other"}), Some("zone")),
        ] {
            let root = tempfile::tempdir()?;
            let runtime = FakeRuntime::default();
            runtime.listed.lock().unwrap().extend([
                RuntimeContainer {
                    id: "existing-sandbox".into(),
                    labels: HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into())]),
                    state: RuntimeContainerState::Running,
                },
                RuntimeContainer {
                    id: "existing-app".into(),
                    labels: HashMap::from([
                        (LABEL_POD_UID.into(), "uid".into()),
                        (LABEL_CONTAINER.into(), "app".into()),
                        (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&app)),
                    ]),
                    state: RuntimeContainerState::Running,
                },
            ]);
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "node".into(),
                root_dir: root.path().into(),
                node: json!({"metadata": {"name": "node"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut outgoing = agent.install_test_link();
            let link = agent.link().unwrap();
            let runtime = agent.runtime();
            agent.upsert(json!({
                "metadata": {"uid": "uid", "name": "pod", "namespace": "ns"},
                "spec": {
                    "nodeName": "node",
                    "nodeSelector": {"zone": "admitted"},
                    "runtimeClassName": "class",
                    "containers": [app, {"name": "pending", "image": "cached:test", "imagePullPolicy": "Never"}],
                },
            }));
            tokio::time::timeout(Duration::from_secs(5), async {
                let (mut class_reads, mut node_reads) = (0, 0);
                while let Some(frame) = outgoing.recv().await {
                    match frame {
                        Frame::Control(Message::Get { id, resource, namespace, name, pod }) => {
                            assert!(namespace.is_empty());
                            let pod = pod.expect("runtime inputs are scoped to the Pod");
                            assert_eq!((pod.namespace.as_str(), pod.name.as_str(), pod.uid.as_str()), ("ns", "pod", "uid"));
                            let reply = link.pending.lock().unwrap().remove(&id).unwrap();
                            if node_reads < 3 {
                                assert!(runtime.removed.lock().unwrap().is_empty());
                                assert!(runtime.stop_calls.lock().unwrap().is_empty());
                                assert!(runtime.containers.lock().unwrap().is_empty());
                            }
                            match (resource.as_str(), name.as_str()) {
                                ("runtimeclasses", "class") => {
                                    class_reads += 1;
                                    reply.send((class_reads > 1).then(|| class.clone())).unwrap();
                                    if class_reads == 1 {
                                        agent.tell("uid", PodMsg::Wake);
                                    }
                                }
                                ("nodes", "node") => {
                                    node_reads += 1;
                                    match node_reads {
                                        1 => reply.send(None).unwrap(),
                                        2 => drop(reply),
                                        _ => reply.send(Some(json!({"metadata": {"name": "node", "labels": labels}}))).unwrap(),
                                    }
                                    if node_reads < 3 {
                                        agent.tell("uid", PodMsg::Wake);
                                    }
                                }
                                _ => panic!("unexpected lookup for {resource} {name}"),
                            }
                        }
                        Frame::Control(Message::PodStatus { status, .. }) => {
                            if let Some(label) = mismatch {
                                let message = s(&status, "/containerStatuses/0/state/waiting/message");
                                assert_eq!(status["phase"], "Pending");
                                assert!(message.contains("does not match the node selector"), "{message}");
                                assert!(message.contains(label), "{message}");
                            } else if status.pointer("/containerStatuses/1/state/running").is_none() {
                                continue;
                            }
                            assert!(class_reads >= 4);
                            assert!(node_reads >= 3);
                            return;
                        }
                        _ => {}
                    }
                }
                panic!("Pod status stream closed unexpectedly");
            }).await?;
            assert!(runtime.sandboxes.lock().unwrap().is_empty());
            if mismatch.is_some() {
                assert_eq!(runtime.stop_calls.lock().unwrap().as_slice(), ["existing-app"]);
                assert_eq!(runtime.removed.lock().unwrap().as_slice(), ["existing-app", "existing-sandbox"]);
                assert!(runtime.containers.lock().unwrap().is_empty());
            } else {
                assert!(runtime.removed.lock().unwrap().is_empty());
                let created = runtime.containers.lock().unwrap();
                assert_eq!(created.len(), 1);
                assert_eq!(created.values().next().unwrap().labels[LABEL_CONTAINER], "pending");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn runtime_class_deletion_avoids_hooks_in_unverified_legacy_sandboxes() -> anyhow::Result<()> {
        let app = json!({"name": "app", "image": "cached:test", "lifecycle": {"preStop": {"exec": {
            "command": ["example-pre-stop"]
        }}}});
        for recorded in [false, true] {
            let root = tempfile::tempdir()?;
            let runtime = FakeRuntime::default();
            let mut sandbox = HashMap::from([(LABEL_POD_UID.into(), "uid".into()), (LABEL_ROLE.into(), "sandbox".into())]);
            if recorded {
                sandbox.insert(LABEL_RUNTIME_HANDLER.into(), "docker".into());
            }
            runtime.listed.lock().unwrap().extend([
                RuntimeContainer { id: "sandbox".into(), labels: sandbox, state: RuntimeContainerState::Running },
                RuntimeContainer {
                    id: "app".into(),
                    labels: HashMap::from([
                        (LABEL_POD_UID.into(), "uid".into()),
                        (LABEL_CONTAINER.into(), "app".into()),
                        (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&app)),
                    ]),
                    state: RuntimeContainerState::Running,
                },
            ]);
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "node".into(),
                root_dir: root.path().into(),
                node: json!({"metadata": {"name": "node"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let _outgoing = agent.install_test_link();
            agent.upsert(json!({
                "metadata": {"uid": "uid", "name": "pod", "namespace": "ns",
                    "deletionTimestamp": now_str(), "deletionGracePeriodSeconds": 10},
                "spec": {"nodeName": "node", "runtimeClassName": "class", "containers": [app]},
            }));
            until("the deleting Pod to be torn down", || !agent.has_worker("uid")).await;
            let runtime = agent.runtime();
            let hooks = runtime.exec_calls.lock().unwrap();
            if recorded {
                assert_eq!(hooks.as_slice(), [("app".to_owned(), vec!["example-pre-stop".to_owned()])]);
            } else {
                assert!(hooks.is_empty());
            }
            assert_eq!(runtime.removed.lock().unwrap().as_slice(), ["app", "sandbox"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn image_volume_uses_pull_secrets_and_cancels_inflight_setup() -> anyhow::Result<()> {
        use base64::Engine as _;

        let root = tempfile::tempdir()?;
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut runtime = FakeRuntime::default();
        runtime.image_volume_gate = Some(gate.clone());
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "test".into(),
            root_dir: root.path().into(),
            node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut outgoing = agent.install_test_link();
        let link = agent.link().unwrap();
        let replies = tokio::spawn(async move {
            let auth = json!({"auths":{"ghcr.io":{"username":"test-user","password":"test-password"}}});
            let auth = base64::engine::general_purpose::STANDARD.encode(auth.to_string());
            let secret = json!({"type":"kubernetes.io/dockerconfigjson","data":{".dockerconfigjson":auth}});
            while let Some(frame) = outgoing.recv().await {
                if let Frame::Control(Message::Get { id, resource, namespace, name, .. }) = frame {
                    assert_eq!((resource.as_str(), namespace.as_str(), name.as_str()), ("secrets", "app", "registry"));
                    if let Some(reply) = link.pending.lock().unwrap().remove(&id) {
                        let _ = reply.send(Some(secret.clone()));
                    }
                }
            }
        });
        let pod = |uid: &str| json!({
            "metadata": {"uid": uid, "name": uid, "namespace": "app"},
            "spec": {
                "imagePullSecrets": [{"name": "registry"}],
                "volumes": [
                    {"name": "assets", "image": {"reference": "ghcr.io/team/assets", "pullPolicy": "Always"}},
                    {"name": "unused", "image": {"reference": "absent", "pullPolicy": "Never"}}
                ],
                "containers": [{"name": "app", "image": "cached:test", "imagePullPolicy": "Never",
                    "volumeMounts": [{"name": "assets", "mountPath": "/assets", "subPath": "data.json", "readOnly": false}]}]
            }
        });
        let runtime = agent.runtime();
        agent.upsert(pod("deleted"));
        until("the deleted Pod to request an image volume", || runtime.image_volume_requests.lock().unwrap().len() == 1).await;
        agent.tell("deleted", PodMsg::Delete { force: true });
        until("the worker to delete the Pod during setup", || !agent.has_worker("deleted")).await;
        assert!(runtime.containers.lock().unwrap().is_empty());
        assert_eq!(*runtime.removed_image_volumes.lock().unwrap(), ["deleted"]);

        agent.upsert(pod("mounted"));
        until("the second Pod to request an image volume", || runtime.image_volume_requests.lock().unwrap().len() == 2).await;
        gate.add_permits(1);
        until("the container to start with the image mount", || !runtime.containers.lock().unwrap().is_empty()).await;
        {
            let requests = runtime.image_volume_requests.lock().unwrap();
            assert_eq!(requests[1], ("mounted".into(), "assets".into(), "ghcr.io/team/assets".into(),
                ImagePullPolicy::Always, Some(("test-user".into(), "test-password".into()))));
            let specs = runtime.containers.lock().unwrap();
            let mount = specs.values().next().unwrap().mounts.iter().find(|mount| mount.target == "/assets").unwrap();
            assert!(mount.read_only);
            assert_eq!(mount.propagation, Propagation::Private);
            assert!(matches!(&mount.source, MountSource::Image { path, subpath }
                if path.ends_with("mounted/assets") && subpath.as_deref() == Some("data.json")));
        }
        agent.tell("mounted", PodMsg::Delete { force: true });
        until("the worker to remove the mounted Pod", || !agent.has_worker("mounted")).await;
        assert_eq!(*runtime.removed_image_volumes.lock().unwrap(), ["deleted", "mounted"]);
        replies.abort();
        Ok(())
    }

    #[tokio::test]
    async fn teardown_stops_each_container_after_its_own_hook() {
        let root = tempfile::tempdir().unwrap();
        let agent = Agent::new(
            FakeRuntime::default(),
            AgentConfig {
                node_name: "node".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "node"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let (tx, _messages) = mpsc::channel(32);
        agent.link.send_replace(Some(Arc::new(Link::new(tx))));
        for (force, sidecars, shorten) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
            let grace = if shorten { 60 } else { 4 };
            let mut pod = json!({
                "metadata": {"name": "test", "namespace": "default", "uid": "test"},
                "spec": {
                    "terminationGracePeriodSeconds": grace,
                    "containers": [
                        {"name": "long", "image": "cached:test", "lifecycle": {"preStop": {"sleep": {"seconds": if sidecars { 2 } else { 30 }}}}},
                        {"name": "short", "image": "cached:test", "lifecycle": {"preStop": {"sleep": {"seconds": 1}}}},
                        {"name": "sibling", "image": "cached:test"},
                    ],
                },
            });
            if sidecars {
                pod["spec"]["initContainers"] = json!([
                    {"name": "first-sidecar", "image": "cached:test", "restartPolicy": "Always"},
                    {"name": "last-sidecar", "image": "cached:test", "restartPolicy": "Always"},
                ]);
            }
            agent.upsert(pod.clone());
            let running_ids = || {
                let views = agent.views.lock().unwrap();
                let count = if sidecars { 5 } else { 3 };
                let view = views.get("test").filter(|view| view.containers.len() == count)?;
                view.containers
                    .iter()
                    .map(|(name, (id, _))| Some((id.clone()?, name.clone())))
                    .collect::<Option<HashMap<_, _>>>()
            };
            let ids = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(ids) = running_ids() {
                        break ids;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("pod containers did not start");

            if shorten {
                pod["metadata"]["deletionTimestamp"] = json!(now_str());
                pod["metadata"]["deletionGracePeriodSeconds"] = json!(grace);
                agent.upsert(pod);
                tokio::time::timeout(Duration::from_secs(2), async {
                    while agent.runtime().stops.lock().unwrap().is_empty() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.expect("the hookless sibling did not stop");
                agent.tell("test", PodMsg::Delete { force: true });
            } else {
                agent.tell("test", PodMsg::Delete { force });
            }
            tokio::time::timeout(Duration::from_secs(8), async {
                while agent.has_worker("test") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("pod teardown did not finish");

            let calls = std::mem::take(&mut *agent.runtime().stops.lock().unwrap());
            let mut stops: Vec<_> = calls
                .iter()
                .map(|(id, grace)| (ids[id].as_str(), grace.as_secs()))
                .collect();
            if shorten {
                assert_eq!(stops[0], ("sibling", 60));
                assert!(stops.contains(&("long", 2)));
            } else if force {
                stops.sort_unstable();
                assert_eq!(stops, [("long", 2), ("short", 2), ("sibling", 2)]);
            } else {
                assert_eq!(stops[..3], [("sibling", 4), ("short", 3), ("long", 2)]);
                if sidecars {
                    assert_eq!(stops[3..], [("last-sidecar", 2), ("first-sidecar", 2)]);
                } else {
                    assert_eq!(stops.len(), 3);
                }
            }
        }
    }

    #[test]
    fn init_containers_pulling_their_image_show_pod_initializing() {
        assert!(init_shows_initializing(true, "ContainerCreating"));
        assert!(!init_shows_initializing(true, "ErrImagePull"));
        assert!(!init_shows_initializing(true, "ImagePullBackOff"));
        assert!(!init_shows_initializing(false, "ContainerCreating"), "app containers show ContainerCreating");
    }

    #[test]
    fn hostname_override_replaces_both_hostname_and_domain() -> anyhow::Result<()> {
        let resolve = |pod: &Value| sandbox_hostname(pod, "my-pod", "default");
        let mut pod = json!({"spec":{"hostname":"original","subdomain":"app"}});
        assert_eq!(resolve(&pod)?, ("original".into(), Some("original.app.default.svc.cluster.local".into())));
        pod["spec"]["hostnameOverride"] = json!("override.example");
        assert_eq!(resolve(&pod)?, ("override.example".into(), None));
        pod["spec"]["hostnameOverride"] = json!(format!("{}.a", "a".repeat(62)));
        assert_eq!(resolve(&pod)?, ("a".repeat(62), None));
        pod["spec"]["hostnameOverride"] = json!("bad\nentry");
        assert!(resolve(&pod).is_err());
        Ok(())
    }

    #[test]
    fn cluster_first_gets_the_cluster_dns_alone() {
        let pod = json!({"spec": {"containers": []}});
        let dns = pod_dns(&pod, "web", false, &ClusterDns::At("10.42.0.1".into())).unwrap();
        assert_eq!(dns.servers, vec!["10.42.0.1".to_string()]);
        assert_eq!(dns.search, vec!["web.svc.cluster.local", "svc.cluster.local", "cluster.local"]);
        assert_eq!(dns.options, vec!["ndots:5"]);
        assert_eq!(dns.kube_dns.as_deref(), Some("10.42.0.1"));
        // Not resolvable yet: the sandbox fails (and is retried) rather than
        // getting the node's resolvers.
        assert!(pod_dns(&pod, "web", false, &ClusterDns::Unresolved("host-gateway".into())).is_err());
        // No cluster DNS at all: the node's resolver, as the kubelet does.
        assert_eq!(pod_dns(&pod, "web", false, &ClusterDns::Off).unwrap(), PodDns::default());
        // Host network: Default unless ClusterFirstWithHostNet.
        assert!(pod_dns(&pod, "web", true, &ClusterDns::At("10.42.0.1".into())).unwrap().servers.is_empty());
        let hostnet = json!({"spec": {"dnsPolicy": "ClusterFirstWithHostNet"}});
        assert_eq!(pod_dns(&hostnet, "web", true, &ClusterDns::At("10.42.0.1".into())).unwrap().servers, vec!["10.42.0.1".to_string()]);
    }

    #[test]
    fn dns_policies_and_config() {
        let at = ClusterDns::At("10.42.0.1".into());
        let default = json!({"spec": {"dnsPolicy": "Default"}});
        assert_eq!(pod_dns(&default, "web", false, &at).unwrap(), PodDns::default());
        let none = json!({"spec": {"dnsPolicy": "None", "dnsConfig": {"nameservers": ["1.1.1.1"], "searches": ["example.com"], "options": [{"name": "ndots", "value": "2"}, {"name": "edns0"}]}}});
        let dns = pod_dns(&none, "web", false, &at).unwrap();
        assert_eq!(dns.servers, vec!["1.1.1.1".to_string()]);
        assert_eq!(dns.search, vec!["example.com".to_string()]);
        assert_eq!(dns.options, vec!["ndots:2".to_string(), "edns0".to_string()]);
        assert_eq!(dns.kube_dns, None);
        // dnsConfig options override the cluster default (ndots).
        let tuned = json!({"spec": {"dnsConfig": {"options": [{"name": "ndots", "value": "1"}]}}});
        assert_eq!(pod_dns(&tuned, "web", false, &at).unwrap().options, vec!["ndots:1".to_string()]);
    }

    #[test]
    fn expands_variables() {
        let env = vec![("A".to_string(), "1".to_string()), ("B".to_string(), "x".to_string())];
        assert_eq!(expand("$(A)-$(B)", &env), "1-x");
        assert_eq!(expand("$(MISSING)", &env), "$(MISSING)");
        assert_eq!(expand("$$(A)", &env), "$(A)");
        assert_eq!(expand("cost $5", &env), "cost $5");
    }

    #[test]
    fn mount_subpath_expands_resolved_values_and_rejects_unsafe_input() {
        let env = [
            ("POD".into(), "worker".into()),
            ("UP".into(), "safe/../outside".into()),
            ("ABS".into(), "/outside".into()),
            ("EMPTY".into(), String::new()),
        ];
        assert_eq!(mount_subpath(&json!({}), &env).unwrap(), "");
        assert_eq!(mount_subpath(&json!({"subPath": "$(POD)/file"}), &env).unwrap(), "$(POD)/file");
        assert_eq!(mount_subpath(&json!({"subPathExpr": "$(POD)/$$(NAME)"}), &env).unwrap(), "worker/$(NAME)");
        for mount in [
            json!({"subPath": "/"}),
            json!({"subPath": "nested/../path"}),
            json!({"subPath": "nul\0byte"}),
            json!({"subPathExpr": "$(ABS)"}),
            json!({"subPathExpr": "$(UP)"}),
            json!({"subPathExpr": "$(MISSING)"}),
            json!({"subPathExpr": "nested/$(EMPTY)"}),
            json!({"subPath": "one", "subPathExpr": "two"}),
        ] {
            assert!(mount_subpath(&mount, &env).is_err(), "{mount}");
        }
    }
    #[tokio::test]
    async fn never_restart_failure_retires_sandbox_and_releases_csi_protection() {
        for init in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let runtime = super::super::podcert_e2e::FakeRuntime::default();
            let agent = super::Agent::new(runtime, super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut status = agent.install_test_link();
            let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
            let mut pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "demo",
                    "finalizers": [crate::kube::controllers::csi::POD_PROTECTION]},
                "spec": {"restartPolicy": "Never", "containers": [{"name": "app", "image": "cached:test"}]},
            });
            let failed = if init {
                pod["spec"]["initContainers"] = json!([{"name": "init", "image": "cached:test"}]);
                "init"
            } else {
                "app"
            };
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
            let container_id = || {
                agent.runtime().containers.lock().unwrap().iter().find_map(|(id, spec)| {
                    (spec.labels.get(LABEL_CONTAINER).map(String::as_str) == Some(failed))
                        .then(|| id.clone())
                })
            };
            until("initial container start", || container_id().is_some()).await;
            let id = container_id().unwrap();
            agent.runtime().containers.lock().unwrap().remove(&id);
            tx.send(PodMsg::Died(id)).unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                let mut failed = false;
                while let Some(super::super::protocol::Frame::Control(msg)) = status.recv().await {
                    match msg {
                        Message::PodStatus { status, .. } => failed |= status["phase"] == "Failed",
                        Message::PodTerminated { csi_released: true, .. } => {
                            assert!(failed, "terminal status precedes CSI cleanup");
                            return;
                        }
                        _ => {}
                    }
                }
                panic!("missing terminal cleanup acknowledgement");
            }).await.unwrap();
            assert!(agent.runtime().stopped.lock().unwrap().iter().any(|id| id.starts_with("sb-k8s_POD_job_")));
            tx.send(PodMsg::Delete { force: false }).unwrap();
            worker.await.unwrap();
        }
    }

    #[tokio::test]
    async fn adopted_terminal_pod_stops_sandbox_without_dropping_logs() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        let labels = |role: &str, name: &str| {
            let mut labels = HashMap::from([(LABEL_POD_UID.to_string(), uid.to_string()), (LABEL_ROLE.to_string(), role.to_string())]);
            if !name.is_empty() {
                labels.insert(LABEL_CONTAINER.to_string(), name.to_string());
            }
            labels
        };
        runtime.listed.lock().unwrap().extend([
            super::super::runtime::RuntimeContainer { id: "sb-1".into(), state: RuntimeContainerState::Running, labels: labels("sandbox", "") },
            super::super::runtime::RuntimeContainer { id: "app-done".into(), state: RuntimeContainerState::Exited, labels: labels("container", "app") },
            super::super::runtime::RuntimeContainer { id: "app-live".into(), state: RuntimeContainerState::Running, labels: labels("container", "extra") },
        ]);
        let agent = super::Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{"name": "app", "image": "busybox"}, {"name": "extra", "image": "busybox"}],
            },
            "status": {
                "phase": "Succeeded",
                "containerStatuses": [{"name": "app", "state": {"terminated": {"exitCode": 0, "reason": "Completed"}}}],
            },
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        let mut released = false;
        for _ in 0..50 {
            if agent.runtime().stopped.lock().unwrap().iter().any(|id| id == "sb-1") {
                released = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(released, "adopted terminal sandbox was left running");
        let stopped = agent.runtime().stopped.lock().unwrap().clone();
        let removed = agent.runtime().removed.lock().unwrap().clone();
        assert!(stopped.iter().any(|id| id == "app-live"));
        assert!(!removed.iter().any(|id| id == "app-done" || id == "app-live" || id == "sb-1"));
        assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok("app-done"));
        assert_eq!(agent.container_id(uid, "extra", false).as_deref(), Ok("app-live"));
        assert_no_pod_status(&mut status);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn terminal_adoption_stops_workloads_before_sandboxes_and_retains_logs() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        let labels = |role: &str, name: &str, attempt: &str| {
            let mut labels = HashMap::from([
                (LABEL_POD_UID.to_string(), uid.to_string()),
                (LABEL_ROLE.to_string(), role.to_string()),
            ]);
            if !name.is_empty() {
                labels.insert(LABEL_CONTAINER.to_string(), name.to_string());
                labels.insert(LABEL_ATTEMPT.to_string(), attempt.to_string());
            }
            labels
        };
        runtime.cascade_sandbox_remove.store(true, std::sync::atomic::Ordering::Relaxed);
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer { id: "sb-live".into(), state: RuntimeContainerState::Running, labels: labels("sandbox", "", "") },
            super::super::runtime::RuntimeContainer {
                id: "sb-dead".into(),
                state: RuntimeContainerState::Exited,
                labels: labels("sandbox", "", ""),
            },
            super::super::runtime::RuntimeContainer {
                id: "app-old".into(),
                state: RuntimeContainerState::Exited,
                labels: labels("container", "app", "1"),
            },
            super::super::runtime::RuntimeContainer {
                id: "app-new".into(),
                state: RuntimeContainerState::Exited,
                labels: labels("container", "app", "3"),
            },
            super::super::runtime::RuntimeContainer {
                id: "extra-live".into(),
                state: RuntimeContainerState::Unknown,
                labels: labels("container", "extra", "0"),
            },
        ]);
        let agent = super::Agent::new(
            runtime,
            super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let mut status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{"name": "app", "image": "busybox"}, {"name": "extra", "image": "busybox"}],
            },
            "status": {"phase": "Failed"},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        until("the terminal sandboxes stop", || {
            let stopped = agent.runtime().stopped.lock().unwrap();
            stopped.iter().any(|id| id == "sb-live") && stopped.iter().any(|id| id == "sb-dead")
        }).await;
        let stopped = agent.runtime().stopped.lock().unwrap().clone();
        assert_eq!(stopped[0], "extra-live");
        let removed = agent.runtime().removed.lock().unwrap().clone();
        assert!(
            stopped.iter().any(|id| id == "sb-dead"),
            "stopping the sandbox frees its address"
        );
        assert!(
            !removed.iter().any(|id| id == "sb-dead"
                || id == "app-old"
                || id == "app-new"
                || id == "extra-live")
        );
        let listed = agent.runtime().listed.lock().unwrap().clone();
        assert!(
            listed
                .iter()
                .any(|container| container.id == "app-old" && container.state == RuntimeContainerState::Exited)
        );
        assert!(
            listed
                .iter()
                .any(|container| container.id == "app-new" && container.state == RuntimeContainerState::Exited)
        );
        assert_eq!(
            agent.container_id(uid, "app", false).as_deref(),
            Ok("app-new")
        );
        assert_eq!(
            agent.container_id(uid, "app", true).as_deref(),
            Ok("app-old")
        );
        assert_eq!(
            agent.container_id(uid, "extra", false).as_deref(),
            Ok("extra-live")
        );
        assert!(
            agent.container_id(uid, "extra", true).is_err(),
            "a single attempt has no previous id"
        );
        assert_no_pod_status(&mut status);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
        assert!(agent.runtime().listed.lock().unwrap().is_empty());
        let removal = agent.runtime().removed.lock().unwrap();
        assert!(removal.iter().take(3).all(|id| !id.starts_with("sb-")));
        assert!(removal.iter().any(|id| id == "sb-live"));
        assert!(removal.iter().any(|id| id == "sb-dead"));
    }

    #[tokio::test]
    async fn terminal_release_retries_unconfirmed_list_and_stop() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        let labels = |role: &str, name: &str| {
            let mut labels = HashMap::from([(LABEL_POD_UID.to_string(), uid.to_string()), (LABEL_ROLE.to_string(), role.to_string())]);
            if !name.is_empty() {
                labels.insert(LABEL_CONTAINER.to_string(), name.to_string());
            }
            labels
        };
        runtime.listed.lock().unwrap().extend([
            super::super::runtime::RuntimeContainer { id: "app-live".into(), state: RuntimeContainerState::Running, labels: labels("container", "extra") },
            super::super::runtime::RuntimeContainer { id: "sb-1".into(), state: RuntimeContainerState::Running, labels: labels("sandbox", "") },
            super::super::runtime::RuntimeContainer { id: "app-done".into(), state: RuntimeContainerState::Exited, labels: labels("container", "app") },
        ]);
        // Call 1 is adopt. Call 2 is the first release list.
        *runtime.fail_list_calls.lock().unwrap() = vec![2];
        *runtime.stop_errors.lock().unwrap() = 1;
        let agent = super::Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{"name": "app", "image": "busybox"}, {"name": "extra", "image": "busybox"}],
            },
            "status": {"phase": "Succeeded"},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        until("both live containers stop after the failed list and stop", || {
            let stopped = agent.runtime().stopped.lock().unwrap().clone();
            stopped.iter().any(|id| id == "sb-1") && stopped.iter().any(|id| id == "app-live")
        })
        .await;
        assert!(*agent.runtime().list_calls.lock().unwrap() >= 3, "a failed list must be retried");
        assert_eq!(*agent.runtime().stop_errors.lock().unwrap(), 0);
        let removed = agent.runtime().removed.lock().unwrap().clone();
        assert!(!removed.iter().any(|id| id == "app-done" || id == "app-live" || id == "sb-1"));
        assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok("app-done"));
        assert_no_pod_status(&mut status);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn terminal_release_retries_cleanup_when_the_sandbox_is_already_stopped() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        let labels = |role: &str, name: &str, attempt: &str| {
            let mut labels = HashMap::from([
                (LABEL_POD_UID.to_string(), uid.to_string()),
                (LABEL_ROLE.to_string(), role.to_string()),
            ]);
            if !name.is_empty() {
                labels.insert(LABEL_CONTAINER.to_string(), name.to_string());
                labels.insert(LABEL_ATTEMPT.to_string(), attempt.to_string());
            }
            labels
        };
        runtime.listed.lock().unwrap().extend([
            super::super::runtime::RuntimeContainer {
                id: "sb-dead".into(),
                state: RuntimeContainerState::Exited,
                labels: labels("sandbox", "", ""),
            },
            super::super::runtime::RuntimeContainer {
                id: "app-old".into(),
                state: RuntimeContainerState::Exited,
                labels: labels("container", "app", "1"),
            },
            super::super::runtime::RuntimeContainer {
                id: "app-new".into(),
                state: RuntimeContainerState::Exited,
                labels: labels("container", "app", "3"),
            },
        ]);
        // The sandbox is already down, and the first stop still fails.
        // That failure must be retried; the containers must stay.
        *runtime.stop_errors.lock().unwrap() = 1;
        let agent = super::Agent::new(
            runtime,
            super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let mut status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{"name": "app", "image": "busybox"}],
            },
            "status": {"phase": "Succeeded"},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        until("the failed sandbox stop is retried", || {
            agent
                .runtime()
                .stop_calls
                .lock()
                .unwrap()
                .iter()
                .filter(|id| id.as_str() == "sb-dead")
                .count()
                >= 2
                && agent
                    .runtime()
                    .stopped
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|id| id == "sb-dead")
        })
        .await;
        assert_eq!(*agent.runtime().stop_errors.lock().unwrap(), 0);
        let removed = agent.runtime().removed.lock().unwrap().clone();
        assert!(
            removed.is_empty(),
            "a failed cleanup must not fall back to RemovePodSandbox"
        );
        let listed = agent.runtime().listed.lock().unwrap().clone();
        assert!(listed.iter().any(|container| container.id == "app-old"));
        assert!(listed.iter().any(|container| container.id == "app-new"));
        assert_eq!(
            agent.container_id(uid, "app", false).as_deref(),
            Ok("app-new")
        );
        assert_eq!(
            agent.container_id(uid, "app", true).as_deref(),
            Ok("app-old")
        );
        assert_no_pod_status(&mut status);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    fn test_cdi_devices(root: &std::path::Path) -> Arc<cdi::Devices> {
        let spec_dir = root.join("cdi");
        std::fs::create_dir_all(&spec_dir).unwrap();
        std::fs::write(
            spec_dir.join("gpu.yaml"),
            "cdiVersion: 0.6.0\nkind: example.com/gpu\ndevices:\n  - name: gpu0\n    containerEdits:\n      env:\n        - GPU=0\n",
        )
        .unwrap();
        let reg = cdi::Registry::load(&[spec_dir]);
        Arc::new(cdi::Devices::new(&reg, root.join("cdi-allocations.json")))
    }

    #[tokio::test]
    async fn adoption_and_start_reconcile_exit_before_first_event() {
        use super::super::podcert_e2e::FakeRuntime;
        use super::super::protocol::Frame;

        for (adopt, retry, exit_code) in [(true, false, Some(7)), (false, false, None), (false, true, Some(0))] {
            let root = tempfile::tempdir().unwrap();
            let uid = "test-pod";
            let id = "c-k8s_app_job_demo_test-pod_0";
            let spec = json!({"name": "app", "image": "cached:test"});
            let runtime = FakeRuntime::default();
            if adopt {
                runtime.listed.lock().unwrap().extend([
                    RuntimeContainer {
                        id: "test-sandbox".into(),
                        state: RuntimeContainerState::Running,
                        labels: HashMap::from([
                            (LABEL_POD_UID.into(), uid.into()),
                            (LABEL_ROLE.into(), "sandbox".into()),
                        ]),
                    },
                    RuntimeContainer {
                        id: id.into(),
                        state: RuntimeContainerState::Running,
                        labels: HashMap::from([
                            (LABEL_POD_UID.into(), uid.into()),
                            (LABEL_CONTAINER.into(), "app".into()),
                            (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
                        ]),
                    },
                ]);
            }
            let exit = exit_code.map(|code| ContainerInfo {
                exit_code: Some(code),
                started_at: Some("2026-01-01T00:00:00Z".into()),
                finished_at: Some("2026-01-01T00:00:01Z".into()),
                ..Default::default()
            });
            let mut observations = std::collections::VecDeque::new();
            if retry {
                observations.push_back(Err(anyhow::anyhow!("runtime unavailable")));
                observations.push_back(Ok(Some(ContainerInfo { state: RuntimeContainerState::Unknown, ..Default::default() })));
            }
            observations.push_back(Ok(exit));
            runtime.inspect_results.lock().unwrap().insert(id.into(), observations);
            let agent = Agent::new(
                runtime,
                super::super::AgentConfig {
                    node_name: "worker".into(),
                    root_dir: root.path().to_path_buf(),
                    node: json!({"metadata": {"name": "worker"}}),
                    node_ip: "10.0.0.5".into(),
                    devices: Default::default(),
                    enable_csi: false,
                    enable_dra: false,
                    service_dataplane: Default::default(),
                },
            );
            let mut status = agent.install_test_link();
            let pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
                "spec": {"restartPolicy": "Never", "containers": [spec]},
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
            let terminal = tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(frame) = status.recv().await {
                    if let Frame::Control(Message::PodStatus { status, .. }) = frame
                        && matches!(s(&status, "/phase"), "Succeeded" | "Failed")
                    {
                        return status;
                    }
                }
                panic!("the worker stopped reporting status");
            }).await.unwrap_or_else(|error| panic!("expected exit with adopt={adopt}, retry={retry}: {error}"));
            let container_status = &terminal["containerStatuses"][0];
            assert_eq!(container_status["state"]["terminated"]["exitCode"], exit_code.unwrap_or(137));
            assert_eq!(container_status["restartCount"], 0);
            assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id));
            assert_eq!(agent.runtime().containers.lock().unwrap().contains_key(id), !adopt);
            tx.send(PodMsg::Delete { force: false }).unwrap();
            worker.await.unwrap();
        }
    }

    #[tokio::test]
    async fn pending_cri_starts_keep_the_same_id_through_adoption_and_timeout() {
        use super::super::podcert_e2e::FakeRuntime;
        use super::super::protocol::Frame;
        use RuntimeContainerState::{Created, Exited, Running, Unknown};

        for cold_state in [Some(Created), Some(Unknown), None] {
            let root = tempfile::tempdir().unwrap();
            let uid = "test-pod";
            let id = "c-k8s_app_job_demo_test-pod_0";
            let spec = json!({"name": "app", "image": "cached:test", "lifecycle": {"postStart": {"exec": {"command": ["hook"]}}}});
            let runtime = FakeRuntime::default();
            if let Some(state) = cold_state {
                runtime.listed.lock().unwrap().extend([
                    RuntimeContainer {
                        id: "test-sandbox".into(),
                        state: Running,
                        labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
                    },
                    RuntimeContainer {
                        id: id.into(),
                        state,
                        labels: HashMap::from([
                            (LABEL_POD_UID.into(), uid.into()),
                            (LABEL_CONTAINER.into(), "app".into()),
                            (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
                        ]),
                    },
                ]);
            } else {
                runtime.inspect_results.lock().unwrap().insert(id.into(), [
                    Ok(Some(ContainerInfo { state: Created, ..Default::default() })),
                ].into());
                runtime.start_results.lock().unwrap().push_back(Err(anyhow::anyhow!("StartContainer deadline expired")));
            }

            let agent = Agent::new(runtime, super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut frames = agent.install_test_link();
            let pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
                "spec": {"restartPolicy": "Never", "containers": [spec]},
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
            let container_id = format!("docker://{id}");
            let waiting = test_attempt_status(&mut frames, &container_id, "Pending").await;
            assert_eq!(waiting["state"], json!({"waiting": if cold_state.is_some() {
                json!({"reason": "ContainerCreating"})
            } else {
                json!({"reason": "RunContainerError", "message": "StartContainer deadline expired"})
            }}));
            assert_eq!(waiting["started"], false);
            assert_eq!(waiting["ready"], false);
            assert_eq!(waiting["restartCount"], 0);
            assert_eq!(agent.containers.lock().unwrap().get(id).map(String::as_str), Some(uid));
            assert!(agent.runtime().exec_calls.lock().unwrap().is_empty());

            if cold_state.is_some() {
                agent.runtime().listed.lock().unwrap()[1].state = Created;
                tx.send(PodMsg::Died(id.into())).unwrap();
                until("the resumed attempt dispatches postStart", || !agent.runtime().exec_calls.lock().unwrap().is_empty()).await;

                // Even a stale Created observation after the successful reply
                // must leave the start and hook confirmed for this ID.
                agent.runtime().listed.lock().unwrap()[1].state = Running;
                agent.runtime().inspect_results.lock().unwrap().insert(id.into(), [
                    Ok(Some(ContainerInfo { state: Created, ..Default::default() })),
                ].into());
                tx.send(PodMsg::Died(id.into())).unwrap();
                tx.send(PodMsg::Died(id.into())).unwrap();
                let running = test_attempt_status(&mut frames, &container_id, "Running").await;
                assert_eq!(running["state"], json!({"running": {"startedAt": "2026-01-01T00:00:00Z"}}));
                assert_eq!(running["restartCount"], 0);
                assert!(agent.runtime().create_calls.lock().unwrap().is_empty());
                assert!(agent.runtime().removed.lock().unwrap().is_empty());
                assert_eq!(*agent.runtime().exec_calls.lock().unwrap(), [(id.to_string(), vec!["hook".to_string()])]);
            } else {
                agent.runtime().inspect_results.lock().unwrap().insert(id.into(), [
                    Ok(Some(ContainerInfo {
                        state: Exited,
                        exit_code: Some(0),
                        started_at: Some("2026-01-01T00:00:00Z".into()),
                        finished_at: Some("2026-01-01T00:00:01Z".into()),
                        ..Default::default()
                    })),
                ].into());
                // There is no Running observation between the lost reply and the exit.
                let exited = test_attempt_status(&mut frames, &container_id, "Succeeded").await;
                assert_eq!(exited["state"]["terminated"]["exitCode"], 0);
                assert_eq!(exited["state"]["terminated"]["startedAt"], "2026-01-01T00:00:00Z");
                assert_eq!(exited["restartCount"], 0);
                assert_eq!(*agent.runtime().create_calls.lock().unwrap(), [id]);
                assert!(agent.runtime().exec_calls.lock().unwrap().is_empty());
            }
            assert_eq!(*agent.runtime().start_calls.lock().unwrap(), [id]);
            assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id));
            tx.send(PodMsg::Delete { force: false }).unwrap();
            worker.await.unwrap();
        }

        async fn test_attempt_status(frames: &mut mpsc::Receiver<Frame>, id: &str, phase: &str) -> Value {
            let status = wait_for_pod_status(frames, phase, |status| {
                s(status, "/phase") == phase && s(status, "/containerStatuses/0/containerID") == id
            }).await;
            status["containerStatuses"][0].clone()
        }
    }

    #[tokio::test]
    async fn pending_cri_starts_use_effective_service_env_after_complete_sync() {
        use super::super::{ServiceDataplane, service_link, service_welcome};
        use super::super::protocol::Frame;

        for (snapshots, overridden) in [(true, false), (false, false), (true, true), (false, true)] {
            let new_ip = if overridden { "10.43.1.3" } else { "10.43.2.3" };
            let root = tempfile::tempdir().unwrap();
            let runtime = FakeRuntime::default();
            runtime.split_start.store(true, std::sync::atomic::Ordering::Relaxed);
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "test".into(),
                root_dir: root.path().into(),
                node: json!({"metadata": {"name": "test"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: ServiceDataplane::External,
            });
            let mut outgoing = agent.install_test_link();
            let link = agent.link().unwrap();
            let (status_tx, mut frames) = mpsc::channel(32);
            let config_replies = tokio::spawn({
                let link = link.clone();
                async move {
                    while let Some(frame) = outgoing.recv().await {
                        if let Frame::Control(Message::Get { id, resource, namespace, name, .. }) = frame {
                            assert_eq!((resource.as_str(), namespace.as_str(), name.as_str()), ("configmaps", "app", "env"));
                            let reply = link.pending.lock().unwrap().remove(&id).unwrap();
                            let _ = reply.send(Some(json!({"data": {"DB_SERVICE_PORT_SQL": "9001"}})));
                        } else if status_tx.send(frame).await.is_err() {
                            break;
                        }
                    }
                }
            });
            let publish = |ip, more, renamed| {
                let agent = &agent;
                let link = &link;
                async move {
                    let mut service = service_link("db", ip);
                    if renamed {
                        service.service["spec"]["ports"][0]["name"] = json!("sql");
                    }
                    let msg = if snapshots {
                        Message::ServiceSnapshot { services: vec![service], more }
                    } else {
                        Message::ServiceUpdate {
                            namespace: service.namespace, name: service.name,
                            service: Some(service.service), endpoints: None,
                        }
                    };
                    agent.handle(link, msg).await;
                    if !snapshots && !more {
                        agent.handle(link, Message::SyncDone).await;
                    }
                }
            };
            let welcome = service_welcome(ServiceDataplane::External, snapshots, None);
            agent.handle(&link, welcome.clone()).await;
            publish("10.43.1.3", false, false).await;
            let mut pod = json!({
                "metadata": {"uid": "pod-1", "name": "job", "namespace": "app"},
                "spec": {"restartPolicy": "Always", "containers": [{"name": "app", "image": "cached:test"}]},
            });
            if overridden {
                pod["spec"]["containers"][0]["env"] = json!([{"name": "DB_SERVICE_PORT_HTTP", "value": "9000"}]);
                pod["spec"]["containers"][0]["envFrom"] = json!([{"configMapRef": {"name": "env"}}]);
            }
            agent.upsert(pod);
            let tx = agent.workers.lock().unwrap()["pod-1"].clone();
            wait_for_pod_status(&mut frames, "initial app to run", |status| status["phase"] == "Running").await;
            let runtime = agent.runtime();
            let first = runtime.start_calls.lock().unwrap()[0].clone();
            let gate = Arc::new(tokio::sync::Semaphore::new(0));
            *runtime.create_gate.lock().unwrap() = Some(gate.clone());
            runtime.listed.lock().unwrap()[0].state = RuntimeContainerState::Exited;
            runtime.inspect_results.lock().unwrap().insert(first.clone(), [Ok(Some(ContainerInfo {
                state: RuntimeContainerState::Exited, exit_code: Some(7), ..Default::default()
            }))].into());
            tx.send(PodMsg::Died(first.clone())).unwrap();
            until("the old Service env was captured by CreateContainer", || runtime.listed.lock().unwrap().len() == 2).await;
            let stale = runtime.create_calls.lock().unwrap()[1].clone();

            agent.handle(&link, welcome).await;
            publish(new_ip, true, overridden).await;
            *runtime.create_gate.lock().unwrap() = None;
            gate.add_permits(1);
            wait_for_pod_status(&mut frames, "the Created attempt to wait during sync", |status| {
                s(status, "/containerStatuses/0/containerID") == format!("docker://{stale}")
            }).await;
            assert_eq!(*runtime.start_calls.lock().unwrap(), std::slice::from_ref(&first));
            assert!(runtime.removed.lock().unwrap().is_empty());

            publish(new_ip, false, overridden).await;
            let status = wait_for_pod_status(&mut frames, "replacement app to run", |status| {
                status.pointer("/containerStatuses/0/state/running").is_some()
            }).await;
            let started = runtime.start_calls.lock().unwrap().clone();
            if overridden {
                assert_eq!(*runtime.create_calls.lock().unwrap(), [first.clone(), stale.clone()]);
                assert_eq!(started, [first.clone(), stale.clone()]);
                assert!(runtime.removed.lock().unwrap().is_empty());
                for key in ["DB_SERVICE_PORT_HTTP=9000", "DB_SERVICE_PORT_SQL=9001"] {
                    assert!(runtime.containers.lock().unwrap()[&stale].env.iter().any(|entry| entry == key));
                }
            } else {
                let replacement = runtime.create_calls.lock().unwrap()[2].clone();
                assert_eq!(started, [first.clone(), replacement.clone()]);
                assert_eq!(*runtime.removed.lock().unwrap(), [stale]);
                assert!(runtime.containers.lock().unwrap()[&replacement].env.contains(&"DB_SERVICE_HOST=10.43.2.3".into()));
            }
            assert_eq!(status["containerStatuses"][0]["restartCount"], 1);
            assert_eq!(status["containerStatuses"][0]["lastState"]["terminated"]["exitCode"], 7);
            assert_eq!(agent.container_id("pod-1", "app", true), Ok(first));
            tx.send(PodMsg::Delete { force: false }).unwrap();
            until("the worker to finish cleanup", || !agent.has_worker("pod-1")).await;
            config_replies.abort();
        }
    }

    #[tokio::test]
    async fn pending_cri_start_with_lost_reply_keeps_exit_after_service_sync() {
        use super::super::{ServiceDataplane, service_link, service_welcome};

        let root = tempfile::tempdir().unwrap();
        let runtime = FakeRuntime::default();
        runtime.split_start.store(true, std::sync::atomic::Ordering::Relaxed);
        runtime.start_results.lock().unwrap().push_back(Err(anyhow::anyhow!("StartContainer deadline expired")));
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "test".into(),
            root_dir: root.path().into(),
            node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: ServiceDataplane::External,
        });
        let mut frames = agent.install_test_link();
        let link = agent.link().unwrap();
        let welcome = service_welcome(ServiceDataplane::External, true, None);
        agent.handle(&link, welcome.clone()).await;
        agent.handle(&link, Message::ServiceSnapshot { services: vec![service_link("db", "10.43.1.3")], more: false }).await;
        let pod = json!({
            "metadata": {"uid": "pod-1", "name": "job", "namespace": "app"},
            "spec": {"restartPolicy": "Never", "containers": [{"name": "app", "image": "cached:test"}]},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        wait_for_pod_status(&mut frames, "ambiguous start reply", |status| {
            s(status, "/containerStatuses/0/state/waiting/reason") == "RunContainerError"
        }).await;
        let runtime = agent.runtime();
        let id = runtime.start_calls.lock().unwrap()[0].clone();
        agent.handle(&link, welcome).await;
        agent.handle(&link, Message::ServiceSnapshot { services: vec![service_link("db", "10.43.2.3")], more: false }).await;

        // A Created observation after a lost reply keeps the same ID,
        // even with a completed snapshot different from its env.
        runtime.start_results.lock().unwrap().push_back(Err(anyhow::anyhow!("StartContainer reply lost again")));
        tx.send(PodMsg::Died(id.clone())).unwrap();
        wait_for_pod_status(&mut frames, "retry of the original Created ID", |status| {
            s(status, "/containerStatuses/0/state/waiting/message") == "StartContainer reply lost again"
        }).await;
        runtime.listed.lock().unwrap()[0].state = RuntimeContainerState::Exited;
        runtime.inspect_results.lock().unwrap().insert(id.clone(), [Ok(Some(ContainerInfo {
            state: RuntimeContainerState::Exited, exit_code: Some(9), ..Default::default()
        }))].into());
        tx.send(PodMsg::Died(id.clone())).unwrap();
        let status = wait_for_pod_status(&mut frames, "Never pod to record its real exit", |status| status["phase"] == "Failed").await;
        assert_eq!(status["containerStatuses"][0]["state"]["terminated"]["exitCode"], 9);
        assert_eq!(status["containerStatuses"][0]["restartCount"], 0);
        assert_eq!(*runtime.create_calls.lock().unwrap(), std::slice::from_ref(&id));
        assert_eq!(*runtime.start_calls.lock().unwrap(), [id.clone(), id.clone()]);
        assert!(runtime.removed.lock().unwrap().is_empty());
        assert_eq!(agent.container_id("pod-1", "app", false), Ok(id));
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    fn lifecycle_agent(root: &Path) -> Arc<Agent<FakeRuntime>> {
        Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "test".into(), root_dir: root.into(), node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
            enable_dra: false, service_dataplane: Default::default(),
        })
    }

    fn lifecycle_pod() -> Value {
        json!({
            "metadata": {"uid": "pod-1", "name": "job", "namespace": "app"},
            "spec": {"restartPolicy": "Always", "containers": [{"name": "app", "image": "cached:test"}]},
        })
    }

    #[tokio::test]
    async fn csi_attachment_exhaustion_rechecks_after_wait_and_reports_before_cleanup() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name:"test".into(), root_dir:root.path().into(), node:json!({"metadata":{"name":"test"}}),
            node_ip:"10.0.0.1".into(), devices:Default::default(), enable_csi:true, enable_dra:false,
            service_dataplane:Default::default(),
        });
        let mut frames = agent.install_test_link();
        agent.pod_events.store(true, std::sync::atomic::Ordering::Relaxed);
        agent.csi.as_ref().unwrap().welcomed(true);
        let mut pod = lifecycle_pod();
        pod["metadata"]["finalizers"] = json!([crate::kube::controllers::csi::POD_PROTECTION]);
        pod["spec"]["nodeName"] = json!("test");
        pod["spec"]["volumes"] = json!([{"name":"data","persistentVolumeClaim":{"claimName":"data"}}]);
        pod["spec"]["containers"][0]["volumeMounts"] = json!([{"name":"data","mountPath":"/data"}]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut w = new_worker(agent.clone(), pod, tx);
        let link = agent.link().unwrap();
        for (elapsed, reply) in [(0, None), (124, Some(false)), (124, Some(true))] {
            if elapsed > 0 {
                w.volume_wait_started = Some(Instant::now() - Duration::from_secs(elapsed));
            }
            let respond = async {
                let mut data = vec![
                    ("persistentvolumeclaims", json!({"metadata":{"name":"data","uid":"uid","namespace":"app",
                        "annotations":{"pv.kubernetes.io/bind-completed":"yes"}},"spec":{"volumeName":"disk"},"status":{"phase":"Bound"}})),
                    ("persistentvolumes", json!({"metadata":{"name":"disk","uid":"pv"},"spec":{
                        "claimRef":{"namespace":"app","name":"data","uid":"uid"},"csi":{"driver":"test.csi","volumeHandle":"id"}}})),
                    ("csi-volume-context", json!({"error":"waiting for CSI volume attachment"})),
                ];
                if let Some(value) = reply {
                    data.push(("csi-attachment-exhausted", json!(value)));
                }
                for (expected, value) in data {
                    let Some(Frame::Control(Message::Get {id, resource, pod, ..})) = frames.recv().await else {
                        panic!("expected {expected}");
                    };
                    assert_eq!(resource, expected);
                    if expected == "csi-attachment-exhausted" {
                        assert_eq!(pod.unwrap().uid, "pod-1");
                    }
                    link.pending.lock().unwrap().remove(&id).unwrap().send(Some(value)).unwrap();
                }
            };
            tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(w.step(), respond) }).await?;
            if reply != Some(true) {
                assert_eq!(w.phase(), "Pending");
                assert!(w.volume_wait_started.is_some());
                assert!(frames.try_recv().is_err());
            }
        }
        assert!(w.sandbox.is_none() && w.volumes.is_none());
        assert_eq!(w.phase(), "Failed");
        tokio::time::timeout(Duration::from_secs(1), agent.csi.as_ref().unwrap().refresh_limits.notified()).await?;
        assert!(matches!(frames.try_recv(), Ok(Frame::Control(Message::PodEvent { reason, .. }))
            if reason == "VolumeAttachmentLimitExceeded"));
        let report = w.report().await;
        w.release_completed_resources(report.as_deref()).await;
        assert!(matches!(frames.try_recv(), Ok(Frame::Control(Message::PodStatus {status, ..}))
            if status["phase"] == "Failed" && status["reason"] == "VolumeAttachmentLimitExceeded"));
        assert!(matches!(frames.try_recv(), Ok(Frame::Control(Message::PodTerminated {csi_released:true,..}))));
        Ok(())
    }

    #[tokio::test]
    async fn csi_attachment_exhaustion_ignores_stale_session_and_deleting_pod() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name:"test".into(), root_dir:root.path().into(), node:json!({"metadata":{"name":"test"}}),
            node_ip:"10.0.0.1".into(), devices:Default::default(), enable_csi:true, enable_dra:false,
            service_dataplane:Default::default(),
        });
        let mut old = agent.install_test_link();
        let link = agent.link().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut w = new_worker(agent.clone(), lifecycle_pod(), tx);
        w.volume_wait_started = Some(Instant::now() - Duration::from_secs(124));
        let reconnect = async {
            let Some(Frame::Control(Message::Get {id, ..})) = old.recv().await else { panic!("missing probe") };
            let frames = agent.install_test_link();
            link.pending.lock().unwrap().remove(&id).unwrap().send(Some(json!(true))).unwrap();
            frames
        };
        let (exhausted, mut frames) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(w.attachment_exhausted(), reconnect)
        }).await?;
        assert!(!exhausted);
        w.pod["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        assert!(!w.attachment_exhausted().await);
        assert!(frames.try_recv().is_err());
        Ok(())
    }

    #[tokio::test]
    async fn claim_mode_mismatch_emits_failed_mount_before_sandbox_creation() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let mut frames = agent.install_test_link();
        agent.pod_events.store(true, std::sync::atomic::Ordering::Relaxed);
        for (mode, field) in [("Filesystem", "volumeDevices"), ("Block", "volumeMounts")] {
            let mut pod = lifecycle_pod();
            pod["spec"]["volumes"] = json!([{"name":"data","persistentVolumeClaim":{"claimName":"data"}}]);
            pod["spec"]["containers"][0][field] = json!([{"name":"data"}]);
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut worker = new_worker(agent.clone(), pod, tx);
            let respond = async {
                for (expected, spec) in [
                    ("persistentvolumeclaims", json!({"volumeName":"pv","volumeMode":mode})),
                    ("persistentvolumes", json!({"volumeMode":mode})),
                ] {
                    let Some(Frame::Control(Message::Get {id, resource, ..})) = frames.recv().await else {
                        panic!("expected volume lookup");
                    };
                    assert_eq!(resource, expected);
                    agent.link().unwrap().pending.lock().unwrap().remove(&id).unwrap()
                        .send(Some(json!({"spec":spec}))).unwrap();
                }
            };
            tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(worker.step(), respond) }).await?;
            let mismatch = format!("has volumeMode {mode}, but is specified in {field}");
            assert!(worker.blocked.as_ref().is_some_and(|(_, msg)| msg.contains(&mismatch)), "{:?}", worker.blocked);
            assert!(worker.sandbox.is_none() && worker.volumes.is_none());
            assert!(matches!(frames.try_recv(), Ok(Frame::Control(Message::PodEvent {
                reason, event_type, uid, message, ..
            })) if reason == "FailedMount" && event_type == "Warning"
                && uid == "pod-1" && message.contains(&mismatch)));
        }
        Ok(())
    }

    #[tokio::test]
    async fn missing_dra_driver_emits_preparation_warning_without_creating_a_claim_record() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "test".into(), root_dir: root.path().into(), node: json!({"metadata":{"name":"test"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
            enable_dra: true, service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        agent.pod_events.store(true, std::sync::atomic::Ordering::Relaxed);
        let dra = agent.dra.as_ref().unwrap();
        dra.welcomed(true);
        let mut pod = lifecycle_pod();
        pod["spec"]["resourceClaims"] = json!([{"name":"gpu","resourceClaimName":"card"}]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod, tx);
        let respond = async {
            let Some(Frame::Control(Message::Get {id, resource, ..})) = frames.recv().await else {
                panic!("expected claim context lookup");
            };
            assert_eq!(resource, "dra-claim-context");
            agent.link().unwrap().pending.lock().unwrap().remove(&id).unwrap().send(Some(json!({
                "claims":[{"alias":"gpu","name":"card","namespace":"app","uid":"card-1","drivers":["gpu.example.com"]}]
            }))).unwrap();
        };
        tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(worker.step(), respond) }).await?;
        assert!(worker.blocked.as_ref().is_some_and(|(_, msg)| msg.contains("not registered")), "{:?}", worker.blocked);
        assert!(!dra.has_claims("pod-1"));
        assert!(matches!(frames.try_recv(), Ok(Frame::Control(Message::PodEvent {
            reason, event_type, uid, message, ..
        })) if reason == "FailedPrepareDynamicResources" && event_type == "Warning"
            && uid == "pod-1" && !message.contains("gpu.example.com")));
        Ok(())
    }

    #[test]
    fn container_restart_policy_preserves_init_sidecar_and_ephemeral_lifecycles() {
        let init = Container::new(&json!({
            "restartPolicy": "Never",
            "restartPolicyRules": [{"action": "Restart", "exitCodes": {"operator": "NotIn"}}],
        }), true);
        assert!(init.should_restart("Never", 1));
        assert!(!init.should_restart("Always", 0));
        let sidecar = Container::new(&json!({"restartPolicy": "Always"}), true);
        assert!(sidecar.should_restart("Never", 0));
        let mut debug = Container::new(&json!({}), false);
        debug.ephemeral = true;
        assert!(!debug.should_restart("Always", 1));
    }

    #[tokio::test]
    async fn kubelet_termination_counter_tracks_confirmed_attempts_once() -> anyhow::Result<()> {
        use crate::kube::server::{Req, route};
        use http_body_util::BodyExt;

        let root = tempfile::tempdir()?;
        let (api, agent) = crate::kube::agent::podcert_e2e::connected_agent(root.path()).await;
        let mut pod = lifecycle_pod();
        pod["spec"]["initContainers"] = json!([{"name": "setup", "image": "x"}]);
        pod["spec"]["ephemeralContainers"] = json!([{"name": "debug", "image": "x"}]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod, tx);
        let observe = |id: &str, code, oom_killed| {
            agent.runtime().inspect_results.lock().unwrap().insert(id.to_string(), [Ok(Some(ContainerInfo {
                state: RuntimeContainerState::Exited, exit_code: Some(code), oom_killed, ..Default::default()
            }))].into());
        };
        for (id, code, oom_killed) in [("setup", 0, false), ("first", 139, false), ("retry", 139, false),
            ("debug", 137, true), ("stopped", 143, false)] {
            let c = match id {
                "setup" => &mut worker.init[0],
                "debug" => &mut worker.main[1],
                _ => &mut worker.main[0],
            };
            c.id = Some(id.into());
            c.attempts += 1;
            c.state = State::Running { started_at: now_str() };
            observe(id, code, oom_killed);
            worker.on_exit(id).await;
            worker.on_exit(id).await;
        }
        // A fresh inspection during adoption can see the same stopped attempt.
        worker.main[0].pending_start = Some(PendingStart::Adopted);
        observe("stopped", 143, false);
        worker.on_exit("stopped").await;
        // A new worker can recover the same attempt from stored Pod status.
        let mut stored = lifecycle_pod();
        stored["status"]["containerStatuses"] = json!([worker.container_status(&worker.main[0])]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), stored, tx);
        worker.main[0].id = Some("stopped".into());
        worker.main[0].pending_start = Some(PendingStart::Adopted);
        observe("stopped", 143, false);
        worker.on_exit("stopped").await;
        // Lost attempts have a fallback exit code in Pod status, not a runtime exit.
        worker.main[0].id = Some("lost".into());
        worker.main[0].state = State::Running { started_at: now_str() };
        worker.on_exit("lost").await;
        drop(worker);
        for _ in 0..2 {
            let req = Req::for_test(hyper::Method::GET, "", "", b"");
            let response = route(&api, "/api/v1/nodes/n1:10250/proxy/metrics", &req, None).await?;
            let body = response.into_body().collect().await?.to_bytes();
            let samples: Vec<_> = std::str::from_utf8(&body)?.lines()
                .filter(|line| line.starts_with("kubelet_terminated_containers_total{")).collect();
            assert_eq!(samples.len(), 4, "{samples:?}");
            for (kind, code, reason, count) in [
                ("container", 139, "Error", 2), ("container", 143, "Error", 1),
                ("init_container", 0, "Completed", 1), ("ephemeral_container", 137, "OOMKilled", 1),
            ] {
                let sample = format!(r#"kubelet_terminated_containers_total{{container_type="{kind}",exit_code="{code}",reason="{reason}"}} {count}"#);
                assert!(samples.contains(&sample.as_str()), "{samples:?}");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn container_restart_policy_drives_exit_backoff_and_phase() {
        let root = tempfile::tempdir().unwrap();
        let rule = |op| json!([{"action": "Restart", "exitCodes": {"operator": op, "values": [42]}}]);
        for (pod_policy, container_policy, rules, code, restart) in [
            ("Never", "Always", json!([]), 1, true),
            ("Always", "Never", json!([]), 1, false),
            ("Never", "Never", rule("In"), 42, true),
            ("Never", "Never", rule("In"), 1, false),
            ("Always", "Never", rule("NotIn"), 42, false),
            ("Never", "Never", rule("NotIn"), 1, true),
            ("Never", "OnFailure", rule("In"), 1, true),
            ("Always", "OnFailure", json!([]), 0, false),
            ("Always", "", json!([]), 1, true),
        ] {
            let mut pod = lifecycle_pod();
            pod["spec"]["restartPolicy"] = json!(pod_policy);
            if !container_policy.is_empty() {
                pod["spec"]["containers"][0]["restartPolicy"] = json!(container_policy);
                pod["spec"]["containers"][0]["restartPolicyRules"] = rules;
            }
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut w = new_worker(lifecycle_agent(root.path()), pod, tx);
            w.initialized = true;
            w.main[0].id = Some("app".into());
            w.main[0].pending_start = Some(PendingStart::Launched);
            w.main[0].attempts = 1;
            w.record_container_exit("app", Some(ContainerInfo { exit_code: Some(code), ..Default::default() })).await;
            assert_eq!(w.main[0].next_start.is_some(), restart, "{pod_policy}/{container_policy}, exit {code}");
            assert_eq!(w.phase(), if restart { "Running" } else if code == 0 { "Succeeded" } else { "Failed" });
        }
    }

    async fn running_attempt(w: &mut Worker<FakeRuntime>, name: &str, attempt: u32) -> String {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                w.step().await;
                let c = w.main.iter().chain(&w.init).find(|c| c.name == name).unwrap();
                assert!(w.failed.is_none(), "{:?}", w.failed);
                if c.running() && c.attempts == attempt {
                    return c.id.clone().unwrap();
                }
                tokio::task::yield_now().await;
            }
        }).await.unwrap_or_else(|_| panic!("waiting for {name} attempt {attempt}: {}", w.status()))
    }

    async fn finish_attempt(w: &mut Worker<FakeRuntime>, id: &str, code: i64) {
        let rt = w.agent.runtime();
        rt.listed.lock().unwrap().iter_mut().find(|c| c.id == id).unwrap().state = RuntimeContainerState::Exited;
        rt.inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(ContainerInfo {
            state: RuntimeContainerState::Exited, exit_code: Some(code), ..Default::default()
        }))].into());
        w.on_exit(id).await;
    }

    #[tokio::test]
    async fn restart_all_containers_preserves_sandbox_history_and_init_order() {
        for trigger in ["init", "sidecar", "app"] {
            let root = tempfile::tempdir().unwrap();
            let agent = lifecycle_agent(root.path());
            let _frames = agent.install_test_link();
            let rt = agent.runtime();
            rt.split_start.store(true, std::sync::atomic::Ordering::Relaxed);
            let container = |name: &str| json!({
                "name": name, "image":"cached:test",
                "restartPolicy": if name == "sidecar" { "Always" } else { "Never" },
                "restartPolicyRules": [{"action":"RestartAllContainers","exitCodes":{"operator":"In","values":[42]}}],
                "volumeMounts": [{"name":"work","mountPath":"/work"}]
            });
            let mut pod = lifecycle_pod();
            pod["spec"]["restartPolicy"] = json!("Never");
            pod["spec"]["initContainers"] = json!([container("sidecar"),container("init")]);
            pod["spec"]["containers"] = json!([container("app"),container("peer")]);
            pod["spec"]["volumes"] = json!([{"name":"work","emptyDir":{}}]);
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut w = new_worker(agent.clone(), pod, tx);
            let sidecar = running_attempt(&mut w, "sidecar", 1).await;
            let init = running_attempt(&mut w, "init", 1).await;
            if trigger != "init" {
                finish_attempt(&mut w, &init, 0).await;
                running_attempt(&mut w, "peer", 1).await;
            }
            let source = match trigger {
                "init" => init,
                "sidecar" => sidecar,
                _ => w.main[0].id.clone().unwrap(),
            };
            let volumes = rt.ensured.lock().unwrap().clone();
            assert!(!volumes.is_empty());
            finish_attempt(&mut w, &source, 42).await;
            *rt.stop_errors.lock().unwrap() = 1;
            w.step().await;
            assert!(w.status()["conditions"].as_array().unwrap().iter()
                .any(|c| c["type"] == "AllContainersRestarting" && c["status"] == "True"));
            assert_eq!(rt.create_calls.lock().unwrap().len(), if trigger == "init" { 2 } else { 4 });
            running_attempt(&mut w, "sidecar", 2).await;
            let second_init = running_attempt(&mut w, "init", 2).await;
            assert!(!w.main.iter().any(Container::running));
            finish_attempt(&mut w, &second_init, 0).await;
            let main_attempt = if trigger == "init" { 1 } else { 2 };
            running_attempt(&mut w, "peer", main_attempt).await;
            w.on_exit(&source).await;
            w.step().await;
            assert_eq!(w.phase(), "Running");
            let status = w.status();
            for c in status["initContainerStatuses"].as_array().unwrap().iter()
                .chain(status["containerStatuses"].as_array().unwrap())
            {
                let restarted = trigger != "init" || matches!(c["name"].as_str(), Some("sidecar" | "init"));
                assert_eq!(c["restartCount"], u32::from(restarted), "{c}");
                assert_eq!(c["lastState"]["terminated"].is_object(), restarted, "{c}");
                if c["name"] == trigger {
                    assert_eq!(c["lastState"]["terminated"]["exitCode"], 42);
                }
            }
            assert_eq!(*rt.ensured.lock().unwrap(), volumes);
            assert_eq!(rt.sandboxes.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn restart_all_containers_adoption_during_init_keeps_old_trigger_as_history() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let _frames = agent.install_test_link();
        let rt = agent.runtime();
        rt.split_start.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut pod = lifecycle_pod();
        pod["spec"]["restartPolicy"] = json!("Never");
        pod["spec"]["initContainers"] = json!([{"name":"init","image":"cached:test"}]);
        pod["spec"]["containers"][0]["restartPolicy"] = json!("Never");
        pod["spec"]["containers"][0]["restartPolicyRules"] = json!([
            {"action":"RestartAllContainers","exitCodes":{"operator":"In","values":[42]}}
        ]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut w = new_worker(agent.clone(), pod.clone(), tx.clone());
        let init = running_attempt(&mut w, "init", 1).await;
        finish_attempt(&mut w, &init, 0).await;
        let app = running_attempt(&mut w, "app", 1).await;
        finish_attempt(&mut w, &app, 42).await;
        let current = running_attempt(&mut w, "init", 2).await;
        rt.listed.lock().unwrap().push(RuntimeContainer {
            id: w.sandbox.as_ref().unwrap().id.clone(),
            labels: rt.sandboxes.lock().unwrap()[0].labels.clone(),
            state: RuntimeContainerState::Running,
        });
        rt.inspect_results.lock().unwrap().insert(app, [Ok(Some(ContainerInfo {
            state: RuntimeContainerState::Exited, exit_code: Some(42), ..Default::default()
        }))].into());
        drop(w);
        let mut adopted = new_worker(agent.clone(), pod, tx);
        adopted.adopt().await?;
        assert!(!adopted.initialized);
        assert_eq!(running_attempt(&mut adopted, "init", 2).await, current);
        finish_attempt(&mut adopted, &current, 0).await;
        running_attempt(&mut adopted, "app", 2).await;
        assert_eq!(adopted.status()["containerStatuses"][0]["lastState"]["terminated"]["exitCode"], 42);
        assert_eq!(rt.create_calls.lock().unwrap().len(), 4);
        Ok(())
    }

    #[tokio::test]
    async fn restart_all_containers_fast_exit_preserves_sibling_first_start() {
        let root = tempfile::tempdir().unwrap();
        let agent = lifecycle_agent(root.path());
        let _frames = agent.install_test_link();
        let mut pod = lifecycle_pod();
        pod["spec"]["restartPolicy"] = json!("Never");
        pod["spec"]["containers"][0]["restartPolicy"] = json!("Never");
        pod["spec"]["containers"][0]["restartPolicyRules"] = json!([
            {"action":"RestartAllContainers","exitCodes":{"operator":"In","values":[1]}}
        ]);
        pod["spec"]["containers"].as_array_mut().unwrap().push(json!({"name":"peer","image":"cached:test"}));
        agent.runtime().force_exited.store(true, std::sync::atomic::Ordering::Relaxed);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut w = new_worker(agent.clone(), pod, tx);
        w.step().await;
        tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.unwrap().unwrap();
        w.step().await;
        assert_eq!(w.main[0].exit_code(), Some(1));
        assert!(w.main[1].running());
        assert_eq!(w.main[1].attempts, 1);
    }

    #[tokio::test]
    async fn restart_all_containers_after_ordinary_retry_ignores_duplicate_exits() {
        let root = tempfile::tempdir().unwrap();
        let agent = lifecycle_agent(root.path());
        let _frames = agent.install_test_link();
        agent.runtime().split_start.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut pod = lifecycle_pod();
        pod["spec"]["containers"] = json!(["app","peer"].map(|name| json!({
            "name":name,"image":"cached:test","restartPolicy":"Always",
            "restartPolicyRules":[
                {"action":"Restart","exitCodes":{"operator":"In","values":[1]}},
                {"action":"RestartAllContainers","exitCodes":{"operator":"NotIn","values":[0]}}
            ]
        })));
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut w = new_worker(agent.clone(), pod, tx);
        running_attempt(&mut w, "peer", 1).await;
        let first = w.main[0].id.clone().unwrap();
        finish_attempt(&mut w, &first, 1).await;
        let second = running_attempt(&mut w, "app", 2).await;
        assert_eq!(w.main[1].attempts, 1);
        finish_attempt(&mut w, &second, 42).await;
        running_attempt(&mut w, "peer", 2).await;
        running_attempt(&mut w, "app", 3).await;
        w.on_exit(&second).await;
        w.step().await;
        assert_eq!(agent.runtime().create_calls.lock().unwrap().len(), 5);
        assert_eq!(w.status()["containerStatuses"][0]["lastState"]["terminated"]["exitCode"], 42);
    }

    #[tokio::test]
    async fn container_restart_policy_retries_in_the_same_never_pod_then_succeeds() {
        let root = tempfile::tempdir().unwrap();
        let agent = lifecycle_agent(root.path());
        let mut frames = agent.install_test_link();
        let mut pod = lifecycle_pod();
        pod["spec"]["restartPolicy"] = json!("Never");
        pod["spec"]["containers"][0]["restartPolicy"] = json!("OnFailure");
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        let exit = |code| {
            let id = agent.container_id("pod-1", "app", false).unwrap();
            agent.runtime().inspect_results.lock().unwrap().insert(id.clone(), [Ok(Some(ContainerInfo {
                state: RuntimeContainerState::Exited, exit_code: Some(code), ..Default::default()
            }))].into());
            tx.send(PodMsg::Died(id)).unwrap();
        };
        wait_for_pod_status(&mut frames, "initial attempt", |s| s["phase"] == "Running").await;
        exit(1);
        let retry = wait_for_pod_status(&mut frames, "second attempt", |s| {
            s["phase"] == "Failed" || s["containerStatuses"][0]["restartCount"] == 1
        }).await;
        assert_eq!(retry["phase"], "Running");
        assert_eq!(retry["containerStatuses"][0]["lastState"]["terminated"]["exitCode"], 1);
        exit(0);
        let done = wait_for_pod_status(&mut frames, "successful retry", |s| s["phase"] == "Succeeded").await;
        assert_eq!(done["containerStatuses"][0]["restartCount"], 1);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn file_key_ref_reads_prepared_empty_dir_at_each_container_start() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let _frames = agent.install_test_link();
        let mut pod = lifecycle_pod();
        pod["spec"]["volumes"] = json!([{"name":"config", "emptyDir":{}}]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod, tx);
        let mut spec = json!({"name":"app","env":[
            {"name":"VALUE","valueFrom":{"fileKeyRef":{"volumeName":"config","path":"config.env","key":"KEY"}}},
            {"name":"OPTION","valueFrom":{"fileKeyRef":{"volumeName":"config","path":"config.env","key":"NONE","optional":true}}},
            {"name":"COPY","value":"$(VALUE)"}
        ]});
        agent.runtime().volume_paths.lock().unwrap()
            .insert(volumes::empty_dir_volume("pod-1", "config"), root.path().to_owned());
        worker.volumes = Some(agent.prepare_volumes(&worker.pod, root.path(), &agent.config().node, false)
            .await.map_err(anyhow::Error::msg)?);
        for value in ["first", "second"] {
            std::fs::write(root.path().join("config.env"), format!("KEY='{value}'\n"))?;
            let (env, _) = worker.container_env(&spec, vec![]).await.map_err(anyhow::Error::msg)?;
            assert!(env.contains(&format!("VALUE={value}")) && env.contains(&format!("COPY={value}")), "{env:?}");
            assert!(!env.iter().any(|s| s.starts_with("OPTION=")));
        }
        spec["env"][1]["valueFrom"]["fileKeyRef"]["optional"] = json!(false);
        assert!(worker.container_env(&spec, vec![]).await.unwrap_err().contains("NONE"));
        Ok(())
    }

    #[tokio::test]
    async fn csi_republish_obeys_deadlines_and_stops_on_deletion() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(lifecycle_agent(root.path()), lifecycle_pod(), tx);
        let now = Instant::now();
        let volume = |republish_at| Prepared::Csi {
            path: root.path().into(), claim: None, read_only: false, republish_at,
        };
        worker.volumes = Some(HashMap::from([
            ("once".into(), volume(None)),
            ("later".into(), volume(Some(now + Duration::from_secs(60)))),
            ("due".into(), volume(Some(now))),
        ]));
        // No driver is available. Retain the live mount and retry only
        // the due publication without waiting for an unrelated Pod event.
        worker.wake_at = None;
        worker.refresh_projections().await;
        let retry = worker.wake_at.unwrap();
        assert!(retry >= now + Duration::from_secs(10));
        assert!(retry <= Instant::now() + Duration::from_secs(10));
        let volumes = worker.volumes.as_ref().unwrap();
        assert!(matches!(volumes["once"], Prepared::Csi { republish_at: None, .. }));
        assert!(matches!(volumes["due"], Prepared::Csi { republish_at: Some(t), .. } if t == retry));
        assert!(matches!(volumes["later"], Prepared::Csi { republish_at: Some(t), .. } if t == now + Duration::from_secs(60)));
        worker.pod["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        worker.wake_at = None;
        worker.refresh_projections().await;
        assert!(worker.wake_at.is_none());
        Ok(())
    }

    fn admission_agent(root: &Path) -> Arc<Agent<FakeRuntime>> {
        Agent::new(FakeRuntime::with_resize(), AgentConfig {
            node_name: "test".into(), root_dir: root.into(),
            node: json!({"metadata": {"name": "test"}, "status": {
                "nodeInfo": {"operatingSystem": "linux"}, "capacity": {"cpu": "2"}, "allocatable": {"cpu": "1500m"}
            }}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
            enable_dra: false, service_dataplane: Default::default(),
        })
    }

    #[tokio::test]
    async fn supplemental_groups_policy_node_feature_tracks_the_active_runtime() -> anyhow::Result<()> {
        use super::super::podcert_e2e::eventually;

        let root = tempfile::tempdir()?;
        let api = Arc::new(crate::kube::ApiState::open(None, "127.0.0.1:6443".into(), false)?);
        let feature = || api.get_object("", "nodes", "", "test")?
            .pointer("/status/features/supplementalGroupsPolicy")?.as_bool();
        for (agent, expected) in [(admission_agent(root.path()), true), (lifecycle_agent(root.path()), false)] {
            let task = tokio::spawn(super::super::run_local(api.clone(), agent, 6443));
            eventually("agent's supplemental group support", || feature().filter(|enabled| *enabled == expected)).await;
            task.abort();
            let _ = task.await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn supplemental_groups_policy_reports_only_the_current_attempts_initial_user() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = admission_agent(root.path());
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), lifecycle_pod(), tx);
        let user = json!({"uid": 1200, "gid": 1300, "supplementalGroups": [1300, 4300]});
        for (id, initial) in [("one", Some(&user)), ("two", None)] {
            let mut info = serde_json::to_value(ContainerInfo { state: RuntimeContainerState::Running, ..Default::default() })?;
            info["initial_user"] = json!(initial);
            agent.runtime().inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(serde_json::from_value(info)?))].into());
            worker.main[0].id = Some(id.into());
            worker.main[0].pending_start = Some(PendingStart::Adopted);
            worker.reconcile_pending_start(false, 0, StartPreparation::Observe).await;
            let status = worker.container_status(&worker.main[0]);
            assert_eq!(status.pointer("/user/linux"), initial);
        }
        Ok(())
    }

    #[tokio::test]
    async fn supplemental_groups_policy_strict_requires_runtime_support() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        for policy in ["Merge", "Strict"] {
            let mut pod = lifecycle_pod();
            pod["spec"]["securityContext"] = json!({"supplementalGroupsPolicy": policy});
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut worker = new_worker(agent.clone(), pod, tx);
            worker.adopt().await?;
            assert_eq!(worker.failed.as_ref().map(|(reason, _)| reason.as_str()),
                (policy == "Strict").then_some("SupplementalGroupsPolicyNotSupported"));
        }
        Ok(())
    }

    #[test]
    fn sandbox_sysctls_require_kernel_support_and_validate_the_whole_list() {
        let mut pod = json!({"spec": {"securityContext": {"sysctls": [
            {"name": "kernel/shm_rmid_forced", "value": "1"}, {"name": "net.ipv4.tcp_syncookies", "value": "42"}
        ]}}});
        assert_eq!(sandbox_sysctls(&pod, "").unwrap()[0], ("kernel.shm_rmid_forced".into(), "1".into()));
        for (key, old, minimum) in [
            ("ip_local_reserved_ports", "3.15.12", "3.16.0"),
            ("tcp_keepalive_intvl", "4.4", "4.5-rc1"),
            ("tcp_fin_timeout", "4.5", "4.6.0"),
            ("tcp_notsent_lowat", "4.5", "4.6"),
            ("tcp_slow_start_after_idle", "4.14.31", "4.15.0"),
            ("tcp_rmem", "4.9", "4.15"),
        ] {
            pod["spec"]["securityContext"]["sysctls"][1]["name"] = json!(format!("net/ipv4/{key}"));
            for release in ["", "unknown", old] {
                assert!(sandbox_sysctls(&pod, release).is_err(), "{key} on {release}");
            }
            for release in [minimum, "6.17.5-300.fc43.x86_64"] {
                assert_eq!(sandbox_sysctls(&pod, release).unwrap()[1], (format!("net.ipv4.{key}"), "42".into()));
            }
        }
        for key in ["kernel.msgmax", "net.ipv4/tcp_syncookies", "net/ipv4.tcp_syncookies"] {
            pod["spec"]["securityContext"]["sysctls"][1]["name"] = json!(key);
            assert!(sandbox_sysctls(&pod, "6.17").is_err());
        }
    }

    #[tokio::test]
    async fn node_admission_rejects_forbidden_sysctls_before_sandbox_creation() {
        for (key, host_ipc, host_network, accepted) in [
            ("kernel.msgmax", false, false, false),
            ("kernel/msgmax", false, false, false),
            ("kernel.shm_rmid_forced", true, false, false),
            ("net/ipv4/tcp_syncookies", false, true, false),
            ("net/ipv4/tcp_syncookies", true, false, true),
            ("kernel/shm_rmid_forced", false, true, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let agent = admission_agent(root.path());
            let mut frames = agent.install_test_link();
            let mut pod = lifecycle_pod();
            pod["spec"]["hostIPC"] = json!(host_ipc);
            pod["spec"]["hostNetwork"] = json!(host_network);
            pod["spec"]["securityContext"] = json!({"sysctls": [{"name": key, "value": "1"}]});
            agent.upsert(pod);
            let status = wait_for_pod_status(&mut frames, "sysctl admission", |s| s["phase"] != "Pending").await;
            if accepted {
                assert_eq!(status["phase"], "Running", "{key}");
                assert_eq!(agent.runtime().sandboxes.lock().unwrap()[0].sysctls, [(key.replace('/', "."), "1".into())]);
            } else {
                assert_eq!(status["phase"], "Failed", "{key}");
                assert_eq!(status["reason"], "SysctlForbidden");
                assert!(agent.runtime().sandboxes.lock().unwrap().is_empty());
                assert!(agent.runtime().create_calls.lock().unwrap().is_empty());
            }
            agent.tell("pod-1", PodMsg::Delete { force: false });
            until("worker cleanup", || !agent.has_worker("pod-1")).await;
        }
    }

    #[tokio::test]
    async fn node_admission_rejects_a_preassigned_pod_for_another_os() {
        for os in ["linux", "windows"] {
            let root = tempfile::tempdir().unwrap();
            let agent = admission_agent(root.path());
            let mut frames = agent.install_test_link();
            let mut pod = lifecycle_pod();
            pod["spec"]["nodeName"] = json!("test");
            pod["spec"]["os"] = json!({"name": os});
            agent.upsert(pod);
            let status = wait_for_pod_status(&mut frames, "OS admission", |s| s["phase"] != "Pending").await;
            if os == "linux" {
                assert_eq!(status["phase"], "Running");
            } else {
                assert_eq!(status["phase"], "Failed");
                assert_eq!(status["reason"], "PodOSNotSupported");
                assert!(agent.runtime().sandboxes.lock().unwrap().is_empty());
                assert!(agent.runtime().create_calls.lock().unwrap().is_empty());
            }
            agent.tell("pod-1", PodMsg::Delete { force: false });
            until("worker cleanup", || !agent.has_worker("pod-1")).await;
        }
    }

    #[tokio::test]
    async fn node_admission_rejects_impossible_cpu_after_binding_and_preserves_status() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = admission_agent(root.path());
        let api = Arc::new(crate::kube::ApiState::open(None, "127.0.0.1:6443".into(), false)?);
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "app"}, "spec": {"automountServiceAccountToken": false, "containers": [{
                "name": "app", "image": "cached:test", "resources": {"requests": {"cpu": "1000000000000"}}
            }]}
        }))?;
        assert_eq!(pod["status"]["qosClass"], "Burstable");
        // Bind before the node registers, so the worker must enforce its own limit.
        api.bind_scheduled_pod(pod, "test")?;
        tokio::spawn(super::super::run_local(api.clone(), agent.clone(), 6443));
        let current = super::super::podcert_e2e::eventually("CPU admission", || {
            api.get_object("", "pods", "default", "app").filter(|pod| pod["status"]["phase"] != "Pending")
        }).await;
        let status = &current["status"];
        assert_eq!(status["phase"], "Failed");
        assert_eq!(status["reason"], "OutOfcpu");
        assert_eq!(current["metadata"]["generation"], 1);
        assert_eq!(status["observedGeneration"], 1);
        assert_eq!(status["qosClass"], "Burstable");
        assert!(agent.runtime().sandboxes.lock().unwrap().is_empty());
        assert!(agent.runtime().create_calls.lock().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn node_admission_checks_effective_cpu_against_allocatable_only_on_initial_assignment() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = admission_agent(root.path());
        let mut pod = lifecycle_pod();
        pod["spec"]["containers"][0]["resources"] = json!({"requests": {"cpu": "1"}});
        pod["spec"]["initContainers"] = json!([{"name": "init", "image": "cached:test", "resources": {"requests": {"cpu": "1400m"}}}]);
        for (overhead, phase, rejected) in [("100m", "Pending", false), ("101m", "Pending", true), ("101m", "Running", false)] {
            pod["spec"]["overhead"] = json!({"cpu": overhead});
            pod["status"]["phase"] = json!(phase);
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut worker = new_worker(agent.clone(), pod.clone(), tx);
            worker.adopt().await?;
            assert_eq!(worker.failed.is_some(), rejected, "{overhead} {phase}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn node_admission_leaves_pending_resize_and_deletion_to_the_worker() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = admission_agent(root.path());
        let mut pod = lifecycle_pod();
        pod["spec"]["containers"][0]["resources"] = json!({"requests": {"cpu": "2"}});
        pod["status"] = json!({"phase": "Pending", "containerStatuses": [{"name": "app", "allocatedResources": {"cpu": "1"}}]});
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut resizing = new_worker(agent.clone(), pod.clone(), tx.clone());
        resizing.adopt().await?;
        assert!(resizing.resize_requested);
        assert!(resizing.failed.is_none());

        pod["status"] = json!({"phase": "Pending"});
        pod["metadata"]["deletionTimestamp"] = json!(now_str());
        let mut deleting = new_worker(agent, pod, tx);
        deleting.adopt().await?;
        assert!(deleting.failed.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn container_storage_limit_evicts_the_pod_without_node_pressure() {
        let root = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(root.path());
        let mut frames = agent.install_test_link();
        let mut pod = lifecycle_pod();
        pod["spec"]["containers"][0]["resources"] = json!({"limits":{"ephemeral-storage":"5Mi"}});
        pod["spec"]["containers"].as_array_mut().unwrap().push(json!({"name":"other","image":"cached:test"}));
        agent.upsert(pod);
        wait_for_pod_status(&mut frames, "both containers", |s| {
            s["containerStatuses"].as_array().is_some_and(|list| list.len() == 2 && list.iter().all(|c| c["ready"] == true))
        }).await;
        let app = agent.container_id("pod-1", "app", false).unwrap();
        let sample = |bytes| super::super::pressure::check_container_storage(&agent, |id| {
            assert_eq!(id, app, "do not scan unlimited siblings");
            bytes
        });
        agent.tell("pod-1", PodMsg::StorageLimit { id: "old-attempt".into(), used: 12345, limit: 100 });
        sample(5 << 20);
        sample(10 << 20);
        let failed = wait_for_pod_status(&mut frames, "storage eviction", |s| s["phase"] == "Failed").await;
        assert_eq!(failed["reason"], "Evicted");
        let message = failed["message"].as_str().unwrap();
        assert!(message.contains("app") && message.contains("ephemeral-storage") && message.contains("10485760"), "{message}");
        until("evicted containers removed", || agent.runtime().listed.lock().unwrap().iter()
            .all(|c| c.labels.get(LABEL_POD_UID).is_none_or(|uid| uid != "pod-1") || is_sandbox(c))).await;
        agent.tell("pod-1", PodMsg::Delete { force: true });
        until("evicted worker cleanup", || !agent.has_worker("pod-1")).await;
    }

    #[tokio::test]
    async fn graceful_deletion_reports_confirmed_exit_before_cleanup_notice() {
        for (code, phase) in [(Some(0), "Succeeded"), (Some(143), "Failed"), (None, "")] {
            let root = tempfile::tempdir().unwrap();
            let agent = lifecycle_agent(root.path());
            let mut frames = agent.install_test_link();
            let mut pod = lifecycle_pod();
            pod["metadata"]["finalizers"] = json!(["example.com/hold"]);
            agent.upsert(pod.clone());
            wait_for_pod_status(&mut frames, "initial start", |s| s["phase"] == "Running").await;
            let id = agent.container_id("pod-1", "app", false).unwrap();
            let finished = "2026-01-01T00:00:50Z";
            let info = ContainerInfo {
                state: if code.is_some() { RuntimeContainerState::Exited } else { RuntimeContainerState::Running },
                exit_code: code,
                finished_at: code.map(|_| finished.to_string()),
                ..Default::default()
            };
            agent.runtime().inspect_results.lock().unwrap().insert(id.clone(), [Ok(Some(info))].into());
            pod["metadata"]["deletionTimestamp"] = json!(now_str());
            pod["metadata"]["deletionGracePeriodSeconds"] = json!(30);
            agent.upsert(pod);

            let mut last = Value::Null;
            tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(frame) = frames.recv().await {
                    match frame {
                        Frame::Control(Message::PodStatus { status, .. }) => last = status,
                        Frame::Control(Message::PodTerminated { .. }) => return,
                        _ => {}
                    }
                }
                panic!("missing cleanup notice");
            }).await.unwrap();
            let app = &last["containerStatuses"][0];
            if let Some(code) = code {
                assert_eq!(last["phase"], phase, "{last}");
                assert_eq!(app["ready"], false);
                assert_eq!(app["restartCount"], 0);
                assert_eq!(app["state"]["terminated"]["exitCode"], code);
                assert_eq!(app["state"]["terminated"]["finishedAt"], finished);
                assert_eq!(app["state"]["terminated"]["containerID"], app["containerID"]);
            } else {
                assert!(app["state"]["terminated"].is_null(), "{last}");
            }
        }
    }

    #[tokio::test]
    async fn graceful_deletion_keeps_readiness_but_stops_restart_probes() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let mut frames = agent.install_test_link();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut pod = lifecycle_pod();
        let app = &mut pod["spec"]["containers"][0];
        app["readinessProbe"] = json!({
            "tcpSocket": {"host": "127.0.0.1", "port": port}, "periodSeconds": 1, "failureThreshold": 1
        });
        app["startupProbe"] = json!({"exec": {"command": ["startup"]}, "periodSeconds": 1});
        app["livenessProbe"] = json!({"exec": {"command": ["live"]}, "periodSeconds": 1});
        // Keep both processes running until the test shortens the grace period.
        app["lifecycle"] = json!({"preStop": {"sleep": {"seconds": 60}}});
        pod["spec"]["containers"].as_array_mut().unwrap().push(json!({
            "name": "healthy", "image": "cached:test", "lifecycle": {"preStop": {"sleep": {"seconds": 60}}}
        }));
        agent.upsert(pod.clone());
        wait_for_pod_status(&mut frames, "initial readiness", |status| status["containerStatuses"][0]["ready"] == true).await;
        until("liveness to start", || agent.runtime().exec_calls.lock().unwrap().iter().any(|(_, command)| command == &["live"])).await;
        let calls = agent.runtime().exec_calls.lock().unwrap().clone();
        pod["metadata"]["deletionTimestamp"] = json!(now_str());
        agent.upsert(pod);
        // Drain the initial connection and observe a real check during grace
        // before the application stops listening.
        tokio::time::timeout(Duration::from_secs(3), listener.accept()).await??;
        tokio::time::timeout(Duration::from_secs(3), listener.accept()).await??;
        drop(listener);
        let status = wait_for_pod_status(&mut frames, "readiness loss during grace", |status| {
            status["containerStatuses"][0]["ready"] == false
        }).await;
        assert_eq!(status["phase"], "Running");
        assert_eq!(status["containerStatuses"][0]["restartCount"], 0);
        assert_eq!(status["containerStatuses"][1]["ready"], true);
        for condition in ["ContainersReady", "Ready"] {
            assert!(status["conditions"].as_array().unwrap().iter().any(|c| c["type"] == condition && c["status"] == "False"));
        }
        assert_eq!(*agent.runtime().exec_calls.lock().unwrap(), calls);
        assert!(agent.runtime().stops.lock().unwrap().is_empty());
        agent.tell("pod-1", PodMsg::Delete { force: true });
        until("forced cleanup", || !agent.has_worker("pod-1")).await;
        Ok(())
    }

    #[tokio::test]
    async fn graceful_deletion_stops_readiness_as_each_container_exits() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let mut frames = agent.install_test_link();
        let mut pod = lifecycle_pod();
        pod["spec"]["containers"][0]["readinessProbe"] = json!({"exec": {"command": ["short"]}, "periodSeconds": 1});
        pod["spec"]["containers"].as_array_mut().unwrap().push(json!({
            "name": "long", "image": "cached:test", "lifecycle": {"preStop": {"sleep": {"seconds": 60}}},
            "readinessProbe": {"exec": {"command": ["long"]}, "periodSeconds": 1, "failureThreshold": 1}
        }));
        agent.upsert(pod.clone());
        wait_for_pod_status(&mut frames, "both containers ready", |status| {
            status["containerStatuses"][0]["ready"] == true && status["containerStatuses"][1]["ready"] == true
        }).await;
        pod["metadata"]["deletionTimestamp"] = json!(now_str());
        agent.upsert(pod);
        let status = wait_for_pod_status(&mut frames, "short container to stop", |status| {
            status["containerStatuses"][0]["ready"] == false
        }).await;
        assert_eq!(status["containerStatuses"][1]["ready"], true);
        agent.runtime().exec_calls.lock().unwrap().clear();
        until("two more checks on the long container", || agent.runtime().exec_calls.lock().unwrap().len() >= 2).await;
        assert!(agent.runtime().exec_calls.lock().unwrap().iter().all(|(_, command)| command == &["long"]));
        // A failure just ahead of a force delete must not stall cleanup on
        // either a warning event or a status update if the hub cannot keep up.
        agent.pod_events.store(true, std::sync::atomic::Ordering::Relaxed);
        let link = agent.link().unwrap();
        let _full = link.tx.try_reserve_many(link.tx.capacity()).unwrap();
        agent.tell("pod-1", PodMsg::Probe(ProbeResult {
            container: "long".into(), container_id: agent.container_id("pod-1", "long", false).unwrap(),
            kind: ProbeKind::Readiness, outcome: probe::Outcome::Failure,
        }));
        agent.tell("pod-1", PodMsg::Delete { force: true });
        until("forced cleanup", || !agent.has_worker("pod-1")).await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slow_retired_removal_does_not_block_pod_updates() -> anyhow::Result<()> {
        use std::sync::atomic::Ordering;
        use RuntimeContainerState::{Exited, Running};

        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let _frames = agent.install_test_link();
        let mut pod = lifecycle_pod();
        let runtime = agent.runtime();
        let uid = "pod-1";
        let labels = HashMap::from([(LABEL_POD_UID.into(), uid.into())]);
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer { id: "sandbox".into(), state: Running, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into()),
            ]) },
            RuntimeContainer { id: "old-1".into(), state: Exited, labels: labels.clone() },
            RuntimeContainer { id: "old-2".into(), state: Exited, labels },
        ]);

        // Hold the fake runtime inside remove(), after it counts the call.
        let (locked, ready) = oneshot::channel();
        let (release, gate) = oneshot::channel();
        let rt = runtime.clone();
        let holder = tokio::task::spawn_blocking(move || {
            let _guard = rt.remove_errors.lock().unwrap();
            locked.send(()).unwrap();
            let _ = gate.blocking_recv();
        });
        ready.await?;
        agent.upsert(pod.clone());
        until("a retired removal to start", || runtime.remove_attempts.load(Ordering::Relaxed) > 0).await;
        pod["metadata"]["labels"] = json!({"updated": "yes"});
        agent.upsert(pod);
        tokio::time::timeout(Duration::from_secs(2), until("updated Pod view", || {
            agent.views.lock().unwrap().get(uid).is_some_and(|v| v.labels.contains_key("updated"))
        })).await?;
        assert_eq!(runtime.remove_attempts.load(Ordering::Relaxed), 1);
        release.send(()).unwrap();
        holder.await?;
        until("both old containers to be removed", || runtime.removed.lock().unwrap().len() == 2).await;
        agent.tell(uid, PodMsg::Delete { force: true });
        until("worker teardown", || !agent.has_worker(uid)).await;
        Ok(())
    }

    #[tokio::test]
    async fn teardown_after_restart_collects_only_the_deleting_pods_empty_dir() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let mut runtime = FakeRuntime::default();
        runtime.cri = true;
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "test".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
            enable_dra: false, service_dataplane: Default::default(),
        });
        let uid = "12345678-original";
        let mut pod = lifecycle_pod();
        pod["metadata"]["uid"] = json!(uid);
        pod["metadata"]["deletionTimestamp"] = json!(now_str());
        pod["spec"]["volumes"] = json!([
            {"name":"probe", "emptyDir":{}},
            {"name":"data", "persistentVolumeClaim":{"claimName":"data"}}
        ]);
        let other = [volumes::pv_volume_name("data"), volumes::empty_dir_volume("87654321-other", "probe")];
        let rt = agent.runtime();
        rt.volumes.lock().unwrap().extend(other.clone());
        rt.volumes.lock().unwrap().push(volumes::empty_dir_volume(uid, "probe"));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod, tx);
        assert!(worker.volumes.is_none());
        tokio::time::timeout(Duration::from_secs(2), worker.teardown(false, false, &mut rx)).await?;
        assert_eq!(*rt.volumes.lock().unwrap(), other);
        assert_eq!(*rt.volume_queries.lock().unwrap(), [format!("{LABEL_POD_UID}={uid}")]);
        assert!(rt.ensured.lock().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn teardown_retries_rejected_sandbox_missing_from_inventory() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), lifecycle_pod(), tx);
        // Removal already succeeded, but the policy rollback was incomplete.
        worker.rejected_sandbox = Some("rejected".into());
        assert!(agent.runtime().list().await?.is_empty());
        tokio::time::timeout(Duration::from_secs(2), worker.teardown(true, true, &mut rx)).await?;
        assert!(worker.rejected_sandbox.is_none());
        assert_eq!(*agent.runtime().removed.lock().unwrap(), ["rejected"]);
        Ok(())
    }

    #[tokio::test]
    async fn lost_sandbox_waits_for_confirmed_exit_after_successful_stop() -> anyhow::Result<()> {
        use RuntimeContainerState::{Exited, Running};

        let root = tempfile::tempdir()?;
        let agent = lifecycle_agent(root.path());
        let _frames = agent.install_test_link();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), lifecycle_pod(), tx);
        worker.main[0].id = Some("old".into());
        worker.main[0].state = State::Running { started_at: now_str() };
        let runtime = agent.runtime();
        runtime.inspect_results.lock().unwrap().insert("old".into(), [
            Ok(Some(ContainerInfo { state: Running, ..Default::default() })),
            Err(anyhow::anyhow!("transient inspection failure")),
            Ok(Some(ContainerInfo { state: Exited, exit_code: Some(1), ..Default::default() })),
        ].into());
        for _ in 0..2 {
            worker.step().await;
            assert!(worker.main[0].running());
            assert!(runtime.sandboxes.lock().unwrap().is_empty());
            assert!(worker.wake_at.take().is_some());
        }
        worker.step().await;
        assert_eq!(runtime.sandboxes.lock().unwrap().len(), 1);
        assert_eq!(*runtime.stopped.lock().unwrap(), ["old", "old", "old"]);
        Ok(())
    }

    #[tokio::test]
    async fn lost_sandbox_retries_workload_stop_before_replacement() {
        use RuntimeContainerState::{Exited, Running};
        let root = tempfile::tempdir().unwrap();
        let runtime = FakeRuntime::default();
        let spec = json!({"name": "app", "image": "cached:test"});
        let uid = "pod-1";
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer { id: "sandbox".into(), state: Running, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into()),
            ]) },
            RuntimeContainer { id: "old".into(), state: Running, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()), (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
            ]) },
        ]);
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "test".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
            enable_dra: false, service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        agent.upsert(json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "app"},
            "spec": {"restartPolicy": "Always", "containers": [spec]},
        }));
        wait_for_pod_status(&mut frames, "old workload", |status| status["phase"] == "Running").await;
        let runtime = agent.runtime();
        *runtime.stop_errors.lock().unwrap() = 1;
        runtime.listed.lock().unwrap()[0].state = Exited;
        agent.tell(uid, PodMsg::Died("sandbox".into()));
        until("first failed stop", || *runtime.stop_errors.lock().unwrap() == 0).await;
        assert!(runtime.sandboxes.lock().unwrap().is_empty());
        until("replacement workload", || !runtime.started.lock().unwrap().is_empty()).await;
        assert_eq!(*runtime.stop_calls.lock().unwrap(), ["old", "old"]);
        assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok("old"));
        agent.tell(uid, PodMsg::Delete { force: true });
        until("worker teardown", || !agent.has_worker(uid)).await;
    }

    #[tokio::test]
    async fn retries_retired_attempts_without_disturbing_current_or_previous_logs() -> anyhow::Result<()> {
        use RuntimeContainerState::{Exited, Running};

        let root = tempfile::tempdir()?;
        let runtime = FakeRuntime::default();
        let spec = json!({"name": "app", "image": "cached:test"});
        let uid = "pod-1";
        let attempt = |id: &str, number: u32, state| RuntimeContainer {
            id: id.into(), state, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()),
                (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_ATTEMPT.into(), number.to_string()),
                (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
            ]),
        };
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer { id: "sandbox".into(), state: Running, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into()),
            ]) },
            attempt("retired", 0, Exited),
            attempt("previous", 1, Exited),
            attempt("current", 2, Running),
        ]);
        *runtime.remove_errors.lock().unwrap() = 2;
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "test".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
            enable_dra: false, service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        agent.upsert(json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "app"},
            "spec": {"restartPolicy": "Always", "containers": [spec]},
        }));
        wait_for_pod_status(&mut frames, "adopted attempt", |status| status["phase"] == "Running").await;
        let runtime = agent.runtime();
        assert!(runtime.removed.lock().unwrap().is_empty());
        // Rotate again while the failed adoption cleanup is still pending.
        runtime.listed.lock().unwrap()[3].state = Exited;
        agent.tell(uid, PodMsg::Died("current".into()));
        until("both initial removals", || *runtime.remove_errors.lock().unwrap() == 0).await;
        until("retry of both old attempts", || runtime.removed.lock().unwrap().len() >= 2).await;
        let mut removed = runtime.removed.lock().unwrap().clone();
        removed.sort();
        assert_eq!(removed, ["previous", "retired"]);
        assert_eq!(runtime.remove_attempts.load(std::sync::atomic::Ordering::Relaxed), 4);
        assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok("current"));
        let id = agent.container_id(uid, "app", false).unwrap();
        assert!(runtime.containers.lock().unwrap().contains_key(&id));
        agent.tell(uid, PodMsg::Delete { force: true });
        until("worker teardown", || !agent.has_worker(uid)).await;
        Ok(())
    }

    #[tokio::test]
    async fn cold_cri_adoption_preserves_exited_attempt_and_previous_logs() {
        use RuntimeContainerState::{Created, Exited, Running};

        for (latest_state, sandbox_state) in [(Exited, Running), (Exited, Exited), (Created, Running)] {
            let uid = "pod-1";
            let latest = "latest";
            let older = "previous";
            let root = tempfile::tempdir().unwrap();
            let spec = json!({"name": "app", "image": "cached:test"});
            let runtime = FakeRuntime::default();
            runtime.split_start.store(true, std::sync::atomic::Ordering::Relaxed);
            let labels = |attempt: &str| HashMap::from([
                (LABEL_POD_UID.into(), uid.into()),
                (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_ATTEMPT.into(), attempt.into()),
                (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
            ]);
            // An old agent sent Start and lost the reply before this worker adopted the pod.
            runtime.listed.lock().unwrap().extend([
                RuntimeContainer { id: "sandbox".into(), state: sandbox_state, labels: HashMap::from([
                    (LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into()),
                ]) },
                RuntimeContainer { id: older.into(), state: Exited, labels: labels("9") },
                RuntimeContainer { id: latest.into(), state: Created, labels: labels("10") },
            ]);
            if latest_state == Exited {
                runtime.start_results.lock().unwrap().push_back(Err(anyhow::anyhow!("StartContainer reply lost")));
                assert!(runtime.start_created(latest).await.is_err());
                runtime.listed.lock().unwrap()[2].state = Exited;
            }
            let exit = |code| Ok(Some(ContainerInfo { state: Exited, exit_code: Some(code), ..Default::default() }));
            runtime.inspect_results.lock().unwrap().insert(older.into(), [exit(7)].into());
            if latest_state == Exited {
                runtime.inspect_results.lock().unwrap().insert(latest.into(), [exit(9)].into());
            }
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "test".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "test"}}),
                node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut frames = agent.install_test_link();
            let pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "app"},
                "spec": {"restartPolicy": "Never", "containers": [spec]},
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
            let runtime = agent.runtime();
            if latest_state == Created {
                let status = wait_for_pod_status(&mut frames, "the adopted Created attempt to start", |status| {
                    status.pointer("/containerStatuses/0/state/running").is_some()
                }).await;
                assert_eq!(status["containerStatuses"][0]["lastState"]["terminated"]["exitCode"], 7);
                assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok(older));
                runtime.listed.lock().unwrap()[2].state = Exited;
                runtime.inspect_results.lock().unwrap().insert(latest.into(), [exit(9)].into());
                tx.send(PodMsg::Died(latest.into())).unwrap();
            }
            let status = wait_for_pod_status(&mut frames, "the Never pod to retain the exit", |status| status["phase"] == "Failed").await;
            assert_eq!(status["containerStatuses"][0]["state"]["terminated"]["exitCode"], 9);
            assert_eq!(status["containerStatuses"][0]["restartCount"], 10);
            assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(latest));
            assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok(older));
            assert_eq!(*runtime.start_calls.lock().unwrap(), [latest]);
            assert!(runtime.create_calls.lock().unwrap().is_empty());
            assert!(runtime.removed.lock().unwrap().is_empty());
            tx.send(PodMsg::Delete { force: false }).unwrap();
            worker.await.unwrap();
        }
    }

    #[tokio::test]
    async fn cold_stopped_sandbox_recovers_never_exits_with_created_siblings() -> anyhow::Result<()> {
        use std::sync::atomic::Ordering;
        use RuntimeContainerState::{Created, Exited};

        let root = tempfile::tempdir()?;
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let devices = test_cdi_devices(root.path());
        devices.allocate(uid, "example.com/gpu", 1)?;
        let runtime = FakeRuntime::default();
        runtime.split_start.store(true, Ordering::Relaxed);
        runtime.cascade_sandbox_remove.store(true, Ordering::Relaxed);
        runtime.removal_blocked.store(true, Ordering::Relaxed);
        let spec = |name| json!({"name": name, "image": "cached:test"});
        runtime.listed.lock().unwrap().push(RuntimeContainer {
            id: "sandbox".into(), state: Exited,
            labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
        });
        for (id, name, attempt, state) in [
            ("app-2", "app", "2", Exited),
            ("app-1", "app", "1", Exited),
            ("app-3", "app", "3", Created),
            ("done-0", "done", "0", Exited),
            ("queued-0", "queued", "0", Created),
        ] {
            runtime.listed.lock().unwrap().push(RuntimeContainer {
                id: id.into(), state,
                labels: HashMap::from([
                    (LABEL_POD_UID.into(), uid.into()),
                    (LABEL_CONTAINER.into(), name.into()),
                    (LABEL_ATTEMPT.into(), attempt.into()),
                    (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec(name))),
                ]),
            });
        }
        for (id, exit_code) in [("app-1", 3), ("app-2", 7), ("done-0", 0)] {
            runtime.inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(ContainerInfo {
                state: Exited, exit_code: Some(exit_code), image_id: "recorded-image".into(), ..Default::default()
            }))].into());
        }
        let agent = Agent::new(runtime, AgentConfig {
            node_name: "worker".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.1".into(), devices: devices.clone(), enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "default"},
            "spec": {"restartPolicy": "Never", "containers": [spec("app"), spec("done"), spec("queued")]},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        let status = wait_for_pod_status(&mut frames, "the confirmed exits to reach Failed", |status| status["phase"] == "Failed").await;
        assert_eq!(status["containerStatuses"][0]["state"]["terminated"]["exitCode"], 7);
        assert_eq!(status["containerStatuses"][0]["imageID"], "recorded-image");
        assert_eq!(status["containerStatuses"][0]["restartCount"], 2);
        assert_eq!(status["containerStatuses"][1]["state"]["terminated"]["exitCode"], 0);
        assert!(status["containerStatuses"][2]["state"]["waiting"].is_object());
        let runtime = agent.runtime();
        until("Created removal to fail", || runtime.remove_attempts.load(Ordering::Relaxed) > 0).await;
        assert!(devices.holds(uid));
        assert!(!runtime.stopped.lock().unwrap().iter().any(|id| id == "sandbox"));

        runtime.removal_blocked.store(false, Ordering::Relaxed);
        tx.send(PodMsg::Wake)?;
        until("sandbox cleanup to release devices", || !devices.holds(uid)).await;
        assert!(runtime.start_calls.lock().unwrap().is_empty());
        assert!(runtime.create_calls.lock().unwrap().is_empty());
        assert_eq!(*runtime.removed.lock().unwrap(), ["app-3", "queued-0"]);
        assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok("app-2"));
        assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok("app-1"));
        assert_eq!(agent.container_id(uid, "done", false).as_deref(), Ok("done-0"));

        tx.send(PodMsg::Delete { force: false })?;
        worker.await?;
        Ok(())
    }

    #[tokio::test]
    async fn adopted_legacy_cri_subpaths_use_current_pvc_root_after_rebind() -> anyhow::Result<()> {
        use crate::kube::{ApiState, controllers::util, store::ObjectKey};
        use std::sync::atomic::Ordering;
        use RuntimeContainerState::{Created, Exited, Running};

        // The old root shares a string prefix with the new root. Cover both
        // literal and expanded subpaths, and keep a previously issued start
        // fenced until its real exit arrives.
        for (rebind, notify, same_root, start_issued) in [
            (false, false, true, false),
            (false, false, false, false),
            (true, false, false, false),
            (true, true, false, false),
            (true, true, false, true),
        ] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let root = tempfile::tempdir()?;
            let uid = "test-pod";
            let id = "adopted-app";
            let old_pv = "disk-old";
            let new_pv = "disk";
            let claim_key = ObjectKey::new("", "persistentvolumeclaims", "default", "data");
            let mut claim = api.store().create(claim_key.clone(), json!({
                "metadata": {"name": "data", "namespace": "default", "uid": "claim-uid",
                    "annotations": {"pv.kubernetes.io/bind-completed": "yes"}},
                "spec": {"volumeName": if rebind { old_pv } else { new_pv }, "storageClassName": "",
                    "resources": {"requests": {"storage": "1Gi"}}},
                "status": {"phase": "Bound"},
            })).unwrap();
            let mut runtime = FakeRuntime::default();
            runtime.cri = true;
            runtime.split_start.store(true, Ordering::Relaxed);
            let recorded_pv = if same_root { new_pv } else { old_pv };
            for pv in [old_pv, new_pv] {
                let path = root.path().join(pv);
                let dir = if pv == recorded_pv { path.join("nested/work") } else { path.clone() };
                std::fs::create_dir_all(dir)?;
                runtime.volume_paths.lock().unwrap().insert(volumes::pv_volume_name(pv), path.canonicalize()?);
                let volume = api.create_object("", "persistentvolumes", None, json!({
                    "metadata": {"name": pv},
                    "spec": {"local": {"path": format!("/var/lib/litek8s/volumes/{pv}")},
                        "claimRef": {"namespace": "default", "name": "data", "uid": util::uid(&claim)},
                        "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                            {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]}
                        ]}]}}}
                }))?;
                util::write_status(&api, "", "persistentvolumes", &volume, json!({"phase": "Bound"}))?;
            }
            let mount = if notify {
                json!({"name": "data", "mountPath": "/data", "subPathExpr": "$(DIR)"})
            } else {
                json!({"name": "data", "mountPath": "/data", "subPath": "nested/work"})
            };
            let spec = json!({"name": "app", "image": "cached:test", "volumeMounts": [mount], "env": [{"name": "DIR", "value": "nested/work"}]});
            let service_env = [
                ("KUBERNETES_SERVICE_HOST", "kubernetes.default.svc"),
                ("KUBERNETES_SERVICE_PORT", "6443"),
                ("KUBERNETES_SERVICE_PORT_HTTPS", "6443"),
                ("KUBERNETES_PORT", "tcp://kubernetes.default.svc:6443"),
                ("KUBERNETES_PORT_6443_TCP", "tcp://kubernetes.default.svc:6443"),
                ("KUBERNETES_PORT_6443_TCP_PROTO", "tcp"),
                ("KUBERNETES_PORT_6443_TCP_PORT", "6443"),
                ("KUBERNETES_PORT_6443_TCP_ADDR", "kubernetes.default.svc"),
            ].map(|(name, value)| (name.to_string(), value.to_string()));
            runtime.listed.lock().unwrap().extend([
                RuntimeContainer {
                    id: "sandbox".into(), state: Running,
                    labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
                },
                RuntimeContainer {
                    id: id.into(), state: Created,
                    labels: HashMap::from([
                        (LABEL_POD_UID.into(), uid.into()),
                        (LABEL_CONTAINER.into(), "app".into()),
                        (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
                        (LABEL_SERVICE_ENV_HASH.into(), service_env_hash(&service_env)),
                    ]),
                },
            ]);
            let source = root.path().join(recorded_pv).join("nested/work").canonicalize()?;
            runtime.containers.lock().unwrap().insert(id.into(), ContainerSpec {
                mounts: vec![MountSpec {
                    source: MountSource::Bind(source.to_string_lossy().into_owned()),
                    target: "/data".into(), read_only: false, propagation: Propagation::Private,
                }],
                ..Default::default()
            });
            if rebind {
                runtime.state_unknown.store(true, Ordering::Relaxed);
            }
            if start_issued {
                runtime.start_calls.lock().unwrap().push(id.into());
            }
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "worker".into(), root_dir: root.path().into(),
                node: json!({"metadata": {"name": "worker", "labels": {"kubernetes.io/hostname": "worker"}}}), node_ip: "10.0.0.1".into(),
                devices: Default::default(), enable_csi: false, enable_dra: false, service_dataplane: Default::default(),
            });
            let pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "default"},
                "spec": {"nodeName": "worker", "restartPolicy": "Never", "containers": [spec],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]},
            });
            api.store().create(crate::kube::store::ObjectKey::new("", "pods", "default", "job"), pod.clone()).unwrap();
            agent.upsert(pod);
            let tx = agent.workers.lock().unwrap()[uid].clone();
            let session = tokio::spawn(super::super::run_local(api.clone(), agent.clone(), 6443));
            let runtime = agent.runtime();
            if rebind {
                let old_volume = volumes::pv_volume_name(old_pv);
                until("the old PVC to be prepared", || runtime.ensured.lock().unwrap().contains(&old_volume)).await;
                claim["spec"]["volumeName"] = json!(new_pv);
                // Model an administrative rebind that bypasses PVC immutability.
                api.store().update(claim_key, claim, None).unwrap();
                runtime.state_unknown.store(false, Ordering::Relaxed);
                if notify {
                    tx.send(PodMsg::ObjectChanged {
                        resource: "persistentvolumeclaims".into(), namespace: "default".into(), name: "data".into(),
                    })?;
                }
            }
            if start_issued {
                let new_volume = volumes::pv_volume_name(new_pv);
                until("the valid new backing to replace the cached one", || runtime.ensured.lock().unwrap().contains(&new_volume)).await;
                runtime.listed.lock().unwrap()[1].state = Exited;
                tx.send(PodMsg::Died(id.into()))?;
                until("the ambiguous attempt to exit", || agent.views.lock().unwrap().get(uid).is_some_and(|v| v.terminal)).await;
                assert_eq!(*runtime.start_calls.lock().unwrap(), [id]);
                assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id));
                assert!(runtime.removed.lock().unwrap().is_empty());
                assert!(runtime.create_calls.lock().unwrap().is_empty());
            } else {
                until("a validated attempt to start", || !runtime.start_calls.lock().unwrap().is_empty()).await;
                let started = runtime.start_calls.lock().unwrap()[0].clone();
                assert_eq!(
                    *runtime.prepared_volume_roots.lock().unwrap(),
                    [("sandbox".into(), volumes::pv_volume_name(new_pv))],
                );
                if same_root {
                    assert_eq!(started, id);
                    assert!(runtime.removed.lock().unwrap().is_empty());
                    assert!(runtime.create_calls.lock().unwrap().is_empty());
                } else {
                    assert_ne!(started, id);
                    assert_eq!(*runtime.removed.lock().unwrap(), [id]);
                    assert_eq!(*runtime.create_calls.lock().unwrap(), std::slice::from_ref(&started));
                    assert!(runtime.containers.lock().unwrap()[&started].mounts.iter().any(|mount| {
                        mount.target == "/data" && matches!(&mount.source, MountSource::Volume { name, subpath }
                            if name == &volumes::pv_volume_name(new_pv) && subpath.as_deref() == Some("nested/work"))
                    }));
                }
            }
            tx.send(PodMsg::Delete { force: false })?;
            until("the worker to finish cleanup", || !agent.has_worker(uid)).await;
            if rebind {
                assert!(runtime.volumes.lock().unwrap().contains(&volumes::pv_volume_name(old_pv)));
            }
            session.abort();
        }
        Ok(())
    }

    #[tokio::test]
    async fn adopted_cri_created_waits_for_pv_affinity_and_observes_exit() -> anyhow::Result<()> {
        use crate::kube::{ApiState, controllers::util};

        for (old_source, start_issued, exited_while_blocked) in [
            ("/volume-b", false, false),
            ("/volume-b", false, true),
            ("/volume-a", false, false),
            ("/volume-a", true, false),
        ] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let root = tempfile::tempdir()?;
            let uid = "test-pod";
            let id = "adopted-app";
            let spec = json!({"name": "app", "image": "cached:test", "volumeMounts": [{"name": "data", "mountPath": "/data"}]});
            let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
                "metadata": {"name": "data", "annotations": {"pv.kubernetes.io/bind-completed": "yes"}},
                "spec": {"volumeName": "disk", "storageClassName": "", "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }))?;
            util::write_status(&api, "", "persistentvolumeclaims", &claim, json!({"phase": "Bound"}))?;
            api.create_object("", "persistentvolumes", None, json!({"metadata": {"name": "disk"}, "spec": {
                "hostPath": {"path": "/volume-b"}, "claimRef": {"namespace": "default", "name": "data", "uid": util::uid(&claim)},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [
                    {"matchExpressions": [{"key": "zone", "operator": "In", "values": ["west"]}]}
                ]}}
            }}))?;
            let runtime = FakeRuntime::default();
            runtime.split_start.store(true, std::sync::atomic::Ordering::Relaxed);
            runtime.listed.lock().unwrap().extend([
                RuntimeContainer {
                    id: "test-sandbox".into(),
                    state: RuntimeContainerState::Running,
                    labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
                },
                RuntimeContainer {
                    id: id.into(),
                    state: RuntimeContainerState::Created,
                    labels: HashMap::from([
                        (LABEL_POD_UID.into(), uid.into()),
                        (LABEL_CONTAINER.into(), "app".into()),
                        (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&spec)),
                    ]),
                },
            ]);
            let runtime_spec = ContainerSpec {
                mounts: vec![MountSpec {
                    source: MountSource::Bind(old_source.into()),
                    target: "/data".into(),
                    read_only: false,
                    propagation: Propagation::Private,
                }],
                ..Default::default()
            };
            runtime.containers.lock().unwrap().insert(id.into(), runtime_spec);
            if old_source == "/volume-a" {
                // This runtime record predates the PVC source hash. Its
                // ContainerStatus still reports the original configured mount.
                runtime.listed.lock().unwrap()[1].labels.insert(LABEL_SERVICE_ENV_HASH.into(), service_env_hash(&[]));
            }
            if start_issued {
                runtime.start_calls.lock().unwrap().push(id.into());
            }
            let agent = Agent::new(runtime, AgentConfig {
                node_name: "worker".into(), root_dir: root.path().into(),
                node: json!({"metadata": {"name": "worker"}}), node_ip: "10.0.0.1".into(),
                devices: Default::default(), enable_csi: false, enable_dra: false, service_dataplane: Default::default(),
            });
            let pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "default"},
                "spec": {"nodeName": "worker", "restartPolicy": "Never", "containers": [spec],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]},
            });
            api.store().create(crate::kube::store::ObjectKey::new("", "pods", "default", "job"), pod.clone()).unwrap();
            agent.upsert(pod);
            let tx = agent.workers.lock().unwrap()[uid].clone();
            let session = tokio::spawn(super::super::run_local(api.clone(), agent.clone(), 6443));
            until("agent to connect", || agent.link().is_some()).await;
            until("old attempt adopted", || agent.container_id(uid, "app", false).as_deref() == Ok(id)).await;

            // Cover the timer path, not just initial adoption. Mount setup
            // fails until the current Node matches the bound PV's affinity.
            tokio::time::sleep(Duration::from_millis(1200)).await;
            assert_eq!(agent.runtime().start_calls.lock().unwrap().len(), usize::from(start_issued));
            if exited_while_blocked {
                agent.runtime().listed.lock().unwrap()[1].state = RuntimeContainerState::Exited;
                tx.send(PodMsg::Died(id.into())).unwrap();
                until("genuine exit recorded while mounts are blocked", || {
                    agent.views.lock().unwrap().get(uid).is_some_and(|view| view.terminal)
                }).await;
                assert!(agent.runtime().start_calls.lock().unwrap().is_empty());
                assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id));
            } else {
                let mut node = api.get_object("", "nodes", "", "worker").unwrap();
                node["metadata"]["labels"]["zone"] = json!("west");
                api.update_object("", "nodes", node)?;
                tx.send(PodMsg::Wake).unwrap();
                let runtime = agent.runtime();
                if start_issued {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    assert_eq!(*runtime.start_calls.lock().unwrap(), [id]);
                    assert!(runtime.removed.lock().unwrap().is_empty());
                    runtime.listed.lock().unwrap()[1].state = RuntimeContainerState::Exited;
                    tx.send(PodMsg::Died(id.into())).unwrap();
                    until("the ambiguous attempt's exit is retained", || {
                        agent.views.lock().unwrap().get(uid).is_some_and(|view| view.terminal)
                    }).await;
                    assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id));
                } else {
                    until("an attempt starts after mount validation", || {
                        !runtime.start_calls.lock().unwrap().is_empty()
                    }).await;
                    let started = runtime.start_calls.lock().unwrap()[0].clone();
                    if old_source == "/volume-a" {
                        assert_ne!(started, id);
                        assert_eq!(*runtime.removed.lock().unwrap(), [id]);
                        assert!(runtime.containers.lock().unwrap()[&started].mounts.iter().any(|mount| {
                            mount.target == "/data" && matches!(&mount.source, MountSource::HostPath { path, .. } if path == "/volume-b")
                        }));
                    } else {
                        assert_eq!(started, id);
                    }
                }
            }
            assert_eq!(agent.runtime().create_calls.lock().unwrap().len(), usize::from(old_source == "/volume-a" && !start_issued));
            tx.send(PodMsg::Delete { force: false }).unwrap();
            until("the worker to finish cleanup", || !agent.has_worker(uid)).await;
            session.abort();
        }
        Ok(())
    }

    #[tokio::test]
    async fn image_update_resolves_pending_cri_start_without_starting_old_image() {
        use super::super::podcert_e2e::FakeRuntime;
        use RuntimeContainerState::{Created, Exited};

        let id = "c-k8s_app_job_demo_test-pod_0";
        let replacement = "c-k8s_app_job_demo_test-pod_1";
        for exited_before_update in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let uid = "test-pod";
            let created = || ContainerInfo { state: Created, ..Default::default() };
            let runtime = FakeRuntime::default();
            runtime.inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(created()))].into());
            runtime.start_results.lock().unwrap().push_back(Err(anyhow::anyhow!("StartContainer deadline expired")));
            let agent = Agent::new(runtime, super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut frames = agent.install_test_link();
            let mut pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
                "spec": {"restartPolicy": "Never", "containers": [{"name": "app", "image": "cached:test"}]},
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
            wait_for_pod_status(&mut frames, "the old attempt to wait", |status| {
                s(status, "/containerStatuses/0/state/waiting/reason") == "RunContainerError"
            }).await;

            let runtime = agent.runtime();
            let labels = runtime.containers.lock().unwrap()[id].labels.clone();
            runtime.listed.lock().unwrap().push(RuntimeContainer {
                id: id.into(),
                state: if exited_before_update { Exited } else { Created },
                labels,
            });
            let unavailable = || Err(anyhow::anyhow!("ContainerStatus unavailable"));
            runtime.inspect_results.lock().unwrap().insert(id.into(), if exited_before_update {
                [Ok(Some(ContainerInfo {
                    state: Exited,
                    exit_code: Some(7),
                    started_at: Some("2026-01-01T00:00:00Z".into()),
                    ..Default::default()
                }))].into()
            } else {
                *runtime.stop_errors.lock().unwrap() = 1;
                *runtime.remove_errors.lock().unwrap() = usize::MAX;
                [unavailable(), Ok(Some(created())), unavailable()].into()
            });
            pod["spec"]["containers"][0]["image"] = json!("updated:test");
            tx.send(PodMsg::Update(pod.clone())).unwrap();
            tx.send(PodMsg::Died(id.into())).unwrap();

            if exited_before_update {
                let status = wait_for_pod_status(&mut frames, "the real exit to reach Failed", |status| {
                    status["phase"] == "Failed"
                }).await;
                assert_eq!(status["containerStatuses"][0]["state"]["terminated"]["exitCode"], 7);
                assert_eq!(*runtime.create_calls.lock().unwrap(), [id]);
                assert_eq!(*runtime.start_calls.lock().unwrap(), [id]);
                assert!(runtime.removed.lock().unwrap().is_empty());
            } else {
                tx.send(PodMsg::Died(id.into())).unwrap();
                tx.send(PodMsg::Died(id.into())).unwrap();
                until("StopContainer to succeed while removal still fails", || {
                    runtime.stopped.lock().unwrap().iter().any(|stopped| stopped == id)
                }).await;
                assert_eq!(runtime.listed.lock().unwrap()[0].state, Created);
                assert_eq!(agent.containers.lock().unwrap().get(id).map(String::as_str), Some(uid));
                assert_eq!(*runtime.start_calls.lock().unwrap(), [id]);
                assert_eq!(*runtime.create_calls.lock().unwrap(), [id]);

                // A second image update keeps the ID fenced and selects the latest image.
                pod["spec"]["containers"][0]["image"] = json!("latest:test");
                tx.send(PodMsg::Update(pod)).unwrap();
                wait_for_pod_status(&mut frames, "the latest pending image", |status| {
                    s(status, "/containerStatuses/0/image") == "latest:test"
                }).await;
                runtime.inspect_results.lock().unwrap().insert(replacement.into(), [Ok(Some(created()))].into());
                *runtime.remove_errors.lock().unwrap() = 0;
                tx.send(PodMsg::Died(id.into())).unwrap();
                let status = wait_for_pod_status(&mut frames, "the replacement to run", |status| {
                    status["phase"] == "Running"
                }).await;
                assert_eq!(status["containerStatuses"][0]["lastState"], json!({}));
                assert_eq!(*runtime.create_calls.lock().unwrap(), [id, replacement]);
                assert_eq!(*runtime.start_calls.lock().unwrap(), [id, replacement]);
                assert_eq!(runtime.containers.lock().unwrap()[replacement].image, "latest:test");
                assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(replacement));
                assert!(!agent.containers.lock().unwrap().contains_key(id));
                assert_eq!(*runtime.removed.lock().unwrap(), [id]);
            }
            tx.send(PodMsg::Delete { force: false }).unwrap();
            worker.await.unwrap();
        }
    }

    #[tokio::test]
    async fn superseded_running_attempt_distinguishes_real_exit_from_confirmed_stop() {
        use super::super::podcert_e2e::FakeRuntime;
        use RuntimeContainerState::{Created, Exited, Running};

        let uid = "test-pod";
        let id = "c-k8s_app_job_demo_test-pod_0";
        let replacement = "c-k8s_app_job_demo_test-pod_1";
        for stop_succeeds in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let runtime = FakeRuntime::default();
            runtime.inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(ContainerInfo { state: Created, ..Default::default() }))].into());
            runtime.start_results.lock().unwrap().push_back(Err(anyhow::anyhow!("StartContainer deadline expired")));
            let agent = Agent::new(runtime, super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            });
            let mut frames = agent.install_test_link();
            let mut pod = json!({
                "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
                "spec": {"restartPolicy": "Never", "containers": [{"name": "app", "image": "cached:test"}]},
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
            wait_for_pod_status(&mut frames, "the ambiguous StartContainer reply", |status| {
                s(status, "/containerStatuses/0/state/waiting/reason") == "RunContainerError"
            }).await;

            let runtime = agent.runtime();
            let labels = runtime.containers.lock().unwrap()[id].labels.clone();
            runtime.listed.lock().unwrap().push(RuntimeContainer { id: id.into(), state: Running, labels });
            *runtime.stop_errors.lock().unwrap() = usize::from(!stop_succeeds);
            *runtime.remove_errors.lock().unwrap() = usize::from(stop_succeeds);
            runtime.inspect_results.lock().unwrap().insert(id.into(), [
                Ok(Some(ContainerInfo { state: Running, ..Default::default() })),
            ].into());
            pod["spec"]["containers"][0]["image"] = json!("updated:test");
            tx.send(PodMsg::Update(pod)).unwrap();
            tx.send(PodMsg::Died(id.into())).unwrap();
            until("the stop attempt to finish", || {
                !runtime.stop_calls.lock().unwrap().is_empty()
                    && *runtime.stop_errors.lock().unwrap() == 0
                    && *runtime.remove_errors.lock().unwrap() == 0
            }).await;
            assert_eq!(*runtime.stop_calls.lock().unwrap(), [id]);
            assert_eq!(runtime.stopped.lock().unwrap().iter().any(|stopped| stopped == id), stop_succeeds);
            assert_eq!(runtime.listed.lock().unwrap()[0].state, if stop_succeeds { Exited } else { Running });
            assert!(runtime.removed.lock().unwrap().is_empty());

            // The failed stop left the process running. Its later failure
            // follows Never, while a confirmed replacement can yield SIGTERM.
            let exit_code = if stop_succeeds { 143 } else { 7 };
            runtime.listed.lock().unwrap()[0].state = Exited;
            runtime.inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(ContainerInfo {
                state: Exited,
                exit_code: Some(exit_code),
                started_at: Some("2026-01-01T00:00:00Z".into()),
                ..Default::default()
            }))].into());
            if stop_succeeds {
                runtime.inspect_results.lock().unwrap().insert(replacement.into(), [Ok(Some(ContainerInfo {
                    state: Created,
                    ..Default::default()
                }))].into());
            }
            tx.send(PodMsg::Died(id.into())).unwrap();

            if stop_succeeds {
                let status = wait_for_pod_status(&mut frames, "the replacement to run after SIGTERM", |status| {
                    status["phase"] == "Running"
                }).await;
                assert_eq!(status["containerStatuses"][0]["lastState"], json!({}));
                assert_eq!(*runtime.create_calls.lock().unwrap(), [id, replacement]);
                assert_eq!(*runtime.start_calls.lock().unwrap(), [id, replacement]);
                assert_eq!(*runtime.removed.lock().unwrap(), [id]);
            } else {
                let status = wait_for_pod_status(&mut frames, "the old process's failure to reach Failed", |status| {
                    status["phase"] == "Failed"
                }).await;
                assert_eq!(status["containerStatuses"][0]["state"]["terminated"]["exitCode"], exit_code);
                assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id));
                assert_eq!(*runtime.create_calls.lock().unwrap(), [id]);
                assert_eq!(*runtime.start_calls.lock().unwrap(), [id]);
                assert!(runtime.removed.lock().unwrap().is_empty());
            }
            tx.send(PodMsg::Delete { force: false }).unwrap();
            worker.await.unwrap();
        }
    }

    #[test]
    fn termination_input_retains_file_prefix_and_log_suffix() -> anyhow::Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), b"prefix")?;
        file.as_file().set_len(32 * 1024 * 1024)?;
        let text = termination_text(file.path())?;
        assert!(text.starts_with("prefix"));
        assert_eq!(text.len(), 4096);
        let mut tail = Vec::new();
        for chunk in [&b"old"[..], &[b'x'; 8192], b"end"] {
            append_termination_log(&mut tail, chunk);
            assert!(tail.len() <= 2048);
        }
        assert_eq!(tail, [vec![b'x'; 2045], b"end".to_vec()].concat());
        Ok(())
    }

    #[tokio::test]
    async fn force_delete_interrupts_image_update_hook() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = resize_test_agent(root.path());
        let mut frames = agent.install_test_link();
        let mut pod = json!({
            "metadata":{"name":"job","namespace":"demo","uid":"test-pod"},
            "spec":{"terminationGracePeriodSeconds":90, "containers":[
                {"name":"app","image":"cached:test","lifecycle":{"preStop":{"sleep":{"seconds":60}}}},
                {"name":"other","image":"cached:test","lifecycle":{"preStop":{"exec":{"command":["unexpected"]}}}}
            ]}
        });
        agent.upsert(pod.clone());
        wait_for_pod_status(&mut frames, "both original containers", |status| {
            status.pointer("/containerStatuses/1/state/running").is_some()
        }).await;
        for spec in pod["spec"]["containers"].as_array_mut().unwrap() {
            spec["image"] = json!("updated:test");
        }
        agent.upsert(pod);
        until("replacement hook to subscribe", || {
            agent.workers.lock().unwrap()["test-pod"].force_delete.receiver_count() > 0
        }).await;
        agent.tell("test-pod", PodMsg::Delete { force: true });
        until("force deletion during replacement", || !agent.has_worker("test-pod")).await;
        assert!(agent.runtime().exec_calls.lock().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn image_update_runs_the_old_attempt_hook_within_pod_grace() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let agent = resize_test_agent(root.path());
        let mut frames = agent.install_test_link();
        let mut pod = json!({
            "metadata":{"name":"job","namespace":"demo","uid":"test-pod"},
            "spec":{"restartPolicy":"Never","terminationGracePeriodSeconds":2, "containers":[{
                "name":"app","image":"cached:test","lifecycle":{"preStop":{"exec":{"command":["old-hook"]}}}
            }]}
        });
        agent.upsert(pod.clone());
        wait_for_pod_status(&mut frames, "the original container to start", |status| {
            status.pointer("/containerStatuses/0/state/running").is_some()
        }).await;
        pod["spec"]["containers"][0]["image"] = json!("updated:test");
        let runtime = agent.runtime();
        *runtime.stop_errors.lock().unwrap() = 1;
        agent.upsert(pod.clone());
        until("the first stop request", || !runtime.stops.lock().unwrap().is_empty()).await;
        pod["spec"]["containers"][0]["image"] = json!("latest:test");
        agent.upsert(pod);
        until("the stop to retry", || runtime.stops.lock().unwrap().len() >= 2).await;
        let (id, grace) = runtime.stops.lock().unwrap()[0].clone();
        assert!(grace <= Duration::from_secs(2));
        assert_eq!(runtime.exec_calls.lock().unwrap().as_slice(), [(id.clone(), vec!["old-hook".to_owned()])]);
        runtime.inspect_results.lock().unwrap().entry(id.clone()).or_default().push_back(Ok(Some(ContainerInfo {
            state: RuntimeContainerState::Exited, exit_code: Some(137), ..Default::default()
        })));
        agent.tell("test-pod", PodMsg::Died(id));
        wait_for_pod_status(&mut frames, "the latest replacement even under Never", |status| {
            status.pointer("/containerStatuses/0/state/running").is_some()
                && status["containerStatuses"][0]["image"] == "latest:test"
        }).await;
        agent.tell("test-pod", PodMsg::Delete { force: true });
        until("Pod teardown", || !agent.has_worker("test-pod")).await;
        Ok(())
    }

    #[tokio::test]
    async fn image_update_lets_running_plain_init_complete() {
        use super::super::podcert_e2e::FakeRuntime;
        use RuntimeContainerState::{Exited, Running};

        let root = tempfile::tempdir().unwrap();
        let uid = "test-pod";
        let id = "c-k8s_init_job_demo_test-pod_0";
        let next = "c-k8s_next_job_demo_test-pod_0";
        let agent = Agent::new(FakeRuntime::default(), super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        let mut pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "initContainers": [{"name": "init", "image": "cached:test"}, {"name": "next", "image": "cached:test"}],
                "containers": [{"name": "app", "image": "cached:test"}],
            },
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        wait_for_pod_status(&mut frames, "the plain init container to run", |status| {
            status.pointer("/initContainerStatuses/0/state/running").is_some()
        }).await;
        let runtime = agent.runtime();
        let labels = runtime.containers.lock().unwrap()[id].labels.clone();
        runtime.listed.lock().unwrap().push(RuntimeContainer { id: id.into(), state: Running, labels });

        pod["spec"]["initContainers"][0]["image"] = json!("updated:test");
        pod["spec"]["initContainers"][1]["image"] = json!("next-updated:test");
        pod["metadata"]["labels"]["image-update"] = json!("applied");
        tx.send(PodMsg::Update(pod)).unwrap();
        until("the worker to apply the image update", || {
            agent.views.lock().unwrap()[uid].labels.contains_key("image-update")
        }).await;
        assert!(runtime.stop_calls.lock().unwrap().is_empty());
        assert_eq!(runtime.listed.lock().unwrap()[0].state, Running);

        runtime.listed.lock().unwrap()[0].state = Exited;
        runtime.inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(ContainerInfo {
            state: Exited,
            exit_code: Some(0),
            ..Default::default()
        }))].into());
        tx.send(PodMsg::Died(id.into())).unwrap();
        let second = wait_for_pod_status(&mut frames, "the next init container to run", |status| {
            status.pointer("/initContainerStatuses/1/state/running").is_some()
        }).await;
        assert_eq!(second["initContainerStatuses"][1]["image"], "next-updated:test");
        runtime.inspect_results.lock().unwrap().insert(next.into(), [Ok(Some(ContainerInfo {
            state: Exited,
            exit_code: Some(0),
            ..Default::default()
        }))].into());
        tx.send(PodMsg::Died(next.into())).unwrap();
        let status = wait_for_pod_status(&mut frames, "the app to run after init completes", |status| {
            status["phase"] == "Running"
        }).await;
        let init = &status["initContainerStatuses"][0];
        assert_eq!(init["state"]["terminated"]["exitCode"], 0);
        assert_eq!(init["image"], "cached:test");
        assert_eq!(*runtime.create_calls.lock().unwrap(), [id, next, "c-k8s_app_job_demo_test-pod_0"]);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn adopted_completed_init_keeps_its_reported_image() {
        use super::super::podcert_e2e::FakeRuntime;
        use RuntimeContainerState::{Exited, Running};

        let root = tempfile::tempdir().unwrap();
        let uid = "test-pod";
        let id = "c-k8s_app_job_demo_test-pod_0";
        let app = json!({"name": "app", "image": "cached:test"});
        let runtime = FakeRuntime::default();
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer { id: "test-sandbox".into(), state: Running, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into()),
            ]) },
            RuntimeContainer { id: id.into(), state: Running, labels: HashMap::from([
                (LABEL_POD_UID.into(), uid.into()), (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_HASH.into(), Worker::<FakeRuntime>::container_hash(&app)),
            ]) },
        ]);
        let agent = Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(), devices: Default::default(), enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        let mut pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {"restartPolicy": "Never", "initContainers": [{"name": "init", "image": "old:test"}], "containers": [app]},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        let adopted = wait_for_pod_status(&mut frames, "the app to be adopted", |status| status["phase"] == "Running").await;
        let prior = &adopted["initContainerStatuses"][0];
        assert_eq!(prior["state"]["terminated"]["exitCode"], 0);
        assert_eq!(prior["image"], "old:test");
        pod["spec"]["initContainers"][0]["image"] = json!("new:test");
        tx.send(PodMsg::Update(pod)).unwrap();
        agent.runtime().inspect_results.lock().unwrap().insert(id.into(), [Ok(Some(ContainerInfo {
            state: Exited, exit_code: Some(0), ..Default::default()
        }))].into());
        tx.send(PodMsg::Died(id.into())).unwrap();
        let status = wait_for_pod_status(&mut frames, "the adopted app to finish", |status| status["phase"] == "Succeeded").await;
        assert_eq!(&status["initContainerStatuses"][0], prior);
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn pod_with_running_sibling_stays_pending_until_first_start_is_confirmed() {
        use super::super::podcert_e2e::FakeRuntime;
        use RuntimeContainerState::{Created, Exited};

        let root = tempfile::tempdir().unwrap();
        let id = "c-k8s_app_job_demo_test-pod_0";
        let replacement = "c-k8s_app_job_demo_test-pod_1";
        let runtime = FakeRuntime::default();
        let created = || Ok(Some(ContainerInfo { state: Created, ..Default::default() }));
        runtime.inspect_results.lock().unwrap().insert(id.into(), [created()].into());
        let lost_reply = || Err(anyhow::anyhow!("StartContainer deadline expired"));
        runtime.start_results.lock().unwrap().push_back(lost_reply());
        let agent = Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let mut frames = agent.install_test_link();
        let mut pod = json!({
            "metadata": {"uid": "test-pod", "name": "job", "namespace": "demo"},
            "spec": {"restartPolicy": "Always", "containers": [
                {"name": "peer", "image": "cached:test"},
                {"name": "app", "image": "cached:test"},
            ]},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        let waiting_with_peer_running = |status: &Value| {
            status.pointer("/containerStatuses/0/state/running").is_some()
                && s(status, "/containerStatuses/1/state/waiting/reason") == "RunContainerError"
        };
        let status = wait_for_pod_status(&mut frames, "one Running and one first-start Waiting container", waiting_with_peer_running).await;
        assert_eq!(status["phase"], "Pending");
        assert_eq!(status["containerStatuses"][1]["lastState"], json!({}));

        // A later inspect observes the start despite the lost reply.
        tx.send(PodMsg::Died(id.into())).unwrap();
        let status = wait_for_pod_status(&mut frames, "both containers to run", |status| {
            status.pointer("/containerStatuses/1/state/running").is_some()
        }).await;
        assert_eq!(status["phase"], "Running");

        let runtime = agent.runtime();
        runtime.inspect_results.lock().unwrap().extend([
            (id.into(), [Ok(Some(ContainerInfo { state: Exited, exit_code: Some(7), ..Default::default() }))].into()),
            (replacement.into(), [created()].into()),
        ]);
        runtime.start_results.lock().unwrap().push_back(lost_reply());
        tx.send(PodMsg::Died(id.into())).unwrap();
        let status = wait_for_pod_status(&mut frames, "one Running and one restart Waiting container", waiting_with_peer_running).await;
        assert_eq!(status["phase"], "Running");
        assert_eq!(status["containerStatuses"][1]["lastState"]["terminated"]["exitCode"], 7);

        let labels = runtime.containers.lock().unwrap()[replacement].labels.clone();
        runtime.listed.lock().unwrap().push(RuntimeContainer { id: replacement.into(), state: Created, labels });
        pod["spec"]["containers"][1]["image"] = json!("updated:test");
        tx.send(PodMsg::Update(pod)).unwrap();
        tx.send(PodMsg::Died(replacement.into())).unwrap();
        wait_for_pod_status(&mut frames, "the updated app to run", |status| {
            s(status, "/containerStatuses/1/image") == "updated:test"
                && status.pointer("/containerStatuses/1/state/running").is_some()
        }).await;
        assert_eq!(agent.container_id("test-pod", "app", true).as_deref(), Ok(id));
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn port_forward_retry_requires_the_original_live_sandbox() {
        use super::super::podcert_e2e::FakeRuntime;
        use super::super::protocol::Frame;

        for replacement in [Some("sb-new"), None] {
            let root = tempfile::tempdir().unwrap();
            let runtime = FakeRuntime::default();
            let gate = Arc::new(tokio::sync::Semaphore::new(0));
            *runtime.connect_gate.lock().unwrap() = Some(gate.clone());
            let running = || Ok(Some(ContainerInfo { state: RuntimeContainerState::Running, ..Default::default() }));
            runtime.inspect_results.lock().unwrap().insert("sb-old".into(), [running(), running(), Ok(None)].into());
            let agent = Agent::new(
                runtime,
                super::super::AgentConfig {
                    node_name: "worker".into(),
                    root_dir: root.path().to_path_buf(),
                    node: json!({"metadata": {"name": "worker"}}),
                    node_ip: "10.0.0.5".into(),
                    devices: Default::default(),
                    enable_csi: false,
                    enable_dra: false,
                    service_dataplane: Default::default(),
                },
            );
            let mut frames = agent.install_test_link();
            let link = agent.link().unwrap();
            let uid = "test-pod";
            let view = |sandbox: &str| PodView {
                sandbox: Some(sandbox.into()),
                ip: Some("127.0.0.1".into()),
                ..Default::default()
            };
            agent.set_view(uid, view("sb-old"));
            agent.handle(&link, Message::PortForward { stream: 1, pod_uid: uid.into(), port: 8080 }).await;
            until("the forward enters its first dial", || !agent.runtime().refused_connections.lock().unwrap().is_empty()).await;
            if let Some(sandbox) = replacement {
                agent.set_view(uid, view(sandbox));
            }
            gate.add_permits(1);
            let error = tokio::time::timeout(Duration::from_secs(3), async {
                while let Some(frame) = frames.recv().await {
                    if let Frame::Control(Message::StreamDone { error, .. }) = frame {
                        return error;
                    }
                }
                panic!("port-forward stopped reporting frames");
            }).await.unwrap();
            assert_eq!(error.as_deref(), Some("pod sandbox is no longer active"));
            assert_eq!(*agent.runtime().refused_connections.lock().unwrap(), ["sb-old"]);
        }
    }

    #[tokio::test]
    async fn uncertain_exit_inspection_keeps_the_attempt_until_confirmed() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let agent = super::Agent::new(
            super::super::podcert_e2e::FakeRuntime::default(),
            super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let mut status = agent.install_test_link();
        let mut pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{"name": "app", "image": "cached:test"}],
            },
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        until("the workload starts", || agent.container_id(uid, "app", false).is_ok()).await;
        let id = agent.container_id(uid, "app", false).unwrap();
        agent.runtime().listed.lock().unwrap().push(RuntimeContainer {
            id: id.clone(),
            state: RuntimeContainerState::Unknown,
            labels: HashMap::from([(LABEL_POD_UID.to_string(), uid.to_string())]),
        });
        tx.send(PodMsg::Died(id.clone())).unwrap();
        pod["metadata"]["labels"]["worker-update"] = json!("after-exit-event");
        tx.send(PodMsg::Update(pod)).unwrap();
        until("the worker processes the update after the exit event", || {
            agent.views.lock().unwrap().get(uid).is_some_and(|v| v.labels.contains_key("worker-update"))
        }).await;
        assert!(agent.stream_container_id(uid, "app", false, true).is_ok());

        agent.runtime().listed.lock().unwrap()[0].state = RuntimeContainerState::Exited;
        agent.runtime().containers.lock().unwrap().remove(&id);
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = status.recv().await {
                if let super::super::protocol::Frame::Control(Message::PodStatus { status, .. }) = frame
                    && status["phase"] == "Failed"
                {
                    return;
                }
            }
            panic!("the worker stopped reporting status");
        }).await.unwrap();
        assert!(agent.stream_container_id(uid, "app", false, true).is_err());
        assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(id.as_str()));
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn terminal_worker_retains_logs_only_view_across_wakes_and_retries() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        let agent = super::Agent::new(
            runtime,
            super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let _status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "OnFailure",
                "containers": [{"name": "app", "image": "cached:test", "imagePullPolicy": "IfNotPresent"}],
            },
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));

        // Wait for attempt 0 to start, then simulate a failed exit -> restart -> attempt 1.
        until("first attempt starts", || {
            agent.container_id(uid, "app", false).is_ok()
        })
        .await;
        let first_id = agent.container_id(uid, "app", false).unwrap();
        assert!(agent.views.lock().unwrap().get(uid).unwrap().sandbox.is_some());

        // Mark attempt 0 exited non-zero so OnFailure restarts it, and record it in listed.
        agent.runtime().listed.lock().unwrap().push(RuntimeContainer {
            id: first_id.clone(),
            state: RuntimeContainerState::Exited,
            labels: HashMap::from([
                (LABEL_POD_UID.to_string(), uid.to_string()),
                (LABEL_ROLE.to_string(), "container".to_string()),
                (LABEL_CONTAINER.to_string(), "app".to_string()),
                (LABEL_ATTEMPT.to_string(), "0".to_string()),
            ]),
        });
        agent.runtime().containers.lock().unwrap().remove(&first_id);
        tx.send(PodMsg::Died(first_id.clone())).unwrap();

        until("second attempt starts with previous_id preserved", || {
            agent.container_id(uid, "app", true).as_deref() == Ok(first_id.as_str())
                && agent.container_id(uid, "app", false).is_ok_and(|id| id != first_id)
        })
        .await;
        let second_id = agent.container_id(uid, "app", false).unwrap();
        let sandbox_id = agent.views.lock().unwrap().get(uid).unwrap().sandbox.clone().unwrap();
        agent.runtime().listed.lock().unwrap().extend([
            RuntimeContainer {
                id: sandbox_id.clone(),
                state: RuntimeContainerState::Running,
                labels: HashMap::from([
                    (LABEL_POD_UID.to_string(), uid.to_string()),
                    (LABEL_ROLE.to_string(), "sandbox".to_string()),
                ]),
            },
            RuntimeContainer {
                id: second_id.clone(),
                state: RuntimeContainerState::Running,
                labels: HashMap::from([
                    (LABEL_POD_UID.to_string(), uid.to_string()),
                    (LABEL_ROLE.to_string(), "container".to_string()),
                    (LABEL_CONTAINER.to_string(), "app".to_string()),
                    (LABEL_ATTEMPT.to_string(), "1".to_string()),
                ]),
            },
        ]);

        *agent.runtime().stop_errors.lock().unwrap() = 1;
        let mut deadline_pod = pod.clone();
        deadline_pod["spec"]["activeDeadlineSeconds"] = json!(0);
        tx.send(PodMsg::Update(deadline_pod.clone())).unwrap();

        until("the first workload stop is attempted", || {
            agent.runtime().stop_calls.lock().unwrap().contains(&second_id)
        }).await;
        assert!(agent.stream_container_id(uid, "app", false, true).is_err());
        assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(second_id.as_str()));
        assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok(first_id.as_str()));

        until("terminal sandbox is retired", || {
            agent.runtime().stopped.lock().unwrap().iter().any(|id| id == &sandbox_id)
        })
        .await;

        // Trigger subsequent wakes and updates after sandbox retirement.
        tx.send(PodMsg::Wake).unwrap();
        deadline_pod["metadata"]["labels"]["worker-update"] = json!("after-retirement");
        tx.send(PodMsg::Update(deadline_pod)).unwrap();
        until("the worker publishes the new label after retirement", || {
            agent.views.lock().unwrap().get(uid).is_some_and(|v| v.labels.contains_key("worker-update"))
        }).await;

        let view = agent.views.lock().unwrap().get(uid).cloned().expect("terminal view must remain present");
        assert!(view.sandbox.is_none(), "port-forward sandbox must remain absent after retirement");
        assert!(view.ip.is_none(), "port-forward IP must remain absent after retirement");
        assert_eq!(agent.container_id(uid, "app", false).as_deref(), Ok(second_id.as_str()));
        assert_eq!(agent.container_id(uid, "app", true).as_deref(), Ok(first_id.as_str()));

        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn active_deadline_keeps_cdi_ownership_until_shutdown_is_confirmed() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let devices = test_cdi_devices(root.path());
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        let agent = super::Agent::new(
            runtime,
            super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: devices.clone(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let mut status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "gpu-job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{
                    "name": "app",
                    "image": "cached:test",
                    "imagePullPolicy": "IfNotPresent",
                    "resources": {"limits": {"example.com/gpu": "1"}},
                }],
            },
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));

        until("container starts with CDI device", || {
            agent.container_id(uid, "app", false).is_ok() && devices.holds(uid)
        })
        .await;
        let ctr_id = agent.container_id(uid, "app", false).unwrap();
        let sb_id = agent.views.lock().unwrap().get(uid).unwrap().sandbox.clone().unwrap();
        agent.runtime().listed.lock().unwrap().extend([
            RuntimeContainer {
                id: sb_id.clone(),
                state: RuntimeContainerState::Running,
                labels: HashMap::from([
                    (LABEL_POD_UID.to_string(), uid.to_string()),
                    (LABEL_ROLE.to_string(), "sandbox".to_string()),
                ]),
            },
            RuntimeContainer {
                id: ctr_id.clone(),
                state: RuntimeContainerState::Running,
                labels: HashMap::from([
                    (LABEL_POD_UID.to_string(), uid.to_string()),
                    (LABEL_ROLE.to_string(), "container".to_string()),
                    (LABEL_CONTAINER.to_string(), "app".to_string()),
                    (LABEL_ATTEMPT.to_string(), "0".to_string()),
                ]),
            },
        ]);
        // Keep stop failing so shutdown is not yet confirmed when DeadlineExceeded is reported.
        *agent.runtime().stop_errors.lock().unwrap() = 100;

        let mut deadline_pod = pod.clone();
        deadline_pod["spec"]["activeDeadlineSeconds"] = json!(0);
        tx.send(PodMsg::Update(deadline_pod)).unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let msg = tokio::time::timeout_at(deadline, status.recv()).await.unwrap().unwrap();
            if let super::super::protocol::Frame::Control(Message::PodStatus { status: body, .. }) = msg
                && body["phase"] == "Failed"
                && body["reason"] == "DeadlineExceeded"
            {
                break;
            }
        }
        // Even though Failed/DeadlineExceeded was reported, shutdown is NOT confirmed yet.
        assert!(devices.holds(uid), "CDI ownership must not be released before confirmed shutdown");
        assert!(
            devices.allocate("other-pod", "example.com/gpu", 1).is_err(),
            "exclusive CDI device must stay fenced while workload is still running"
        );

        // Allow stop to succeed and wake the worker; CDI ownership should now be released.
        *agent.runtime().stop_errors.lock().unwrap() = 0;
        tx.send(PodMsg::Wake).unwrap();
        until("CDI ownership is released after confirmed shutdown", || !devices.holds(uid)).await;
        assert!(agent.runtime().stopped.lock().unwrap().iter().any(|id| id == &ctr_id));
        assert!(agent.runtime().stopped.lock().unwrap().iter().any(|id| id == &sb_id));
        assert!(devices.allocate("other-pod", "example.com/gpu", 1).is_ok());

        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn terminal_adoption_keeps_cdi_ownership_until_shutdown_is_confirmed() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let devices = test_cdi_devices(root.path());
        // Pre-allocate CDI device as if persisted across an agent restart.
        devices.allocate(uid, "example.com/gpu", 1).unwrap();
        assert!(devices.holds(uid));

        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        runtime.listed.lock().unwrap().extend([
            RuntimeContainer {
                id: "sb-1".into(),
                state: RuntimeContainerState::Running,
                labels: HashMap::from([
                    (LABEL_POD_UID.to_string(), uid.to_string()),
                    (LABEL_ROLE.to_string(), "sandbox".to_string()),
                ]),
            },
            RuntimeContainer {
                id: "app-live".into(),
                state: RuntimeContainerState::Unknown,
                labels: HashMap::from([
                    (LABEL_POD_UID.to_string(), uid.to_string()),
                    (LABEL_ROLE.to_string(), "container".to_string()),
                    (LABEL_CONTAINER.to_string(), "app".to_string()),
                    (LABEL_ATTEMPT.to_string(), "0".to_string()),
                ]),
            },
        ]);
        *runtime.stop_errors.lock().unwrap() = 100;

        let agent = super::Agent::new(
            runtime,
            super::super::AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_path_buf(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.5".into(),
                devices: devices.clone(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
        );
        let _status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "gpu-job", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Never",
                "containers": [{
                    "name": "app",
                    "image": "busybox",
                    "resources": {"limits": {"example.com/gpu": "1"}},
                }],
            },
            "status": {"phase": "Failed"},
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));

        until("adopted terminal pod attempts to stop workload", || {
            agent.runtime().stop_calls.lock().unwrap().iter().any(|id| id == "app-live")
        })
        .await;
        assert!(devices.holds(uid), "CDI ownership must remain held while adopted terminal workload is running");

        *agent.runtime().stop_errors.lock().unwrap() = 0;
        tx.send(PodMsg::Wake).unwrap();
        until("CDI ownership is released after adopted terminal shutdown", || !devices.holds(uid)).await;
        assert!(agent.runtime().stopped.lock().unwrap().iter().any(|id| id == "app-live"));
        assert!(agent.runtime().stopped.lock().unwrap().iter().any(|id| id == "sb-1"));

        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn orphan_cdi_allocation_is_held_until_runtime_cleanup_is_confirmed() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let root = tempfile::tempdir().unwrap();
        let devices = test_cdi_devices(root.path());
        devices.allocate(uid, "example.com/gpu", 1).unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        runtime.listed.lock().unwrap().push(RuntimeContainer {
            id: "orphan".into(),
            state: RuntimeContainerState::Unknown,
            labels: HashMap::from([(LABEL_POD_UID.to_string(), uid.to_string())]),
        });
        *runtime.fail_list_calls.lock().unwrap() = vec![2];
        let agent = super::Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(),
            devices: devices.clone(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });

        agent.cleanup_orphans().await;
        assert!(devices.allocate("new-pod", "example.com/gpu", 1).is_err());
        agent.cleanup_orphans().await;
        assert!(devices.allocate("new-pod", "example.com/gpu", 1).is_ok());
    }

    #[tokio::test]
    async fn legacy_inline_scratch_mount_keeps_source_read_only() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let legacy = super::super::volumes::empty_dir_volume(uid, "data");
        let scratch = super::super::volumes::empty_dir_volume(uid, "scratch");
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        runtime.volumes.lock().unwrap().push(legacy.clone());
        let agent = super::Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: true,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        // container env is built only while the agent is connected.
        let _status = agent.install_test_link();
        let pod = json!({
            "metadata": {"uid": uid, "name": "kept", "namespace": "demo"},
            "spec": {
                "restartPolicy": "Always",
                "containers": [{
                    "name": "app", "image": "busybox", "imagePullPolicy": "IfNotPresent",
                    "volumeMounts": [
                        {"name": "data", "mountPath": "/data"},
                        {"name": "scratch", "mountPath": "/scratch"},
                    ],
                }],
                "ephemeralContainers": [{
                    "name": "debug", "image": "busybox", "imagePullPolicy": "IfNotPresent",
                    "volumeMounts": [{"name": "data", "mountPath": "/data"}],
                }],
                "volumes": [
                    {"name": "data", "csi": {"driver": "inline.test.csi", "readOnly": true}},
                    {"name": "scratch", "emptyDir": {}},
                ],
            },
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        until("both containers mount the legacy volume", || {
            let specs = agent.runtime().containers.lock().unwrap();
            specs.len() >= 2 && specs.values().all(|spec| spec.mounts.iter().any(|mount| mount.target == "/data"))
        })
        .await;
        let specs: Vec<_> = agent.runtime().containers.lock().unwrap().values().cloned().collect();
        assert!(specs.iter().any(|spec| spec.labels.get(LABEL_CONTAINER).map(String::as_str) == Some("app")));
        assert!(specs.iter().any(|spec| spec.labels.get(LABEL_CONTAINER).map(String::as_str) == Some("debug")));
        for spec in &specs {
            let data = spec.mounts.iter().find(|mount| mount.target == "/data").unwrap();
            assert!(data.read_only, "{} mounted the read-only source writable", spec.name);
            match &data.source {
                MountSource::Volume { name, .. } => assert_eq!(name.as_str(), legacy.as_str()),
                other => panic!("legacy scratch was not the mount source: {other:?}"),
            }
        }
        let app = specs.iter().find(|spec| spec.labels.get(LABEL_CONTAINER).map(String::as_str) == Some("app")).unwrap();
        let scratch_mount = app.mounts.iter().find(|mount| mount.target == "/scratch").unwrap();
        assert!(!scratch_mount.read_only);
        match &scratch_mount.source {
            MountSource::Volume { name, .. } => assert_eq!(name.as_str(), scratch.as_str()),
            other => panic!("emptyDir mount changed: {other:?}"),
        }
        let queries = agent.runtime().volume_queries.lock().unwrap().clone();
        assert!(queries.iter().any(|query| query == &format!("{LABEL_POD_UID}={uid}")));
        assert!(!agent.runtime().ensured.lock().unwrap().iter().any(|name| name == &legacy));
        tx.send(PodMsg::Delete { force: false }).unwrap();
        worker.await.unwrap();
    }

    fn resize_test_agent(dir: &std::path::Path) -> Arc<Agent<FakeRuntime>> {
        Agent::new(FakeRuntime::with_resize(), super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: dir.to_path_buf(),
            node: json!({"metadata":{"name":"worker"},"status":{"capacity":{"memory":"512Mi"},"allocatable":{"memory":"448Mi"}}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        })
    }

    fn resize_test_link(agent: &Agent<FakeRuntime>, grant: Value) -> (JoinHandle<()>, mpsc::Receiver<Frame>) {
        let mut link_frames = agent.install_test_link();
        let link = agent.link().unwrap();
        let (reports, frames) = mpsc::channel(32);
        let server = tokio::spawn(async move {
            while let Some(frame) = link_frames.recv().await {
                match frame {
                    Frame::Control(Message::Get { id, resource, .. }) if resource == resize::RESOURCE => {
                        let _ = link.pending.lock().unwrap().remove(&id).unwrap().send(Some(grant.clone()));
                    }
                    frame => {
                        if reports.send(frame).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        (server, frames)
    }

    fn resize_test_ready(status: &Value) -> bool {
        status["containerStatuses"].as_array().is_some_and(|entries| entries.iter().all(|entry| entry["ready"] == true))
    }

    #[tokio::test]
    async fn pod_resize_budget_changes_only_inherited_limits_and_restarts_once_per_direction() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let (server, mut frames) = resize_test_link(&agent, json!({}));
        let mut pod = json!({"metadata":{"uid":"budget","name":"budget","namespace":"demo","generation":1},
            "spec":{"resources":{"requests":{"cpu":"80m"},"limits":{"cpu":"80m"}},
                "initContainers":[{"name":"sidecar","image":"cached:test","restartPolicy":"Always",
                    "resizePolicy":[{"resourceName":"cpu","restartPolicy":"RestartContainer"}]}],
                "containers":[{"name":"main","image":"cached:test"},
                    {"name":"fixed","image":"cached:test","resources":{"limits":{"cpu":"20m"}},
                     "resizePolicy":[{"resourceName":"cpu","restartPolicy":"RestartContainer"}]}]}});
        agent.upsert(pod.clone());
        let initial = wait_for_pod_status(&mut frames, "budget startup", resize_test_ready).await;
        assert_eq!(initial["allocatedResources"]["cpu"], "80m");
        for (generation, cpu, nanos) in [(2, "120m", 120_000_000), (3, "80m", 80_000_000)] {
            pod["metadata"]["generation"] = json!(generation);
            pod["spec"]["resources"] = json!({"requests":{"cpu":cpu},"limits":{"cpu":cpu}});
            agent.upsert(pod.clone());
            let done = wait_for_pod_status(&mut frames, "Pod budget and sidecar", |s| {
                s["observedGeneration"] == generation && resize_test_ready(s)
                    && s["initContainerStatuses"][0]["ready"] == true
                    && s["conditions"].as_array().unwrap().iter().all(|c| !c["type"].as_str().unwrap().starts_with("PodResize"))
            }).await;
            assert_eq!(done["resources"], pod["spec"]["resources"]);
            assert_eq!(done["allocatedResources"]["cpu"], cpu);
            assert_eq!(done["initContainerStatuses"][0]["restartCount"], generation - 1);
            let attempts = agent.runtime().containers.lock().unwrap();
            for (field, index, quota) in [("initContainerStatuses", 0, nanos), ("containerStatuses", 0, nanos), ("containerStatuses", 1, 20_000_000)] {
                let entry = &done[field][index];
                let id = entry["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
                assert_eq!(attempts[id].nano_cpus, Some(quota));
                assert_eq!(entry["resources"], initial[field][index]["resources"]);
                if field == "containerStatuses" {
                    assert_eq!(entry["containerID"], initial[field][index]["containerID"]);
                }
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn pod_resize_adopts_partially_expanded_children_and_reverses_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let runtime = agent.runtime();
        let (server, mut frames) = resize_test_link(&agent, json!({}));
        let budget = |cpu| json!({"requests":{"cpu":cpu},"limits":{"cpu":cpu}});
        let uid = "partial-budget";
        let mut pod = json!({"metadata":{"uid":uid,"name":"resize","namespace":"demo","generation":1},
            "spec":{"resources":budget("100m"),"containers":[
                {"name":"first","image":"cached:test"},{"name":"second","image":"cached:test"}
            ]}});
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        let original = wait_for_pod_status(&mut frames, "both children to start", resize_test_ready).await;
        let id = |i: usize| original["containerStatuses"][i]["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
        let cpu = |i| runtime.containers.lock().unwrap()[id(i)].nano_cpus;
        let sandbox = agent.views.lock().unwrap()[uid].sandbox.clone().unwrap();
        runtime.listed.lock().unwrap().push(RuntimeContainer {
            id: sandbox, state: RuntimeContainerState::Running,
            labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
        });
        *runtime.blocked_resize.lock().unwrap() = Some(id(1).into());
        pod["metadata"]["generation"] = json!(2);
        pod["spec"]["resources"] = budget("200m");
        tx.send(PodMsg::Update(pod.clone())).unwrap();
        let failed = wait_for_pod_status(&mut frames, "one child update to fail", |status| {
            status["conditions"].as_array().unwrap().iter().any(|c| c["type"] == "PodResizeInProgress" && c["reason"] == "Error")
        }).await;
        assert_eq!(failed["resources"], budget("200m"));
        assert_eq!(failed["containerStatuses"], original["containerStatuses"]);
        assert_eq!((cpu(0), cpu(1)), (Some(200_000_000), Some(100_000_000)));
        worker.abort();
        let _ = worker.await;
        pod["status"] = failed;
        *runtime.blocked_resize.lock().unwrap() = None;
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        for (generation, target, quota) in [(2, "200m", 200_000_000), (3, "100m", 100_000_000)] {
            if generation == 3 {
                pod["metadata"]["generation"] = json!(generation);
                pod["spec"]["resources"] = budget(target);
                tx.send(PodMsg::Update(pod.clone())).unwrap();
            }
            let done = wait_for_pod_status(&mut frames, "both children to match the parent", |status| {
                status["observedGeneration"] == generation && resize_test_ready(status)
                    && status["conditions"].as_array().unwrap().iter().all(|c| !s(c, "/type").starts_with("PodResize"))
            }).await;
            assert_eq!(done["resources"], budget(target));
            assert_eq!(done["containerStatuses"], original["containerStatuses"]);
            assert_eq!((cpu(0), cpu(1)), (Some(quota), Some(quota)));
        }
        tx.send(PodMsg::Delete { force: true }).unwrap();
        worker.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn pod_resize_budget_recovers_after_memory_refusal_without_restarting() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let (server, mut frames) = resize_test_link(&agent, json!({}));
        let budget = |memory: &str| json!({"requests":{"memory":memory},"limits":{"memory":memory}});
        let mut pod = json!({"metadata":{"uid":"live","name":"live","namespace":"demo","generation":1},
            "spec":{"resources":budget("35Mi"),"containers":[{"name":"main","image":"cached:test"}]}});
        agent.upsert(pod.clone());
        let initial = wait_for_pod_status(&mut frames, "live startup", resize_test_ready).await;
        let id = initial["containerStatuses"][0]["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
        for (generation, memory) in [(2, "30Mi"), (3, "10Ki"), (4, "35Mi")] {
            pod["metadata"]["generation"] = json!(generation);
            pod["spec"]["resources"] = budget(memory);
            let refused = memory == "10Ki";
            *agent.runtime().blocked_resize.lock().unwrap() = refused.then(|| id.into());
            agent.upsert(pod.clone());
            let status = wait_for_pod_status(&mut frames, "memory resize observation", |status| {
                let condition = status["conditions"].as_array().unwrap().iter().find(|c| c["type"] == "PodResizeInProgress");
                status["observedGeneration"] == generation && if refused {
                    condition.is_some_and(|c| c["reason"] == "Error" && s(c, "/message").contains("below current usage"))
                } else { condition.is_none() }
            }).await;
            let actual = if refused { "30Mi" } else { memory };
            assert_eq!(status["resources"], budget(actual));
            assert_eq!(agent.runtime().containers.lock().unwrap()[id].memory_limit, resize::memory_limit(&budget(actual)));
            assert_eq!(status["containerStatuses"][0], initial["containerStatuses"][0]);
        }
        server.abort();
    }

    #[tokio::test]
    async fn pod_cgroup_recovery_uses_the_grant_while_resize_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let mut pod = lifecycle_pod();
        pod["spec"]["resources"] = json!({"requests":{"cpu":"400m"},"limits":{"cpu":"400m"}});
        pod["status"]["resources"] = json!({"requests":{"cpu":"200m"},"limits":{"cpu":"200m"}});
        let old = json!({"requests":{"cpu":"100m"},"limits":{"cpu":"100m"}});
        pod["spec"]["containers"][0]["resources"] = json!({"limits":{"cpu":"200m"}});
        pod["status"]["containerStatuses"] = json!([{
            "name":"app", "resources":old, "allocatedResources":old["requests"]
        }]);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod, tx);
        assert!(worker.resize_requested);
        worker.prepare_pod_cgroup().unwrap();
        assert_eq!(agent.runtime().pod_cgroups.lock().unwrap()[0]["containers"][0]["resources"], old);
        assert_eq!(agent.runtime().pod_cgroups.lock().unwrap()[0]["resources"]["limits"]["cpu"], "200m");
        assert_eq!(worker.pod["spec"]["containers"][0]["resources"]["limits"]["cpu"], "200m");
    }

    #[tokio::test]
    async fn pod_resize_reports_the_initial_budget_only_after_parent_setup() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let mut pod = lifecycle_pod();
        let budget = json!({"requests":{"cpu":"200m"},"limits":{"cpu":"400m"}});
        pod["spec"]["resources"] = budget.clone();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod, tx);
        agent.runtime().reject_pod_cgroup.store(true, Ordering::Relaxed);
        assert!(worker.prepare_pod_cgroup().is_err());
        let waiting = worker.status();
        assert_eq!(waiting["allocatedResources"], budget["requests"]);
        assert!(waiting.get("resources").is_none());
        agent.runtime().reject_pod_cgroup.store(false, Ordering::Relaxed);
        worker.prepare_pod_cgroup().unwrap();
        assert_eq!(worker.status()["resources"], budget);
        worker.prepare_pod_cgroup().unwrap();
        assert_eq!(agent.runtime().pod_cgroups.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn pod_cgroup_must_be_ready_before_start_and_resize() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let (server, mut frames) = resize_test_link(&agent, json!({}));
        let rt = agent.runtime();
        rt.reject_pod_cgroup.store(true, Ordering::Relaxed);
        let mut pod = lifecycle_pod();
        pod["spec"]["containers"][0]["resources"] = json!({"limits":{"cpu":"100m"}});
        let (tx, rx) = mpsc::unbounded_channel();
        let mut worker = new_worker(agent.clone(), pod.clone(), tx.clone());
        worker.step().await;
        assert!(worker.blocked.as_ref().is_some_and(|(_, msg)| msg.contains("failed to apply Pod limit")));
        assert!(rt.containers.lock().unwrap().is_empty());
        rt.reject_pod_cgroup.store(false, Ordering::Relaxed);
        let task = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        wait_for_pod_status(&mut frames, "initial startup", resize_test_ready).await;
        assert_eq!(rt.pod_cgroups.lock().unwrap().last().unwrap()["containers"][0]["resources"]["limits"]["cpu"], "100m");
        pod["spec"]["containers"][0]["resources"]["limits"]["cpu"] = json!("200m");
        rt.reject_pod_cgroup.store(true, Ordering::Relaxed);
        tx.send(PodMsg::Update(pod.clone())).unwrap();
        wait_for_pod_status(&mut frames, "parent update error", |status| {
            status["conditions"].as_array().is_some_and(|list| list.iter().any(|v| v["reason"] == "Error"))
        }).await;
        assert_eq!(rt.containers.lock().unwrap().values().next().unwrap().pod_resources.as_ref().unwrap()["limits"]["cpu"], "100m");
        rt.reject_pod_cgroup.store(false, Ordering::Relaxed);
        tx.send(PodMsg::Update(pod)).unwrap();
        wait_for_pod_status(&mut frames, "successful resize", |status| {
            status["containerStatuses"][0]["resources"]["limits"]["cpu"] == "200m"
        }).await;
        assert_eq!(rt.pod_cgroups.lock().unwrap().last().unwrap()["containers"][0]["resources"]["limits"]["cpu"], "200m");
        tx.send(PodMsg::Delete { force: true }).unwrap();
        task.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn pod_level_limits_apply_to_unlimited_children_without_changing_resize_state() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let mut frames = agent.install_test_link();
        let budget = json!({"cpu":"200m","memory":"256Mi"});
        agent.upsert(json!({
            "metadata": {"uid":"budget","name":"budget","namespace":"demo","generation":1},
            "spec": {"resources":{"requests":budget,"limits":budget},"containers": [
                {"name":"main","image":"cached:test"},
                {"name":"helper","image":"cached:test","resources":{"limits":{"cpu":"50m","memory":"0"}}},
                {"name":"other","image":"cached:test","resources":{"limits":{"cpu":"0","memory":"64Mi"}}}
            ]}
        }));
        let status = wait_for_pod_status(&mut frames, "containers with Pod limits", |status| {
            status["phase"] == "Running" && resize_test_ready(status)
        }).await;
        let started = agent.runtime().containers.lock().unwrap();
        for (index, cpu, memory) in [(0, 200, 256), (1, 50, 256), (2, 200, 64)] {
            let child = &status["containerStatuses"][index];
            let id = child["containerID"].as_str().unwrap().split_once("://").unwrap().1;
            let attempt = &started[id];
            assert_eq!(attempt.nano_cpus, Some(cpu * 1_000_000));
            assert_eq!(attempt.memory_limit, Some(memory * 1024 * 1024));
            assert_eq!(attempt.cpu_request_milli, Some(if index == 2 { 0 } else { cpu }));
            assert_eq!(attempt.pod_resources.as_ref(), Some(&child["resources"]));
        }
        assert!(status["containerStatuses"][0]["resources"]["limits"].is_null());
        assert!(status["conditions"].as_array().unwrap().iter()
            .all(|condition| !s(condition, "/type").starts_with("PodResize")));
    }

    #[tokio::test]
    async fn pod_resize_omits_empty_allocations_for_best_effort_containers() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let mut frames = agent.install_test_link();
        agent.upsert(json!({
            "metadata": {"uid":"best-effort","name":"best-effort","namespace":"demo","generation":1},
            "spec": {"containers": [
                {"name":"main","image":"cached:test"},
                {"name":"helper","image":"cached:test","resources":{"requests":{}}}
            ]}
        }));
        let status = wait_for_pod_status(&mut frames, "BestEffort containers to run", |status| {
            status["phase"] == "Running" && resize_test_ready(status)
        }).await;
        let containers = status["containerStatuses"].as_array().unwrap();
        assert_eq!(containers.len(), 2);
        for entry in containers {
            assert!(entry["resources"].is_object());
            assert!(entry.get("allocatedResources").is_none());
        }
    }

    #[tokio::test]
    async fn pod_resize_restarts_with_oom_score_for_the_granted_memory() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let (server, mut frames) = resize_test_link(&agent, json!({}));
        let mut pod = json!({"metadata":{"uid":"oom-score","name":"resize","namespace":"demo","generation":1},
            "spec":{"restartPolicy":"Always","containers":[{
                "name":"main","image":"cached:test",
                "resources":{"requests":{"memory":"35Mi"},"limits":{"memory":"45Mi"}},
                "resizePolicy":[{"resourceName":"memory","restartPolicy":"RestartContainer"}]
            }]}});
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        let mut ids = HashSet::new();
        for (attempt, request, score) in [(0, "35Mi", 932), (1, "30Mi", 942), (2, "35Mi", 932)] {
            if attempt > 0 {
                pod["metadata"]["generation"] = json!(attempt + 1);
                pod["spec"]["containers"][0]["resources"]["requests"]["memory"] = json!(request);
                tx.send(PodMsg::Update(pod.clone())).unwrap();
            }
            let status = wait_for_pod_status(&mut frames, "the resized container to start", |s| {
                resize_test_ready(s) && s["containerStatuses"][0]["restartCount"] == attempt
            }).await;
            let id = status["containerStatuses"][0]["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
            assert!(ids.insert(id.to_owned()));
            assert_eq!(agent.runtime().containers.lock().unwrap()[id].oom_score_adj, Some(score));
        }
        tx.send(PodMsg::Delete { force: true }).unwrap();
        worker.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn pod_resize_pending_keeps_restarting_containers_at_granted_resources() {
        for reason in ["Deferred", "Infeasible"] {
            let dir = tempfile::tempdir().unwrap();
            let agent = resize_test_agent(dir.path());
            let (server, mut frames) = resize_test_link(&agent, json!({"reason": reason}));
            let mut pod = json!({"metadata":{"uid":"pending-resize","name":"resize","namespace":"demo","generation":1},
                "spec":{"restartPolicy":"Always","containers":[
                    {"name":"main","image":"cached:test","resources":{"requests":{"cpu":"100m"}}},
                    {"name":"helper","image":"cached:test","resources":{"requests":{"cpu":"10m"}}},
                ]}});
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
            let original = wait_for_pod_status(&mut frames, "both containers to start", resize_test_ready).await;

            pod["metadata"]["generation"] = json!(2);
            pod["spec"]["containers"][0]["resources"]["requests"]["cpu"] = json!("2");
            tx.send(PodMsg::Update(pod)).unwrap();
            let pending_reason = |status: &Value| status["conditions"].as_array().is_some_and(|conditions| {
                conditions.iter().any(|c| c["type"] == "PodResizePending" && c["reason"] == reason)
            });
            wait_for_pod_status(&mut frames, "allocation to remain pending", pending_reason).await;

            for index in [1, 0] {
                let id = original["containerStatuses"][index]["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
                agent.runtime().listed.lock().unwrap().iter_mut().find(|c| c.id == id).unwrap().state = RuntimeContainerState::Exited;
                tx.send(PodMsg::Died(id.into())).unwrap();
                let restarted = wait_for_pod_status(&mut frames, "the container to restart while allocation is pending", |status| {
                    pending_reason(status) && resize_test_ready(status) && status["containerStatuses"][index]["restartCount"] == 1
                }).await;
                let attempt = &restarted["containerStatuses"][index];
                assert_eq!(attempt["resources"], original["containerStatuses"][index]["resources"]);
                assert_ne!(attempt["containerID"], original["containerStatuses"][index]["containerID"]);
            }

            tx.send(PodMsg::Delete { force: true }).unwrap();
            worker.await.unwrap();
            server.abort();
        }
    }

    #[tokio::test]
    async fn pod_resize_waits_for_memory_release_before_growing_peer() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let runtime = agent.runtime();
        let (server, mut frames) = resize_test_link(&agent, json!({}));
        let uid = "memory-swap";
        let mut pod = json!({"metadata":{"uid":uid,"name":"resize","namespace":"demo","generation":1},
            "spec":{"restartPolicy":"Always","containers":[
                {"name":"receiver","image":"cached:test","resources":{"requests":{"memory":"16Mi"},"limits":{"memory":"16Mi"}}},
                {"name":"donor","image":"cached:test","resources":{"requests":{"memory":"32Mi"},"limits":{"memory":"32Mi"}}},
            ]}});
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        let original = wait_for_pod_status(&mut frames, "both containers to start", resize_test_ready).await;
        let sandbox = agent.views.lock().unwrap()[uid].sandbox.clone().unwrap();
        runtime.listed.lock().unwrap().push(RuntimeContainer {
            id: sandbox,
            state: RuntimeContainerState::Running,
            labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
        });
        let original_status = &original["containerStatuses"];
        let id = |index: usize| original_status[index]["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
        *runtime.blocked_resize.lock().unwrap() = Some(id(1).into());
        pod["metadata"]["generation"] = json!(2);
        pod["spec"]["containers"][0]["resources"] = original_status[1]["resources"].clone();
        pod["spec"]["containers"][1]["resources"] = original_status[0]["resources"].clone();
        tx.send(PodMsg::Update(pod.clone())).unwrap();
        let has_error = |status: &Value| status["conditions"].as_array().is_some_and(|conditions| {
            conditions.iter().any(|c| c["type"] == "PodResizeInProgress" && c["reason"] == "Error")
        });
        let stalled = wait_for_pod_status(&mut frames, "the memory decrease to fail", has_error).await;
        assert_eq!(stalled["containerStatuses"], *original_status);
        assert_eq!(runtime.containers.lock().unwrap()[id(0)].pod_resources.as_ref(), Some(&original_status[0]["resources"]));

        worker.abort();
        let _ = worker.await;
        pod["status"] = stalled;
        // Recreate the allocation that the server records independently of actual usage.
        for (index, size) in ["32Mi", "16Mi"].into_iter().enumerate() {
            pod["status"]["containerStatuses"][index]["allocatedResources"]["memory"] = json!(size);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        wait_for_pod_status(&mut frames, "the adopted worker to retry the memory decrease", has_error).await;
        runtime.listed.lock().unwrap().iter_mut().find(|c| c.id == id(0)).unwrap().state = RuntimeContainerState::Exited;
        tx.send(PodMsg::Died(id(0).into())).unwrap();
        let restarted = wait_for_pod_status(&mut frames, "the receiver to restart at its old size", |status| {
            has_error(status) && resize_test_ready(status) && status["containerStatuses"][0]["restartCount"] == 1
        }).await;
        assert_eq!(restarted["containerStatuses"][0]["resources"], original_status[0]["resources"]);

        *runtime.blocked_resize.lock().unwrap() = None;
        tx.send(PodMsg::Wake).unwrap();
        let updated = wait_for_pod_status(&mut frames, "both memory resizes to finish", |status| {
            status["containerStatuses"][0]["resources"] == original_status[1]["resources"]
                && status["containerStatuses"][1]["resources"] == original_status[0]["resources"]
                && !has_error(status)
        }).await;
        assert_eq!(updated["containerStatuses"][0]["containerID"], restarted["containerStatuses"][0]["containerID"]);
        assert_eq!(updated["containerStatuses"][1]["containerID"], original_status[1]["containerID"]);

        tx.send(PodMsg::Delete { force: true }).unwrap();
        worker.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn pod_resize_retries_runtime_and_resumes_restart_in_same_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let agent = resize_test_agent(dir.path());
        let runtime = agent.runtime();
        let (server, mut frames) = resize_test_link(&agent, json!({}));

        let uid = "pod-resize";
        let mut pod = json!({"metadata":{"uid":uid,"name":"resize","namespace":"demo","generation":1},
            "spec":{"restartPolicy":"OnFailure","volumes":[{"name":"scratch","emptyDir":{}}],"containers":[
                {"name":"main","image":"cached:test","resources":{"requests":{"cpu":"2m","memory":"16Mi"},"limits":{"cpu":"10m","memory":"32Mi"}}},
                {"name":"helper","image":"cached:test","resources":{"requests":{"cpu":"20m"}},
                    "resizePolicy":[{"resourceName":"cpu","restartPolicy":"RestartContainer"}],
                    "volumeMounts":[{"name":"scratch","mountPath":"/scratch"}]},
            ]}});
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod.clone(), tx.clone(), rx));
        let original = wait_for_pod_status(&mut frames, "both containers to start", resize_test_ready).await;
        let main = original["containerStatuses"][0]["containerID"].clone();
        let helper = original["containerStatuses"][1]["containerID"].clone();
        let sandbox = agent.views.lock().unwrap()[uid].sandbox.clone().unwrap();
        runtime.listed.lock().unwrap().push(RuntimeContainer {
            id: sandbox.clone(),
            state: RuntimeContainerState::Running,
            labels: HashMap::from([(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())]),
        });

        *runtime.resize_failures.lock().unwrap() = 1;
        pod["metadata"]["generation"] = json!(2);
        let desired = json!({"requests":{"cpu":"1m","memory":"16Mi"},"limits":{"cpu":"5m","memory":"16Mi"}});
        pod["spec"]["containers"][0]["resources"] = desired.clone();
        tx.send(PodMsg::Update(pod.clone())).unwrap();
        let has_error = |status: &Value| status["conditions"].as_array().is_some_and(|cs| {
            cs.iter().any(|c| c["type"] == "PodResizeInProgress" && c["reason"] == "Error")
        });
        let pending = wait_for_pod_status(&mut frames, "the live memory decrease to retry", has_error).await;
        assert_eq!(pending["containerStatuses"][0]["resources"], original["containerStatuses"][0]["resources"]);
        let updated = wait_for_pod_status(&mut frames, "the lower memory limit and equivalent CPU settings", |status| {
            status["containerStatuses"][0]["resources"] == desired && !has_error(status)
        }).await;
        assert_eq!(updated["containerStatuses"][0]["containerID"], main);
        assert_eq!(updated["containerStatuses"][0]["restartCount"], 0);
        assert!(runtime.stop_calls.lock().unwrap().is_empty());

        *runtime.stop_errors.lock().unwrap() = 1;
        pod["metadata"]["generation"] = json!(3);
        pod["spec"]["containers"][1]["resources"]["requests"]["cpu"] = json!("25m");
        tx.send(PodMsg::Update(pod.clone())).unwrap();
        let interrupted = wait_for_pod_status(&mut frames, "a persisted restart with a failed stop", has_error).await;
        worker.abort();
        let _ = worker.await;
        // The attempt stopped after the agent lost control. A new worker
        // recognizes the recorded intent, even though OnFailure sees exit 0.
        let helper_id = helper.as_str().unwrap().strip_prefix("crun://").unwrap();
        runtime.listed.lock().unwrap().iter_mut().find(|c| c.id == helper_id).unwrap().state = RuntimeContainerState::Exited;
        pod["status"] = interrupted;
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run(agent.clone(), pod, tx.clone(), rx));
        let restarted = wait_for_pod_status(&mut frames, "the interrupted resize to restart the helper", |status| {
            resize_test_ready(status) && status["containerStatuses"][1]["restartCount"] == 1
                && !status["conditions"].as_array().unwrap().iter().any(|c| c["type"] == "PodResizeInProgress")
        }).await;
        assert_eq!(restarted["containerStatuses"][0]["containerID"], main);
        assert_ne!(restarted["containerStatuses"][1]["containerID"], helper);
        assert_eq!(restarted["containerStatuses"][1]["resources"]["requests"]["cpu"], "25m");
        assert_eq!(restarted["podIP"], original["podIP"]);
        assert_eq!(agent.views.lock().unwrap()[uid].sandbox.as_ref(), Some(&sandbox));
        assert_eq!(*runtime.stop_calls.lock().unwrap(), [helper_id]);
        let replacement = restarted["containerStatuses"][1]["containerID"].as_str().unwrap().strip_prefix("crun://").unwrap();
        let mount_volume = |id: &str| {
            let specs = runtime.containers.lock().unwrap();
            let mount = specs[id].mounts.iter().find(|mount| mount.target == "/scratch").unwrap();
            match &mount.source {
                MountSource::Volume { name, .. } => name.clone(),
                source => panic!("expected a Pod volume, got {source:?}"),
            }
        };
        assert_eq!(mount_volume(helper_id), mount_volume(replacement));

        tx.send(PodMsg::Delete { force: true }).unwrap();
        worker.await.unwrap();
        server.abort();
    }

    fn assert_no_pod_status(rx: &mut mpsc::Receiver<super::super::protocol::Frame>) {
        while let Ok(frame) = rx.try_recv() {
            if let super::super::protocol::Frame::Control(Message::PodStatus { .. }) = frame {
                panic!("terminal adoption rewrote the recorded pod status");
            }
        }
    }

    async fn wait_for_pod_status(
        frames: &mut mpsc::Receiver<super::super::protocol::Frame>,
        what: &str,
        check: impl Fn(&Value) -> bool,
    ) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = frames.recv().await {
                if let super::super::protocol::Frame::Control(Message::PodStatus { status, .. }) = frame
                    && check(&status)
                {
                    return status;
                }
            }
            panic!("the worker stopped reporting status");
        }).await.unwrap_or_else(|error| panic!("timed out waiting for {what}: {error}"))
    }

    async fn until(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            if check() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting for {what}");
    }
}
