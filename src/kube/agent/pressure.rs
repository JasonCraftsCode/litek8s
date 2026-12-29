//! Node capacity and hard pressure. Sampling runs independently of the Lease
//! task. The hub accepts only these three resource keys and conditions.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Agent, NodeIntegrationOptions, NodeRuntime, PodRuntime, PodView, pod, protocol::Message};
use crate::kube::{controllers::util, quantity};

pub(super) const FEATURE: &str = "node-resources";
const INTERVAL: Duration = Duration::from_secs(10);
const STABLE: Duration = Duration::from_secs(60);
const CONDITIONS: [&str; 3] = ["MemoryPressure", "DiskPressure", "PIDPressure"];

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Reserve {
    cpu: u64, // millicores
    memory: u64,
    storage: u64,
}

impl Reserve {
    fn parse(raw: Option<&str>) -> Result<Self> {
        let mut out = Self::default();
        let Some(raw) = raw else { return Ok(out) };
        let mut seen = std::collections::HashSet::new();
        for pair in raw.split(',') {
            let (name, amount) = pair.split_once('=').context("expected resource=quantity")?;
            ensure!(seen.insert(name), "duplicate reservation for {name}");
            let milli = quantity::nonnegative_milli_value(&json!(amount))
                .with_context(|| format!("invalid reservation {pair:?}"))? as u64;
            match name {
                "cpu" => out.cpu = milli,
                "memory" => out.memory = milli.div_ceil(1000),
                "ephemeral-storage" => out.storage = milli.div_ceil(1000),
                _ => anyhow::bail!("unsupported reservation {name:?}"),
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(super) struct Reservations {
    system: Reserve,
    kube: Reserve,
    eviction: Reserve,
}

impl Reservations {
    pub(super) fn parse(options: &NodeIntegrationOptions) -> Result<Self> {
        Ok(Self {
            system: Reserve::parse(options.system_reserved.as_deref()).context("--system-reserved")?,
            kube: Reserve::parse(options.kube_reserved.as_deref()).context("--kube-reserved")?,
            eviction: Reserve::parse(Some(options.eviction_reserved.as_deref().unwrap_or("memory=32Mi,ephemeral-storage=64Mi")))
                .context("--eviction-reserved")?,
        })
    }

    fn total(&self, field: impl Fn(Reserve) -> u64) -> u64 {
        field(self.system).saturating_add(field(self.kube)).saturating_add(field(self.eviction))
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Capacity {
    cpu: Option<u64>,
    memory: Option<u64>,
    storage: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Space {
    bytes: u64,
    available: u64,
    inodes: Option<u64>,
    free_inodes: Option<u64>,
}

impl Space {
    #[allow(clippy::unnecessary_cast)] // statvfs field widths vary by target.
    fn read(path: &Path) -> Option<Self> {
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: name is nul-terminated. Read the output only after success.
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if unsafe { libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return None;
        }
        let stat = unsafe { stat.assume_init() };
        let block = stat.f_frsize as u64;
        let bytes = (stat.f_blocks as u64).checked_mul(block)?;
        if bytes == 0 { return None }
        Some(Self {
            bytes,
            available: (stat.f_bavail as u64).checked_mul(block)?,
            inodes: (stat.f_files > 0).then_some(stat.f_files as u64),
            free_inodes: (stat.f_files > 0).then_some(stat.f_favail as u64),
        })
    }

    fn signal(self, floor: u64) -> Signal {
        let inode_floor = self.inodes.map_or(0, |n| n.div_ceil(50));
        signal(Some(self.available), floor).max(signal(self.free_inodes, inode_floor))
    }
}

pub(super) fn image_pressure(root: &Path, floor: u64) -> bool {
    Space::read(root).is_some_and(|space| space.signal(floor) == Signal::Low)
}

// Distinct mounts aren't fungible. A request that all lands on one
// filesystem must fit there. Never sum a shared filesystem's capacity.
fn filesystems(root: &Path, crun: bool, external: &[PathBuf]) -> Option<Vec<Space>> {
    let mut disks = BTreeMap::new();
    let paths: &[&str] = if crun {
        &["crun/images", "crun/containers", "crun/volumes", "logs"]
    } else {
        &["cri/logs", "cri/volumes", "logs"]
    };
    for mut path in paths.iter().map(|dir| root.join(dir)).chain(external.iter().cloned()) {
        if path == root.join("logs") && !path.try_exists().ok()? {
            path = root.to_owned();
        }
        let dev = fs::metadata(&path).ok()?.dev();
        if disks.contains_key(&dev) { continue }
        disks.insert(dev, Space::read(&path)?);
    }
    Some(disks.into_values().collect())
}

fn number(path: impl AsRef<Path>) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn clamp(value: &mut Option<u64>, cap: u64) {
    *value = Some(value.map_or(cap, |v| v.min(cap)));
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Sample {
    capacity: Capacity,
    available_memory: Option<u64>,
    #[serde(default)]
    node_oom: bool,
    available_pids: Option<u64>,
    disks: Option<Vec<Space>>,
}

impl Sample {
    fn cgroup(&mut self, dir: &Path) {
        if let Ok(raw) = fs::read_to_string(dir.join("cpu.max")) {
            let mut parts = raw.split_whitespace().filter_map(|s| s.parse::<u64>().ok());
            if let (Some(quota), Some(period)) = (parts.next(), parts.next())
                && period > 0
            {
                clamp(&mut self.capacity.cpu, quota.saturating_mul(1000) / period);
            }
        }
        for (key, available) in [("memory", &mut self.available_memory), ("pids", &mut self.available_pids)] {
            if let Some(limit) = number(dir.join(format!("{key}.max"))) {
                if key == "memory" {
                    clamp(&mut self.capacity.memory, limit);
                }
                // Never assume an unreadable current charge is zero.
                *available = available.zip(number(dir.join(format!("{key}.current"))))
                    .map(|(host, used)| host.min(limit.saturating_sub(used)));
            }
        }
    }

    fn read(host: Capacity, root: &Path, runtime: &str, external: Option<&[PathBuf]>) -> Self {
        let mut sample = Self { capacity: host, ..Default::default() };
        if !matches!(runtime, "crun" | "containerd") {
            // The Docker daemon can be in a VM or on a different host.
            return sample;
        }
        sample.available_memory = fs::read_to_string("/proc/meminfo").ok().and_then(|raw| raw.lines().find_map(|line| {
            line.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024)
        }));
        let tasks: Option<u64> = fs::read_to_string("/proc/loadavg").ok()
            .and_then(|s| s.split_whitespace().nth(3)?.split_once('/')?.1.parse().ok());
        sample.available_pids = number("/proc/sys/kernel/pid_max").zip(number("/proc/sys/kernel/threads-max"))
            .zip(tasks).map(|((a, b), n)| a.min(b).saturating_sub(n));
        let cgroups = Path::new("/sys/fs/cgroup");
        if let Ok(raw) = fs::read_to_string("/proc/self/cgroup")
            && let Some(path) = raw.lines().find_map(|line| line.strip_prefix("0::/"))
            && Path::new(path).components().all(|p| matches!(p, Component::Normal(_)))
        {
            for ancestor in Path::new(path).ancestors() {
                sample.cgroup(&cgroups.join(ancestor));
            }
        }
        // crun and containerd place workloads outside the agent's unit.
        let parents: &[&str] = if runtime == "crun" { &["litek8s"] } else { &["litek8s.slice", "litek8s-cri"] };
        for parent in parents {
            sample.cgroup(&cgroups.join(parent));
        }
        sample.disks = filesystems(root, runtime == "crun", external.unwrap_or_default());
        if runtime == "crun" || external.is_some() {
            sample.capacity.storage = sample.disks.as_ref().and_then(|ds| ds.iter().map(|d| d.bytes).min());
        }
        sample
    }

    fn signals(&self, eviction: Reserve) -> [Signal; 3] {
        let disk = self.disks.as_ref().map_or(Signal::Unknown, |disks| {
            let available = disks.iter().map(|d| d.signal(eviction.storage)).max().unwrap_or(Signal::Unknown);
            if self.capacity.storage.is_some() { available } else { available.max(Signal::Unknown) }
        });
        // The kernel can restore MemAvailable before the next reading.
        // Each non-local kill is evidence for just one sampling interval.
        let memory = if self.node_oom { Signal::Low } else { signal(self.available_memory, eviction.memory) };
        [memory, disk, signal(self.available_pids, 32)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Signal { Healthy, Hold, Unknown, Low }

fn signal(available: Option<u64>, floor: u64) -> Signal {
    match available {
        None => Signal::Unknown,
        Some(n) if n < floor => Signal::Low,
        Some(n) if n < floor.saturating_add(floor.div_ceil(4)) => Signal::Hold,
        Some(_) => Signal::Healthy,
    }
}

#[derive(Default)]
struct Alarm {
    active: bool,
    recovered: Option<Instant>,
}

impl Alarm {
    fn observe(&mut self, signal: Signal, now: Instant) -> Option<bool> {
        if signal != Signal::Healthy {
            self.recovered = None;
        }
        match signal {
            Signal::Low => self.active = true,
            Signal::Healthy if self.active => {
                if now.duration_since(*self.recovered.get_or_insert(now)) >= STABLE {
                    self.active = false;
                }
            }
            Signal::Unknown if !self.active => return None,
            _ => {}
        }
        Some(self.active)
    }
}

/// Typed wire report. A worker cannot use it to replace unrelated Node
/// conditions, device resources or metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    sample: Sample,
    reserves: Reservations,
    pressure: [Option<bool>; 3],
}

impl Report {
    pub(super) fn allocatable_cpu_milli(&self) -> Option<u64> {
        self.sample.capacity.cpu.map(|cpu| cpu.saturating_sub(self.reserves.total(|v| v.cpu)))
    }

    pub(super) fn memory_capacity(&self) -> Option<u64> {
        self.sample.capacity.memory
    }

    pub(super) fn apply(&self, status: &mut Value) {
        let cap = self.sample.capacity;
        let r = self.reserves;
        let cpu = r.total(|v| v.cpu);
        let memory = r.total(|v| v.memory);
        let storage = r.total(|v| v.storage);
        for (key, quantity, reserved) in [("cpu", cap.cpu, cpu), ("memory", cap.memory, memory), ("ephemeral-storage", cap.storage, storage)] {
            for (field, amount) in [("capacity", quantity), ("allocatable", quantity.map(|v| v.saturating_sub(reserved)))] {
                if let Some(n) = amount {
                    status[field][key] = json!(if key == "cpu" { format!("{n}m") } else { n.to_string() });
                } else if let Some(list) = status[field].as_object_mut() {
                    list.remove(key);
                }
            }
        }
        let diagnostics = [
            json!({"availableBytes": self.sample.available_memory, "nodeOOM": self.sample.node_oom, "reservedBytes": memory, "reservedMillicores": cpu,
                "system": r.system, "kube": r.kube, "eviction": r.eviction}),
            json!({"reservedBytes": storage, "filesystems": self.sample.disks}),
            json!({"available": self.sample.available_pids, "eviction": 32}),
        ];
        let now = util::rfc3339(util::now());
        if !status["conditions"].is_array() { status["conditions"] = json!([]) }
        let conditions = status["conditions"].as_array_mut().unwrap();
        for (i, key) in CONDITIONS.iter().enumerate() {
            let (state, reason) = match self.pressure[i] {
                None => ("Unknown", "MeasurementUnavailable"),
                Some(true) => ("True", "ResourcePressure"),
                Some(false) => ("False", "SufficientResources"),
            };
            let mut condition = json!({"type": key, "status": state, "reason": reason, "message": diagnostics[i].to_string(),
                "lastHeartbeatTime": now, "lastTransitionTime": now});
            if let Some(old) = conditions.iter_mut().find(|c| c["type"] == *key) {
                if old["status"] == state && old["lastTransitionTime"].is_string() {
                    condition["lastTransitionTime"] = old["lastTransitionTime"].clone();
                }
                *old = condition;
            } else {
                conditions.push(condition);
            }
        }
    }
}

pub(super) struct Monitor {
    host: Capacity,
    root: PathBuf,
    runtime: &'static str,
    reserves: Reservations,
    alarms: [Alarm; 3],
    external: Option<Vec<PathBuf>>,
}

impl Monitor {
    pub(super) fn new(info: &super::runtime::MachineInfo, root: &Path, runtime: &'static str, reserves: Reservations) -> Self {
        Self {
            host: Capacity {
                cpu: (info.cpus > 0).then(|| (info.cpus as u64).saturating_mul(1000)),
                memory: (info.memory > 0).then_some(info.memory as u64),
                storage: None,
            },
            root: root.to_owned(), runtime, reserves, alarms: Default::default(), external: None,
        }
    }

    pub(super) async fn discover_storage(&mut self, runtime: &NodeRuntime) {
        if let NodeRuntime::Cri(rt) = runtime {
            self.external = rt.storage_paths().await.ok();
        }
    }

    pub(super) fn sample(&mut self) -> Report {
        self.sample_after_exit(false)
    }

    fn sample_after_exit(&mut self, node_oom: bool) -> Report {
        let sample = Sample::read(self.host, &self.root, self.runtime, self.external.as_deref());
        self.observe(Sample { node_oom, ..sample })
    }

    fn observe(&mut self, sample: Sample) -> Report {
        let signals = sample.signals(self.reserves.eviction);
        let now = Instant::now();
        let pressure = std::array::from_fn(|i| self.alarms[i].observe(signals[i], now));
        Report { sample, reserves: self.reserves, pressure }
    }
}

#[derive(Default, Debug, Clone)]
pub(super) struct Workload {
    priority: i64,
    memory: u64,
    storage: u64,
    scratch: Vec<String>,
    storage_limits: Vec<(String, u64)>,
}

impl Workload {
    pub(super) fn of(pod: &Value, prepared: Option<&std::collections::HashMap<String, super::volumes::Prepared>>) -> Self {
        let spec = &pod["spec"];
        let bytes = |resource| (crate::kube::resources::resident(pod, resource, true) / 1000).clamp(0, u64::MAX as i128) as u64;
        let scratch = spec["volumes"].as_array().into_iter().flatten()
            .filter(|v| v["emptyDir"].is_object() && v["emptyDir"]["medium"] != "Memory")
            .filter_map(|v| match prepared?.get(v["name"].as_str()?)? {
                super::volumes::Prepared::Named { volume, .. } => Some(volume.clone()),
                _ => None,
            })
            .collect();
        let priority = spec["priority"].as_i64().unwrap_or_default();
        let mut storage_limits = Vec::new();
        // The agent runs API workloads. A user-supplied mirror annotation
        // alone cannot turn one into a static Pod exempt from eviction.
        if priority < 2_000_000_000 {
            let apps = spec["containers"].as_array().into_iter().flatten();
            let sidecars = spec["initContainers"].as_array().into_iter().flatten().filter(|c| c["restartPolicy"] == "Always");
            for c in apps.chain(sidecars) {
                if let Some(limit) = quantity::positive_units(&c["resources"]["limits"]["ephemeral-storage"])
                    && let Some(name) = c["name"].as_str()
                {
                    storage_limits.push((name.to_string(), limit as u64));
                }
            }
        }
        Self { priority, memory: bytes("memory"), storage: bytes("ephemeral-storage"), scratch, storage_limits }
    }

    fn rank(&self, resource: usize, usage: u64) -> (bool, std::cmp::Reverse<i64>, i128) {
        let requested = match resource { 0 => self.memory, 1 => self.storage, _ => 0 };
        (usage > requested, std::cmp::Reverse(self.priority), i128::from(usage) - i128::from(requested))
    }
}

/// A container limit is independent of node DiskPressure. Snapshot only
/// the relevant attempts and never hold the views lock during filesystem I/O.
pub(super) fn check_container_storage<R: PodRuntime>(agent: &Agent<R>, usage: impl Fn(&str) -> u64) {
    let mut checks = Vec::new();
    for (uid, view) in agent.views.lock().unwrap().iter() {
        if view.terminal || view.sandbox.is_none() { continue }
        for (name, limit) in &view.workload.storage_limits {
            if let Some((Some(id), _)) = view.containers.get(name)
                && agent.runtime().container_scheme(id) == "crun"
            {
                checks.push((uid.clone(), id.clone(), *limit));
            }
        }
    }
    for (uid, id, limit) in checks {
        let used = usage(&id);
        if used > limit {
            agent.tell(&uid, pod::PodMsg::StorageLimit { id, used, limit });
        }
    }
}

fn usage(agent: &Agent<NodeRuntime>, view: &PodView, resource: usize) -> u64 {
    let rt = agent.runtime();
    let mut total = 0u64;
    for (id, _) in view.containers.values() {
        let Some(id) = id else { continue };
        if resource == 1 {
            for log in rt.log_files(id) {
                if let Ok(m) = fs::metadata(log) {
                    total = total.saturating_add(m.blocks() * 512);
                }
            }
            if matches!(&**rt, NodeRuntime::Crun(_)) {
                let upper = agent.config.root_dir.join("crun/containers").join(id).join("upper");
                total = total.saturating_add(crate::obs::node::dir_size(&upper, 10_000));
            }
        } else if let Some(group) = rt.container_cgroup(id) {
            let file = if resource == 0 { "memory.current" } else { "pids.current" };
            total = total.saturating_add(number(group.join(file)).unwrap_or(0));
        }
    }
    if resource == 1 {
        for volume in &view.workload.scratch {
            if let Some(path) = rt.volume_path(volume) {
                total = total.saturating_add(crate::obs::node::dir_size(&path, 10_000));
            }
        }
    }
    total
}

async fn victim(agent: Arc<Agent<NodeRuntime>>, resource: usize) -> Option<String> {
    let views = agent.views.lock().unwrap().clone();
    let mut candidates = Vec::new();
    for (uid, view) in views {
        if view.terminal || view.sandbox.is_none() { continue }
        let mut used = 0u64;
        if resource == 0 && matches!(&*agent.rt, NodeRuntime::Cri(_)) {
            for (id, _) in view.containers.values() {
                if let Some(id) = id
                    && let Ok(Ok(Some((_, memory)))) = tokio::time::timeout(Duration::from_secs(1), agent.rt.stats(id)).await
                {
                    used = used.saturating_add(memory);
                }
            }
        }
        candidates.push((uid, view, used));
    }
    tokio::task::spawn_blocking(move || {
        candidates.into_iter().map(|(uid, view, runtime_usage)| {
            let used = runtime_usage.saturating_add(usage(&agent, &view, resource));
            (view.workload.rank(resource, used), uid)
        }).max().map(|(_, uid)| uid)
    }).await.ok().flatten()
}

async fn reclaim(agent: &Agent<NodeRuntime>, disk_floor: Option<u64>) {
    if let NodeRuntime::Crun(rt) = &*agent.rt {
        rt.gc(disk_floor).await;
    }
    let settings = agent.obs.lock().unwrap().0.clone();
    if let Some(settings) = settings {
        let archive = agent.config.root_dir.join("logs");
        let _ = tokio::task::spawn_blocking(move || {
            crate::obs::logs::sweep(&archive, Duration::from_secs(settings.log_retention_secs), settings.log_max_bytes)
        }).await;
    }
}

pub(super) async fn run(agent: Arc<Agent<NodeRuntime>>, mut monitor: Monitor) {
    let mut last_report = Instant::now();
    let mut reclaimed = [false; 3];
    let mut reported = BTreeMap::new();
    loop {
        tokio::time::sleep(INTERVAL).await;
        if last_report.elapsed() >= STABLE {
            monitor.discover_storage(&agent.rt).await;
        }
        let node_oom = matches!(&*agent.rt, NodeRuntime::Crun(rt) if rt.take_node_oom());
        let sample_agent = agent.clone();
        let Ok((next, report, counts, events)) = tokio::task::spawn_blocking(move || {
            let report = monitor.sample_after_exit(node_oom);
            if let NodeRuntime::Crun(rt) = &*sample_agent.rt {
                check_container_storage(&sample_agent, |id| rt.container_storage_bytes(id));
            }
            let mut events = Vec::new();
            let mut counts = BTreeMap::new();
            // Piggyback on the existing node sample. Leave the shim asleep
            // until the kernel signals a change to memory.events.
            if let NodeRuntime::Crun(rt) = &*sample_agent.rt
                && sample_agent.pod_events.load(std::sync::atomic::Ordering::Relaxed)
                && sample_agent.link().is_some()
            {
                let views: Vec<_> = sample_agent.views.lock().unwrap().iter()
                    .filter(|(_, v)| !v.terminal).map(|(uid, v)| (uid.clone(), v.clone())).collect();
                for (uid, view) in views {
                    for (name, (id, _)) in view.containers {
                        let Some(id) = id else { continue };
                        let previous = reported.get(&id).copied().unwrap_or(0);
                        let count = rt.oom_kills(&id).unwrap_or(previous);
                        if count > previous {
                            let message = format!("Container {name} cgroup recorded {} new OOM kill(s), {count} total", count - previous);
                            events.push((view.namespace.clone(), view.name.clone(), uid.clone(), message));
                        }
                        if count > 0 { counts.insert(id, count); }
                    }
                }
            } else {
                counts = reported;
            }
            (monitor, report, counts, events)
        }).await else { return };
        monitor = next;
        reported = counts;
        for (namespace, name, uid, message) in events {
            agent.pod_event(&namespace, &name, &uid, "Warning", "OOMKill", message).await;
        }
        let signals = report.sample.signals(report.reserves.eviction);
        let changed = agent.resources.lock().unwrap().replace(report.clone()).is_none_or(|old| {
            old.pressure != report.pressure || old.sample.capacity != report.sample.capacity
        });
        if (changed || node_oom || last_report.elapsed() >= STABLE)
            && let Some(link) = agent.link()
            && link.resource_reports.load(std::sync::atomic::Ordering::Acquire)
            && link.send(Message::NodeResources { report: Box::new(report) }).await
        {
            last_report = Instant::now();
        }
        // Only evict on a fresh low sample after reclamation. Never evict
        // during recovery, while data is unavailable or on hysteresis alone.
        let low = signals.map(|signal| signal == Signal::Low);
        let persistent = (0..3).find(|&i| low[i] && reclaimed[i]);
        if (0..3).any(|i| low[i] && !reclaimed[i]) {
            reclaim(&agent, low[1].then_some(monitor.reserves.eviction.storage)).await;
        } else if let Some(resource) = persistent
            && let Some(uid) = victim(agent.clone(), resource).await
        {
            agent.tell(&uid, pod::PodMsg::Evict(CONDITIONS[resource]));
        }
        reclaimed = low;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_ancestor_limits_and_subtracts_each_reserve_once() -> Result<()> {
        let root = tempfile::tempdir()?;
        let child = root.path().join("service");
        fs::create_dir(&child)?;
        fs::write(root.path().join("cpu.max"), "150000 100000")?;
        fs::write(root.path().join("memory.max"), "536870912")?;
        fs::write(root.path().join("memory.current"), "503316480")?;
        fs::write(child.join("cpu.max"), "max 100000")?;
        fs::write(child.join("memory.max"), "268435456")?;
        fs::write(child.join("memory.current"), "8388608")?;
        fs::write(child.join("pids.max"), "300")?;
        fs::write(child.join("pids.current"), "285")?;
        let mut sample = Sample {
            capacity: Capacity { cpu: Some(4000), memory: Some(1 << 30), storage: Some(1 << 30) },
            available_memory: Some(512 << 20), node_oom: false, available_pids: Some(500), disks: None,
        };
        sample.cgroup(&child);
        sample.cgroup(root.path());
        assert_eq!(sample.available_memory, Some(32 << 20));
        assert_eq!(sample.available_pids, Some(15));
        let reserves = Reservations::parse(&NodeIntegrationOptions {
            system_reserved: Some("cpu=0.1,memory=16Mi,ephemeral-storage=16Mi".into()),
            kube_reserved: Some("cpu=50m,memory=8Mi".into()),
            ..Default::default()
        })?;
        let mut report = Report { sample, reserves, pressure: [Some(false), None, Some(true)] };
        let mut status = json!({"capacity":{"example.com/device":"2"}, "conditions":[{"type":"Ready","status":"True"}]});
        report.apply(&mut status);
        report.apply(&mut status);
        assert_eq!(status["capacity"]["example.com/device"], "2");
        assert_eq!(status["capacity"]["cpu"], "1500m");
        assert_eq!(status["allocatable"]["cpu"], "1350m");
        assert_eq!(report.allocatable_cpu_milli(), Some(1350));
        assert_eq!(status["allocatable"]["memory"], (200 << 20).to_string());
        assert_eq!(status["allocatable"]["ephemeral-storage"], (944 << 20).to_string());
        assert_eq!(status["conditions"].as_array().unwrap().len(), 4);
        assert_eq!(status["conditions"][0]["status"], "True");
        assert_eq!(status["conditions"][2]["status"], "Unknown");
        assert_eq!(status["conditions"][3]["status"], "True");
        report.sample.capacity.storage = None;
        report.apply(&mut status);
        assert!(status["allocatable"].get("ephemeral-storage").is_none());
        assert!(status["capacity"].get("ephemeral-storage").is_none());
        Ok(())
    }

    #[test]
    fn shared_filesystem_is_counted_once_and_missing_paths_are_unknown() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert!(filesystems(root.path(), true, &[]).is_none());
        for name in ["crun/images", "crun/containers", "crun/volumes", "logs"] {
            fs::create_dir_all(root.path().join(name))?;
        }
        let disks = filesystems(root.path(), true, &[]).unwrap();
        assert_eq!(disks.len(), 1);
        assert!(image_pressure(root.path(), u64::MAX));
        for name in ["cri/logs", "cri/volumes"] {
            fs::create_dir_all(root.path().join(name))?;
        }
        let cri = |paths| Sample::read(Capacity::default(), root.path(), "containerd", paths);
        assert_eq!(cri(None).capacity.storage, None);
        assert_eq!(cri(None).signals(Reserve::default())[1], Signal::Unknown);
        let paths = [root.path().to_owned()];
        assert_eq!(cri(Some(&paths)).capacity.storage, Some(disks[0].bytes));
        assert_eq!(disks[0].bytes, crate::obs::node::statvfs(root.path()).unwrap().0);
        let remote = Sample::read(Capacity::default(), root.path(), "docker", None);
        assert_eq!(remote.signals(Reserve::default()), [Signal::Unknown; 3]);
        Ok(())
    }

    #[test]
    fn oom_is_a_fresh_low_signal_only_in_the_interval_it_occurred() {
        let mut monitor = Monitor {
            host: Default::default(), root: PathBuf::new(), runtime: "crun",
            reserves: Reservations::parse(&Default::default()).unwrap(),
            alarms: Default::default(), external: None,
        };
        let mut recovered = Sample { available_memory: Some(128 << 20), ..Default::default() };
        assert_eq!(monitor.observe(recovered.clone()).pressure[0], Some(false));
        recovered.node_oom = true;
        let report = monitor.observe(recovered.clone());
        assert_eq!(report.pressure[0], Some(true));
        assert_eq!(report.sample.available_memory, Some(128 << 20));
        assert_eq!(report.sample.signals(report.reserves.eviction)[0], Signal::Low);
        recovered.node_oom = false;
        let report = monitor.observe(recovered);
        assert_eq!(report.pressure[0], Some(true));
        assert_eq!(report.sample.signals(report.reserves.eviction)[0], Signal::Healthy);
    }

    #[test]
    fn pressure_on_any_signal_clears_only_after_sustained_recovery() {
        let reserve = Reserve { memory: 80, storage: 80, ..Default::default() };
        let mut sample = Sample {
            capacity: Capacity {storage: Some(1000), ..Default::default()},
            available_memory: Some(79), node_oom: false, available_pids: Some(31),
            disks: Some(vec![Space {bytes: 1000, available: 100, inodes: Some(1000), free_inodes: Some(19)}]),
        };
        assert_eq!(sample.signals(reserve), [Signal::Low; 3]);
        let disk = &mut sample.disks.as_mut().unwrap()[0];
        disk.free_inodes = Some(900);
        disk.available = 79;
        assert_eq!(sample.signals(reserve)[1], Signal::Low);
        let mut alarm = Alarm::default();
        let now = Instant::now();
        assert_eq!(alarm.observe(Signal::Unknown, now), None);
        assert_eq!(alarm.observe(Signal::Low, now), Some(true));
        assert_eq!(alarm.observe(Signal::Healthy, now), Some(true));
        assert_eq!(alarm.observe(signal(Some(99), 80), now + STABLE), Some(true));
        assert_eq!(alarm.observe(Signal::Unknown, now + STABLE), Some(true));
        assert_eq!(alarm.observe(signal(Some(100), 80), now + STABLE), Some(true));
        assert_eq!(alarm.observe(Signal::Healthy, now + STABLE * 2 - INTERVAL), Some(true));
        assert_eq!(alarm.observe(Signal::Healthy, now + STABLE * 2), Some(false));
    }

    #[test]
    fn unsupported_controls_and_bad_reservations_fail_validation() {
        use super::super::RuntimeChoice;
        for raw in ["cpu=-1", "memory=nonsense", "cpu=1,cpu=2", "unsupported=4Mi", ""] {
            assert!(Reserve::parse(Some(raw)).is_err(), "{raw}");
        }
        for name in ["scratch", "io", "pids"] {
            let options = NodeIntegrationOptions {required_node_limits: vec![name.into()], ..Default::default()};
            assert!(options.validate(RuntimeChoice::Docker).is_err());
            assert!(options.validate(RuntimeChoice::Cri).is_err());
            assert_eq!(options.validate(RuntimeChoice::Crun).is_ok(), name == "pids");
        }
    }

    #[test]
    fn container_storage_limits_include_only_apps_and_restartable_init_containers() {
        let container = |name| json!({"name":name,"resources":{"limits":{"ephemeral-storage":"5Mi"}}});
        let mut pod = json!({"spec":{
            "containers":[container("app"),{"name":"zero","resources":{"limits":{"ephemeral-storage":"0"}}}],
            "initContainers":[container("init"),container("sidecar")],
            "ephemeralContainers":[container("debug")]
        }});
        pod["metadata"]["annotations"]["kubernetes.io/config.mirror"] = json!("client-label");
        pod["spec"]["initContainers"][1]["restartPolicy"] = json!("Always");
        assert_eq!(Workload::of(&pod, None).storage_limits, [("app".into(), 5 << 20), ("sidecar".into(), 5 << 20)]);
        pod["spec"]["priority"] = json!(2_000_000_000);
        assert!(Workload::of(&pod, None).storage_limits.is_empty());
    }

    #[test]
    fn eviction_ranks_by_exceeding_request_then_priority_then_excess() {
        let pod = json!({"spec":{"priority":10, "containers":[{"resources":{"requests":{"memory":"64Mi","ephemeral-storage":"8Mi"}}}],
            "initContainers":[{"restartPolicy":"Always","resources":{"requests":{"memory":"16Mi"}}},
                              {"resources":{"requests":{"memory":"96Mi"}}}],"overhead":{"memory":"8Mi"}}});
        let high = Workload::of(&pod, None);
        assert_eq!(high.memory, 120 << 20);
        assert_eq!(high.storage, 8 << 20);
        let low = Workload { priority: 0, ..high.clone() };
        assert!(high.rank(0, 121 << 20) > low.rank(0, 120 << 20));
        assert!(low.rank(0, 121 << 20) > high.rank(0, 200 << 20));
        assert!(low.rank(1, 9 << 20) > low.rank(1, 8 << 20));
        assert!(low.rank(2, 10) > low.rank(2, 2));
    }
}
