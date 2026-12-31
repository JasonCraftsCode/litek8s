//! A daemonless pod runtime: crun runs the containers, litek8s does what
//! dockerd and containerd did around it.
//!
//! - Images: pulled for the host's platform into a content-addressed store
//!   and unpacked once per layer ([`image`]).
//! - Root filesystems: overlayfs with the image's layers as shared lower
//!   directories and a per-container upper directory ([`sys`]).
//! - Pod sandbox: no pause container. The pod's network and IPC namespaces
//!   are created on a thread and kept alive as bind mounts; a veth joins the
//!   `litek8s0` bridge ([`net`]). Every container of the pod joins them by
//!   path in its OCI bundle ([`spec`]).
//! - Lifecycle: one small shim process per container ([`shim`]) creates and
//!   starts it with crun, owns its output (CRI log files, [`logs`]) and its
//!   exit status, so containers and their exit codes survive an agent
//!   restart. The agent learns about exits from a pidfd per shim, after the
//!   workload cgroup is empty.
//!
//! State lives under `<node dir>/crun` (metadata, bundles, logs, volumes,
//! images, address reservations) and `/run/litek8s` (crun's state, the IPC
//! namespace files, console sockets); network namespaces are in /run/netns.

mod apparmor;
#[cfg(any(target_os = "linux", test))]
pub(super) mod attachment;
pub(super) mod beneath;
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
#[cfg_attr(not(all(target_os = "linux", target_arch = "x86_64")), allow(dead_code))]
pub(crate) mod guest;
pub(crate) mod image;
mod image_volume;
pub(crate) mod logs;
pub(crate) mod log_reader;
// The server reads MAX_FILES everywhere, but only sends Policy to microVM guests.
// The standalone shim compiles its own copy on every Linux architecture.
#[cfg_attr(not(all(target_os = "linux", target_arch = "x86_64")), allow(dead_code))]
pub(crate) mod log_policy;
#[cfg(test)]
#[allow(dead_code)]
mod log_writer;
#[cfg(test)]
#[allow(dead_code)]
mod shim_io;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod microvm_host;
pub(crate) mod net;
pub(crate) mod monitor;
mod monitor_lifecycle;
mod monitor_state;
mod pod_cgroup;
use monitor_state::{Launch, Monitor, Process};
#[cfg(target_os = "linux")]
mod shim_sys;
pub(crate) mod spec;
mod storage;
pub(crate) mod subpath;
pub(crate) mod sys;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::stream::{BoxStream, StreamExt};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::sync::{mpsc, watch};

use super::cni;
use super::runtime::{
    ByteStream, ContainerInfo, ContainerLimits, ContainerSpec, ResourceTarget, ExecSession, LABEL_HASH, LABEL_POD_UID, LogOptions, MachineInfo, MountSource, PodRuntime, RuntimeContainer, RuntimeContainerState,
    RuntimeHandlers, SandboxInfo, SandboxSpec,
};

const RUN_DIR: &str = "/run/litek8s";
const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const GUEST_ATTACH_SOCKET: &str = "attach.sock";
const CREATING_PREFIX: &str = ".creating-";
const CREATING_MARKER: &str = ".creating";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ContainerMeta {
    /// Persist stdin policy across agent restarts. Older attempts used close-on-EOF.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep_stdin_open: bool,
    #[serde(default, skip_serializing_if = "Monitor::legacy")]
    monitor: Monitor,
    id: String,
    name: String,
    labels: HashMap<String, String>,
    sandbox: String,
    image_id: String,
    /// cgroup path relative to the cgroup root.
    cgroup: String,
    /// The process spec, reused for exec.
    process: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pod_resources: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    applied_limits: Option<ContainerLimits>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    restarting_for_resize: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    resource_update_fields: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SandboxMeta {
    #[serde(default, skip_serializing_if = "Monitor::legacy")]
    monitor: Monitor,
    #[serde(skip)]
    pause_owner: Option<Process>,
    id: String,
    name: String,
    labels: HashMap<String, String>,
    hostname: String,
    ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ip_v6: Option<String>,
    /// Persisted before attaching a shared guest link, including during interrupted setup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared_guest_ip: Option<std::net::Ipv4Addr>,
    host_network: bool,
    #[serde(default)]
    host_ipc: bool,
    netns: Option<String>,
    ipc: String,
    host_ports: Vec<(u16, u16, String)>,
    /// The hostIP of each host port ("" for every address).
    #[serde(default)]
    host_port_ips: Vec<String>,
    /// (target in the old sandbox container, directory on the node) of the
    /// pod's runtime volumes.
    volumes: Vec<(String, String)>,
    stopped: bool,
    /// PID 1 of the pod's shared PID namespace (`shareProcessNamespace`),
    /// started with the first container that needs it.
    #[serde(default)]
    pause_pid: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cni: Option<cni::Attachment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExitRecord {
    error: Option<String>,
    exit_code: i64,
    finished_at: String,
    #[serde(default)]
    oom_killed: bool,
    // Older shims did not distinguish a container limit from a node OOM.
    oom_local: Option<bool>,
}

impl ExitRecord {
    fn node_oom(&self) -> bool {
        self.oom_killed && self.oom_local == Some(false)
    }
}

struct ContainerBundle<'a> {
    id: &'a str,
    dir: &'a Path,
    sandbox: &'a SandboxMeta,
    spec: &'a ContainerSpec,
    pid: spec::PidNamespace,
    image: &'a spec::ImageConfig,
    image_id: &'a str,
}

struct Exec {
    code: watch::Receiver<Option<i64>>,
    // Only the I/O streams own the terminal. Retaining an exit code for
    // inspection must not keep the master open.
    pty: std::sync::Weak<tokio::io::unix::AsyncFd<OwnedFd>>,
}

impl Exec {
    fn new(code: watch::Receiver<Option<i64>>, pty: Option<Arc<tokio::io::unix::AsyncFd<OwnedFd>>>) -> Self {
        Self { code, pty: pty.as_ref().map(Arc::downgrade).unwrap_or_default() }
    }
}

struct Inner {
    root: PathBuf,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    node_dir: Option<PathBuf>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    vm_image_lifecycle: Arc<tokio::sync::Mutex<()>>,
    cgroup_root: PathBuf,
    inventory: Mutex<()>,
    watching: Mutex<HashSet<String>>,
    crun: PathBuf,
    state_root: PathBuf,
    images: Option<Arc<image::ImageStore>>,
    ipam: Option<Mutex<net::Ipam>>,
    cni: Option<cni::Network>,
    subnet: Option<net::Subnet>,
    /// MTU of pod interfaces (lower on the WireGuard overlay).
    mtu: u32,
    node_oom: std::sync::atomic::AtomicBool,
    exits_tx: mpsc::UnboundedSender<String>,
    exits_rx: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    execs: Mutex<HashMap<String, Exec>>,
    /// Serializes changes to the hostPort chain.
    hostports: tokio::sync::Mutex<()>,
    /// The default AppArmor profile is loaded on this node.
    apparmor: bool,
    /// Test hook: the next this many CNI DEL calls fail after the sandbox
    /// has been marked stopped, the same way a plugin error does.
    #[cfg(test)]
    cni_delete_failures: Mutex<usize>,
}

#[derive(Clone)]
pub struct CrunPods {
    inner: Arc<Inner>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    microvm: Option<Arc<super::microvm::host::Host>>,
}

fn microvm_id(id: &str) -> bool {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    return super::microvm::host::owns_id(id);
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    id.starts_with("vm-")
}

macro_rules! dispatch_microvm {
    ($runtime:ident, $id:expr, $host:ident => $operation:expr) => {
        if microvm_id($id) {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            {
                let $host = $runtime.microvm.as_ref().context("microVM runtime is unavailable on this node")?;
                return $operation;
            }
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            bail!("microVM runtime is unavailable on this node");
        }
    };
}

fn validate_microvm_pod(pod: &Value) -> Result<()> {
    let spec = &pod["spec"];
    for field in ["hostNetwork", "hostPID", "hostIPC"] {
        anyhow::ensure!(spec[field] != true, "microVM runtime does not support spec.{field}");
    }
    anyhow::ensure!(spec["hostUsers"] != false, "microVM runtime does not support spec.hostUsers=false");
    anyhow::ensure!(spec["resourceClaims"].as_array().is_none_or(Vec::is_empty),
        "microVM runtime does not support spec.resourceClaims");
    anyhow::ensure!(spec["securityContext"]["sysctls"].as_array().is_none_or(Vec::is_empty),
        "microVM runtime does not support spec.securityContext.sysctls");
    let group = &spec["securityContext"]["fsGroup"];
    anyhow::ensure!(group.is_null() || group.as_u64().is_some_and(|gid| gid < u64::from(u32::MAX)),
        "microVM runtime requires a Linux GID in spec.securityContext.fsGroup");
    validate_microvm_security_context(&spec["securityContext"], "spec.securityContext")?;
    for (index, volume) in spec["volumes"].as_array().into_iter().flatten().enumerate() {
        super::volumes::validate_microvm_volume(index, volume)?;
    }
    // Debug containers are checked individually before start. A rejected
    // debug edit must not block app recovery after a guest crash.
    for field in ["initContainers", "containers"] {
        for (index, container) in spec[field].as_array().into_iter().flatten().enumerate() {
            let path = format!("spec.{field}[{index}]");
            validate_microvm_container(container, &path)?;
        }
    }
    Ok(())
}

pub(super) fn validate_microvm_container(container: &Value, path: &str) -> Result<()> {
    validate_microvm_security_context(&container["securityContext"], &format!("{path}.securityContext"))?;
    anyhow::ensure!(container["volumeDevices"].as_array().is_none_or(Vec::is_empty),
        "microVM runtime does not support {path}.volumeDevices");
    for (index, mount) in container["volumeMounts"].as_array().into_iter().flatten().enumerate() {
        anyhow::ensure!(mount["mountPropagation"].as_str().is_none_or(|value| value == "None"),
            "microVM runtime does not support {path}.volumeMounts[{index}].mountPropagation");
    }
    for kind in ["requests", "limits"] {
        if let Some(resources) = container["resources"][kind].as_object() {
            for name in resources.keys() {
                anyhow::ensure!(matches!(name.as_str(), "cpu" | "memory" | "ephemeral-storage"),
                    "microVM runtime does not support {path}.resources.{kind}[{name:?}]");
            }
        }
    }
    Ok(())
}

fn validate_microvm_security_context(context: &Value, path: &str) -> Result<()> {
    anyhow::ensure!(context["privileged"] != true, "microVM runtime does not support {path}.privileged");
    for field in ["appArmorProfile", "seLinuxOptions", "windowsOptions"] {
        anyhow::ensure!(context[field].is_null(), "microVM runtime does not support {path}.{field}");
    }
    anyhow::ensure!(context["seccompProfile"]["type"] != "Localhost",
        "microVM runtime does not support {path}.seccompProfile.type=Localhost");
    Ok(())
}

#[test]
fn rejected_debug_edits_do_not_block_microvm_recovery() -> Result<()> {
    for (container, field) in [
        (json!({"securityContext":{"seccompProfile":{"type":"Localhost"}}}), "seccompProfile.type=Localhost"),
        (json!({"volumeDevices": [{"name":"disk"}]}), "volumeDevices"),
    ] {
        validate_microvm_pod(&json!({"spec":{"ephemeralContainers":[container]}}))?;
        let error = validate_microvm_container(&container, "ephemeral container debug").unwrap_err();
        assert!(error.to_string().contains(field), "{error}");
    }
    Ok(())
}

#[test]
fn dedicated_microvm_rejects_unqualified_pod_fields() -> Result<()> {
    validate_microvm_pod(&json!({"spec": {
        "volumes": [
            {"name": "data", "persistentVolumeClaim": {"claimName": "local"}},
            {"name": "scratch", "emptyDir": {"medium": "Memory", "sizeLimit": "4Mi"}},
        ],
        "containers": [{"name": "app", "resources": {"limits": {"cpu": "1", "memory": "64Mi"}}}]
    }}))?;
    for (spec, field) in [
        (json!({"hostNetwork": true}), "spec.hostNetwork"),
        (json!({"hostIPC": true}), "spec.hostIPC"),
        (json!({"volumes": [{"name": "data", "nfs": {"server": "files", "path": "/data"}}]}), "spec.volumes[0].nfs"),
        (json!({"volumes": [{"name": "data", "emptyDir": {"medium": "HugePages"}}]}), "spec.volumes[0].emptyDir.medium"),
        (json!({"volumes": [{"name": "data", "emptyDir": {}, "secret": {"secretName": "token"}}]}), "spec.volumes[0]"),
        (json!({"volumes": [{"name": "../data", "emptyDir": {}}]}), "spec.volumes[0].name"),
        (json!({"volumes": [{"hostPath": {"path": "/var/lib"}}]}), "spec.volumes[0].hostPath"),
        (json!({"initContainers": [{"securityContext": {"privileged": true}}]}), "spec.initContainers[0].securityContext.privileged"),
        (json!({"containers": [{"volumeMounts": [{"mountPropagation": "Bidirectional"}]}]}), "spec.containers[0].volumeMounts[0].mountPropagation"),
        (json!({"containers": [{"resources": {"requests": {"example.com/device": "1"}}}]}), "spec.containers[0].resources.requests"),
    ] {
        let error = validate_microvm_pod(&json!({"spec": spec})).unwrap_err();
        assert!(error.to_string().contains(field), "{error}");
    }
    Ok(())
}

pub(crate) fn find_crun() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("LITEK8S_CRUN") {
        return Some(PathBuf::from(p));
    }
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/bin", "/usr/local/bin", "/usr/sbin"].map(PathBuf::from))
        .map(|d| d.join("crun"))
        .find(|p| p.is_file())
}

fn on_path(program: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(["/usr/sbin", "/sbin"].map(PathBuf::from)).any(|d| d.join(program).is_file())
}

/// Whether this machine can run pods with crun: Linux, root, cgroup v2,
/// crun, iproute2 and iptables.
pub fn available() -> std::result::Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("crun needs Linux".into());
    }
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return Err("the crun runtime needs root".into());
    }
    if !Path::new(CGROUP_ROOT).join("cgroup.controllers").exists() {
        return Err("the crun runtime needs cgroup v2".into());
    }
    if find_crun().is_none() {
        return Err("crun not found (install the crun package)".into());
    }
    for tool in ["ip", "iptables-restore"] {
        if !on_path(tool) {
            return Err(format!("{tool} not found"));
        }
    }
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn read_runtime_meta<T: serde::de::DeserializeOwned>(directory: &Path) -> Result<Option<T>> {
    let path = directory.join("meta.json");
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("invalid runtime metadata in {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !directory.try_exists()? => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn prepare_bundle<T: Serialize>(directory: &Path, prepare: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let parent = directory.parent().context("runtime bundle must have a parent directory")?;
    let staging = tempfile::Builder::new().prefix(CREATING_PREFIX).tempdir_in(parent)?.keep();
    let result = (|| {
        let meta = prepare(&staging)?;
        write_json(&staging.join("meta.json"), &meta)?;
        std::fs::rename(&staging, directory)?;
        if let Err(error) = File::open(parent).and_then(|file| file.sync_all()) {
            let _ = std::fs::remove_dir_all(directory);
            return Err(error.into());
        }
        Ok(meta)
    })();
    if result.is_err() && staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("runtime JSON path must have a parent directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    // An atomic rename prevents partial reads. Sync data before publishing the
    // name so a hard worker reboot cannot leave an empty metadata record.
    file.as_file().sync_all()?;
    file.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

async fn run_quiet(program: &str, args: &[&str], stdin: Option<&str>) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(if stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to run {program}"))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(input.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!("{program} {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

impl CrunPods {
    /// Set up the runtime under `node_dir`: directories, the bridge for the
    /// node's `pod_cidr` (a block of `cluster_cidr`) and its rules, and
    /// watches on containers that kept running while the agent was away.
    pub(super) async fn new(
        node_dir: &Path, pod_cidr: &str, cluster_cidr: &str, mtu: u32, cni: Option<cni::Network>, overlay_services: bool,
    ) -> Result<Self> {
        available().map_err(anyhow::Error::msg)?;
        let crun = find_crun().context("crun not found")?;
        if super::selinux::enabled() {
            let version = tokio::process::Command::new(&crun).arg("--version").output().await?;
            anyhow::ensure!(version.status.success() && String::from_utf8_lossy(&version.stdout)
                .split_whitespace().any(|flag| flag == "+SELINUX"), "this node requires crun built with SELinux");
        }
        let root = node_dir.join("crun");
        std::fs::create_dir_all(root.join("volumes"))?;
        let state_root = Self::prepare_execution_dirs(&root)?;
        let subnet = net::Subnet::parse(pod_cidr)?;
        let ipam = if cni.is_some() {
            None
        } else {
            let cluster = net::Subnet::parse(cluster_cidr)?;
            run_quiet("sh", &["-c", &net::bridge_commands(&subnet)], None).await.context("failed to set up the pod bridge")?;
            // Pods must reach the node's Services through the IPv4 policy
            // hooks, including on IPv6-enabled hosts.
            let _ = std::fs::write(format!("/proc/sys/net/ipv6/conf/{}/disable_ipv6", net::BRIDGE), "1");
            let filter = tokio::process::Command::new("iptables-save").args(["-t", "filter"]).output().await.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
            let legacy_netpol = filter.lines().any(|l| l.starts_with(&format!(":{} ", crate::kube::agent::netpol::CHAIN)));
            run_quiet("iptables-restore", &["--noflush"], Some(&net::base_rules(&subnet, &cluster, legacy_netpol, overlay_services))).await?;
            run_quiet("sh", &["-c", crate::kube::agent::netpol::HOOKS], None).await?;
            run_quiet("sh", &["-c", net::HOOKS], None).await?;
            Some(Mutex::new(net::Ipam::open(&root.join("ipam"), subnet)?))
        };
        let _ = std::fs::write("/proc/sys/net/ipv4/ip_forward", "1");
        let apparmor = apparmor::load(&root).await;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let pods = Self {
            inner: Arc::new(Inner {
                inventory: Mutex::new(()),
                watching: Default::default(),
                crun,
                cgroup_root: PathBuf::from(CGROUP_ROOT),
                state_root,
                images: Some(Arc::new(image::ImageStore::open(&root.join("images"))?)),
                ipam,
                cni,
                subnet: Some(subnet),
                mtu,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::new(HashMap::new()),
                hostports: tokio::sync::Mutex::new(()),
                apparmor,
                root,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: Some(node_dir.to_owned()),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                #[cfg(test)]
                cni_delete_failures: Mutex::new(0),
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        };
        let sandboxes = pods.sandboxes()?;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let vm_owners = if pods.inner.ipam.is_some() {
            super::microvm::ipam_owners(node_dir).context("read microVM address ownership before IPAM recovery")?
        } else {
            HashSet::new()
        };
        if let Some(ipam) = &pods.inner.ipam {
            let live: HashSet<String> = sandboxes.into_iter().map(|s| s.id).collect();
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            let live: HashSet<String> = live.into_iter().chain(vm_owners.iter().cloned()).collect();
            ipam.lock().unwrap().release_unless(&live);
        }
        pods.watch_existing_containers()?;
        if pods.inner.cni.is_none() {
            let _ = pods.sync_hostports().await;
        }
        let gc = pods.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(600)).await;
                gc.gc(None).await;
            }
        });
        Ok(pods)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) async fn with_microvm(mut self, host: Arc<super::microvm::host::Host>) -> Result<Self> {
        self.microvm = Some(host);
        self.sync_hostports().await?;
        Ok(self)
    }

    fn prepare_execution_dirs(root: &Path) -> Result<PathBuf> {
        for dir in ["containers", "sandboxes"] {
            std::fs::create_dir_all(root.join(dir))?;
        }
        let run = Path::new(RUN_DIR);
        for dir in ["crun", "console"] {
            std::fs::create_dir_all(run.join(dir))?;
        }
        sys::ensure_shared_dir(Path::new(net::NETNS_DIR))?;
        sys::ensure_shared_dir(&run.join("ipc"))?;
        Ok(run.join("crun"))
    }

    fn watch_existing_containers(&self) -> Result<()> {
        for meta in self.containers()? {
            let dir = self.container_dir(&meta.id);
            use monitor_lifecycle::Status;
            match monitor_lifecycle::status(&dir, &meta)? {
                Status::Published(owner) => self.watch_owner(meta, Some(owner))?,
                Status::Launching => self.watch_owner(meta, None)?,
                Status::Unowned if !matches!(self.container_running(&meta), Ok(false)) => {
                    self.watch_exit(meta.id.clone(), monitor_lifecycle::pid(&dir, &meta)?, self.workload_cgroup(&meta)?);
                }
                Status::Unowned => {}
            }
        }
        Ok(())
    }

    fn node_image_store(&self) -> Result<&Arc<image::ImageStore>> {
        self.inner.images.as_ref().context("the guest crun runtime receives images from the node")
    }

    /// The node's image store (shared with the Docker API, see `crate::docker`).
    pub(crate) fn image_store(&self) -> Arc<image::ImageStore> {
        self.node_image_store().expect("host crun image store").clone()
    }

    /// Where image archives are staged before [`Self::import_images`].
    pub fn image_staging_dir(&self) -> PathBuf {
        self.image_store().staging_dir()
    }

    /// Import the images of a `docker save`/OCI archive into the store.
    pub async fn import_images(&self, archive: PathBuf) -> Result<Vec<String>> {
        let images = self.node_image_store()?.clone();
        tokio::task::spawn_blocking(move || images.import_archive(&archive)).await?
    }

    fn container_dir(&self, id: &str) -> PathBuf {
        self.inner.root.join("containers").join(id)
    }

    fn sandbox_dir(&self, id: &str) -> PathBuf {
        self.inner.root.join("sandboxes").join(id)
    }

    /// Where logs of removed containers go: `<node dir>/logs`.
    fn log_archive(&self) -> PathBuf {
        self.inner.root.parent().unwrap_or(&self.inner.root).join("logs")
    }

    fn volume_dir(&self, name: &str) -> PathBuf {
        self.inner.root.join("volumes").join(name)
    }

    fn container_meta(&self, id: &str) -> Option<ContainerMeta> {
        if id.is_empty() || id.contains('/') {
            return None;
        }
        read_json(&self.container_dir(id).join("meta.json"))
    }

    fn sandbox_meta(&self, id: &str) -> Option<SandboxMeta> {
        if id.is_empty() || id.contains('/') {
            return None;
        }
        read_json(&self.sandbox_dir(id).join("meta.json"))
    }

    fn containers(&self) -> Result<Vec<ContainerMeta>> {
        let _inventory = self.inner.inventory.lock().unwrap();
        let mut records = Vec::new();
        for entry in std::fs::read_dir(self.inner.root.join("containers"))? {
            let path = entry?.path();
            if self.recover_prelaunch_container(&path)? {
                continue;
            }
            if let Some(record) = read_runtime_meta(&path)? {
                monitor_lifecycle::status(&path, &record)?;
                records.push(record);
            }
        }
        Ok(records)
    }

    fn sandboxes(&self) -> Result<Vec<SandboxMeta>> {
        let _inventory = self.inner.inventory.lock().unwrap();
        let mut records = Vec::new();
        for entry in std::fs::read_dir(self.inner.root.join("sandboxes"))? {
            let path = entry?.path();
            if self.recover_prelaunch_sandbox(&path)? {
                continue;
            }
            if let Some(mut record) = read_runtime_meta(&path)? {
                monitor_lifecycle::sandbox(&path, &mut record)?;
                records.push(record);
            }
        }
        Ok(records)
    }

    fn recover_prelaunch_sandbox(&self, dir: &Path) -> Result<bool> {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            return Ok(false);
        };
        if !name.starts_with(CREATING_PREFIX) {
            return Ok(false);
        }
        // Staging directories are renamed into place only after meta.json is
        // synced, before any tmpfs, IPAM, netns, or CNI side effects run.
        anyhow::ensure!(!sys::is_mount_point(&dir.join("shm")), "sandbox staging has a live mount at {}", dir.display());
        match std::fs::remove_dir_all(dir) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error).with_context(|| format!("removing interrupted sandbox staging {}", dir.display())),
        }
    }

    fn recover_prelaunch_container(&self, dir: &Path) -> Result<bool> {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            return Ok(false);
        };
        let is_staging = name.starts_with(CREATING_PREFIX);
        let marked = dir.join(CREATING_MARKER).try_exists()?;
        if !is_staging && !marked {
            return Ok(false);
        }
        // The marker precedes bundle setup and is removed before spawning
        // the shim. Preserve unexpected evidence of a launch.
        let id = name.strip_prefix(CREATING_PREFIX).unwrap_or(name);
        for file in ["monitor.json", "shim.pid", "init.pid", "crun.log", "exit.json", "started", "log", "log.1"] {
            anyhow::ensure!(!dir.join(file).try_exists()?, "launch artifact in {}", dir.display());
        }
        anyhow::ensure!(!self.inner.state_root.join(id).try_exists()?, "crun state exists for {id}");
        if dir.join("meta.json").try_exists()? {
            let meta: ContainerMeta = read_runtime_meta(dir)?.context("pre-launch metadata disappeared")?;
            // Older crun runtimes used random staging names independent of
            // the container ID. Their staged bundles never carried a marker.
            anyhow::ensure!(meta.id == id || (is_staging && !marked), "invalid pre-launch container ID in {}", dir.display());
            let cgroup = self.workload_cgroup(&meta)?;
            anyhow::ensure!(!self.inner.state_root.join(&meta.id).try_exists()?, "crun state exists for {}", meta.id);
            anyhow::ensure!(!cgroup_populated(&cgroup)?, "live cgroup for {}", meta.id);
        }
        self.discard_prelaunch_container(dir)
    }

    fn discard_prelaunch_container(&self, dir: &Path) -> Result<bool> {
        let rootfs = dir.join("rootfs");
        subpath::cleanup(dir)?;
        sys::unmount_image_volume(&dir.join(logs::RETAINED))?;
        sys::unmount(&rootfs);
        anyhow::ensure!(!sys::is_mount_point(&rootfs), "cannot unmount {}", rootfs.display());
        match std::fs::remove_dir_all(dir) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error).with_context(|| format!("removing interrupted container {}", dir.display())),
        }
    }

    fn read_container_meta_strict(&self, id: &str) -> Result<Option<ContainerMeta>> {
        let _inventory = self.inner.inventory.lock().unwrap();
        let dir = self.container_dir(id);
        if self.recover_prelaunch_container(&dir)? {
            return Ok(None);
        }
        let meta = read_runtime_meta(&dir)?;
        if let Some(record) = &meta {
            monitor_lifecycle::container(&dir, record)?;
        }
        Ok(meta)
    }

    fn read_sandbox_meta_strict(&self, id: &str) -> Result<Option<SandboxMeta>> {
        let _inventory = self.inner.inventory.lock().unwrap();
        let dir = self.sandbox_dir(id);
        if self.recover_prelaunch_sandbox(&dir)? {
            return Ok(None);
        }
        let mut meta = read_runtime_meta(&dir)?;
        if let Some(record) = &mut meta {
            monitor_lifecycle::sandbox(&dir, record)?;
        }
        Ok(meta)
    }

    #[cfg(any(target_os = "linux", test))]
    fn shim_pid(&self, id: &str) -> Option<i32> {
        monitor_lifecycle::pid(&self.container_dir(id), &self.container_meta(id)?).ok().flatten()
    }

    fn sandbox_running(meta: &SandboxMeta) -> bool {
        !meta.stopped
            && meta.cni.as_ref().is_none_or(|attachment| attachment.complete && meta.ip.is_some())
            && meta.netns.as_ref().is_none_or(|n| sys::is_ns_file(Path::new(n)))
            && sys::is_ns_file(Path::new(&meta.ipc))
            && (meta.pause_pid.is_none() || monitor_lifecycle::pause_live(meta).unwrap_or(false))
    }

    // A shared guest caps /litek8s at its workload budget. The shims and
    // namespace holders must still run when that budget is exhausted.
    fn shim_cgroup(&self, sandbox: Option<&SandboxMeta>) -> PathBuf {
        let shared = sandbox.is_some_and(|meta| meta.shared_guest_ip.is_some());
        self.cgroup_dir(if shared { "/litek8s-shims" } else { "/litek8s/shims" })
    }

    /// The pod's shared PID namespace, holding it with a `crun-pause`
    /// process the first time a container asks for it.
    async fn shared_pid_namespace(&self, meta: &mut SandboxMeta) -> Result<String> {
        let dir = self.sandbox_dir(&meta.id);
        let guard = monitor_lifecycle::lock(&dir)?;
        *meta = self.read_sandbox_meta_strict(&meta.id)?.context("missing sandbox")?;
        anyhow::ensure!(!meta.stopped, "sandbox is stopped");
        if let Some(pid) = meta.pause_pid {
            anyhow::ensure!(monitor_lifecycle::pause_live(meta)?, "shared PID namespace holder exited");
            return Ok(format!("/proc/{pid}/ns/pid"));
        }
        if meta.monitor.legacy() {
            meta.monitor = Monitor::CURRENT;
            write_json(&dir.join("meta.json"), meta)?;
        }
        let mut cmd = monitor::command()?;
        cmd.arg("crun-pause-v1").arg("--bundle").arg(&dir).arg("--shim-cgroup").arg(self.shim_cgroup(Some(meta)));
        let launch = Launch::Pause { sandbox: meta.id.clone() };
        let out = monitor_lifecycle::start(cmd, guard, launch)?.wait_with_output().await
            .context("failed to start the pod's PID namespace holder")?;
        let pid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse()
            .with_context(|| format!("crun-pause failed: {}", String::from_utf8_lossy(&out.stderr).trim()))?;
        monitor_lifecycle::sandbox(&dir, meta)?;
        anyhow::ensure!(out.status.success() && meta.pause_pid == Some(pid) && monitor_lifecycle::pause_live(meta)?,
            "shared PID namespace holder did not publish its owner");
        write_json(&dir.join("meta.json"), meta)?;
        Ok(format!("/proc/{pid}/ns/pid"))
    }

    /// Report exit once the shim and every process in the workload cgroup are gone.
    fn watch_exit(&self, id: String, pid: Option<i32>, cgroup: PathBuf) {
        let pods = self.clone();
        let exit_record = self.container_dir(&id).join("exit.json");
        tokio::spawn(async move {
            #[cfg(target_os = "linux")]
            if let Some(pid) = pid
                && let Ok(fd) = sys::watch_pid(pid)
            {
                let _ = fd.readable().await;
            }
            let mut next_kill = tokio::time::Instant::now();
            loop {
                if !pid.is_some_and(|pid| monitor_lifecycle::legacy(pid, Some(&id)).unwrap_or(true)) {
                    match cgroup_populated(&cgroup) {
                        Ok(false) => break,
                        Ok(true) if tokio::time::Instant::now() >= next_kill && read_json::<ExitRecord>(&exit_record).is_some() => {
                            // The shim recorded init's exit. Its descendants
                            // can outlive it, including in a shared PID namespace.
                            if kill_cgroup(&cgroup).is_err() {
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(1),
                                    pods.crun(&["kill", "--all", &id, "KILL"]),
                                ).await;
                            }
                            next_kill = tokio::time::Instant::now() + Duration::from_secs(1);
                        }
                        _ => {}
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // The kernel may have freed enough memory by the next sample
            // to hide this pressure spike. Only collect new exit events.
            if read_json::<ExitRecord>(&exit_record).is_some_and(|exit| exit.node_oom()) {
                pods.inner.node_oom.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            let _ = pods.inner.exits_tx.send(id);
        });
    }

    /// The guest controls its retained log files. Only read a small regular
    /// file, never follow a link or open a blocking pipe.
    pub(super) fn oom_kills(&self, id: &str) -> Option<u64> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let path = if microvm_id(id) {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            { self.microvm.as_ref()?.oom_record(id)? }
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            return None;
        } else {
            self.container_dir(id).join("oom.json")
        };
        let file = std::fs::OpenOptions::new().read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
        if !file.metadata().ok()?.is_file() { return None; }
        serde_json::from_reader::<_, Value>(file.take(512)).ok()?["oomKills"].as_u64()
    }

    pub(super) fn take_node_oom(&self) -> bool {
        self.inner.node_oom.swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    async fn crun(&self, args: &[&str]) -> Result<()> {
        let root = self.inner.state_root.to_string_lossy().to_string();
        let mut all = vec!["--root", root.as_str()];
        all.extend_from_slice(args);
        run_quiet(&self.inner.crun.to_string_lossy(), &all, None).await
    }

    fn container_running(&self, meta: &ContainerMeta) -> Result<bool> {
        if monitor_lifecycle::running(&self.container_dir(&meta.id), meta)? {
            return Ok(true);
        }
        // A dead shim can leave the workload (or its descendants) running.
        cgroup_populated(&self.workload_cgroup(meta)?)
    }

    async fn wait_stopped(&self, meta: &ContainerMeta, timeout: Duration) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let state = self.container_running(meta);
            if matches!(state, Ok(false)) {
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                return state.map(|_| false);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Reload the hostPort chain from the running sandboxes.
    pub(in crate::kube::agent) async fn sync_hostports(&self) -> Result<()> {
        let _held = self.inner.hostports.lock().await;
        let mut ports = Vec::new();
        for s in self.sandboxes()?.iter().filter(|s| Self::sandbox_running(s)) {
            if let Some(ip) = &s.ip {
                for (i, (container_port, host_port, proto)) in s.host_ports.iter().enumerate() {
                    let host_ip = s.host_port_ips.get(i).cloned().unwrap_or_default();
                    ports.push((*host_port, proto.clone(), ip.clone(), *container_port, host_ip));
                }
            }
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(node_dir) = &self.inner.node_dir {
            ports.extend(super::microvm::host::host_ports_at(node_dir)?);
        }
        run_quiet("iptables-restore", &["--noflush"], Some(&net::hostport_rules(&ports))).await
    }

    /// Release what a sandbox holds on the node (namespaces, address,
    /// shared memory); its directory stays until it is removed. Processes
    /// are marked stopped before CNI DEL. A failed DEL or IPAM release
    /// leaves that work pending: the stopped flag stays set, so a retry
    /// does not start the pause process or any container.
    async fn stop_sandbox(&self, meta: &mut SandboxMeta) -> Result<()> {
        let _guard = monitor_lifecycle::lock(&self.sandbox_dir(&meta.id))?;
        monitor_lifecycle::sandbox(&self.sandbox_dir(&meta.id), meta)?;
        monitor_lifecycle::stop_pause(meta)?;
        meta.pause_pid = None;
        if let Some(attachment) = &meta.cni {
            meta.stopped = true;
            write_json(&self.sandbox_dir(&meta.id).join("meta.json"), meta)?;
            #[cfg(test)]
            self.fail_injected_cni_delete()?;
            attachment.delete().await?;
            meta.cni = None;
        }
        if let Some(n) = &meta.netns {
            sys::remove_ns_file(Path::new(n));
        }
        sys::remove_ns_file(Path::new(&meta.ipc));
        sys::unmount(&self.sandbox_dir(&meta.id).join("shm"));
        if let Some(ipam) = &self.inner.ipam {
            ipam.lock().unwrap().release(&meta.id)?;
        }
        let had_ports = !meta.host_ports.is_empty() && !meta.stopped;
        meta.stopped = true;
        write_json(&self.sandbox_dir(&meta.id).join("meta.json"), meta)?;
        if had_ports && self.inner.cni.is_none() {
            let _ = self.sync_hostports().await;
        }
        Ok(())
    }

    #[cfg(test)]
    fn fail_injected_cni_delete(&self) -> Result<()> {
        let mut left = self.inner.cni_delete_failures.lock().unwrap();
        if *left > 0 {
            *left -= 1;
            bail!("CNI DEL failed");
        }
        Ok(())
    }

    fn gateway_ip(&self) -> Option<String> {
        match &self.inner.cni {
            Some(network) => Some(network.host_ip().to_owned()),
            None => self.inner.subnet.map(|subnet| subnet.gateway().to_string()),
        }
    }

    fn pod_files(spec: &SandboxSpec, dir: &Path, ip: Option<&str>, gateway: &str) -> Result<()> {
        let mut hosts = String::new();
        if spec.host_network {
            hosts.push_str(&std::fs::read_to_string("/etc/hosts").unwrap_or_default());
            if !hosts.ends_with('\n') && !hosts.is_empty() {
                hosts.push('\n');
            }
        } else {
            hosts.push_str("# Kubernetes-managed hosts file.\n127.0.0.1\tlocalhost\n::1\tlocalhost ip6-localhost ip6-loopback\n");
            hosts.push_str("fe00::0\tip6-localnet\nff00::0\tip6-mcastprefix\nff02::1\tip6-allnodes\nff02::2\tip6-allrouters\n");
            if let Some(ip) = ip {
                match &spec.fqdn {
                    None => hosts.push_str(&format!("{ip}\t{}\n", spec.hostname)),
                    Some(fqdn) => hosts.push_str(&format!("{ip}\t{fqdn}\t{}\n", spec.hostname)),
                }
            }
        }
        for entry in &spec.extra_hosts {
            if let Some((name, addr)) = entry.rsplit_once(':') {
                let addr = if addr == "host-gateway" { gateway } else { addr };
                hosts.push_str(&format!("{addr}\t{name}\n"));
            }
        }
        std::fs::write(dir.join("hosts"), hosts)?;
        let resolv = if spec.dns_servers.is_empty() && spec.dns_search.is_empty() {
            let host = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
            // systemd-resolved's stub address is not reachable from a pod.
            if host.contains("nameserver 127.0.0.53") && !spec.host_network {
                std::fs::read_to_string("/run/systemd/resolve/resolv.conf").unwrap_or(host)
            } else {
                host
            }
        } else {
            let mut r = String::new();
            for s in &spec.dns_servers {
                r.push_str(&format!("nameserver {s}\n"));
            }
            if spec.dns_servers.is_empty() {
                let host = std::fs::read_to_string("/run/systemd/resolve/resolv.conf")
                    .or_else(|_| std::fs::read_to_string("/etc/resolv.conf"))
                    .unwrap_or_default();
                for l in host.lines().filter(|l| l.starts_with("nameserver")) {
                    r.push_str(l);
                    r.push('\n');
                }
            }
            if !spec.dns_search.is_empty() {
                r.push_str(&format!("search {}\n", spec.dns_search.join(" ")));
            }
            if !spec.dns_options.is_empty() {
                r.push_str(&format!("options {}\n", spec.dns_options.join(" ")));
            }
            r
        };
        std::fs::write(dir.join("resolv.conf"), resolv)?;
        let hostname = if spec.host_network { std::fs::read_to_string("/etc/hostname").unwrap_or_default() } else { format!("{}\n", spec.hostname) };
        std::fs::write(dir.join("hostname"), hostname)?;
        Ok(())
    }

    pub(super) async fn gc(&self, disk_floor: Option<u64>) {
        let Some(images) = self.inner.images.clone() else { return };
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let lifecycle = self.vm_image_guard().await;
        let Ok(containers) = self.containers() else { return };
        let in_use: HashSet<String> = containers
            .into_iter()
            .filter_map(|m| m.image_id.split_once('@').map(|(_, d)| d.to_string()))
            .collect();
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let in_use = if let Some(node_dir) = &self.inner.node_dir {
            let Ok(vm_images) = super::microvm::host::image_ids(node_dir) else { return };
            in_use.into_iter().chain(vm_images).collect()
        } else {
            in_use
        };
        let _ = tokio::task::spawn_blocking(move || {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            let _lifecycle = lifecycle;
            images.gc(&in_use, disk_floor)
        }).await;
    }

    /// Pin named volume subPaths in the same bundle slots as hostPath and image mounts.
    fn resolve_mounts(&self, spec: &ContainerSpec, bundle: &Path) -> Result<Vec<spec::ResolvedMount>> {
        let mut out = Vec::new();
        for (index, m) in spec.mounts.iter().enumerate() {
            let (source, kind) = match &m.source {
                MountSource::Bind(path) => {
                    if std::fs::symlink_metadata(path).is_err() {
                        std::fs::create_dir_all(path).with_context(|| format!("failed to create {path}"))?;
                    }
                    (path.clone(), spec::MountKind::Bind)
                }
                MountSource::HostPath { path, subpath, .. } | MountSource::LocalMedia { path, subpath } => {
                    let source = match subpath {
                        Some(_) => subpath::target(bundle, index).to_string_lossy().into_owned(),
                        None => path.clone(),
                    };
                    let kind = if matches!(&m.source, MountSource::LocalMedia { .. }) {
                        spec::MountKind::LocalMedia
                    } else {
                        spec::MountKind::Bind
                    };
                    (source, kind)
                }
                MountSource::Nfs { path, noexec } => (path.clone(), spec::MountKind::Nfs { noexec: *noexec }),
                MountSource::ExistingBind(path) => {
                    std::fs::metadata(path).with_context(|| format!("device plugin bind source {path}"))?;
                    (path.clone(), spec::MountKind::Bind)
                }
                MountSource::Image { path, subpath } => {
                    anyhow::ensure!(sys::image_volume_ready(path)?, "image volume mount is unavailable at {}", path.display());
                    let source = match subpath {
                        Some(_) => subpath::target(bundle, index),
                        None => path.clone(),
                    };
                    (source.to_string_lossy().into_owned(), spec::MountKind::Image)
                }
                MountSource::Volume { name, subpath } => {
                    let volume = self.volume_dir(name);
                    std::fs::create_dir_all(&volume)?;
                    match subpath.as_deref().filter(|s| !s.is_empty()) {
                        None => (volume.to_string_lossy().to_string(), spec::MountKind::Bind),
                        Some(sub) => {
                            let opened = beneath::open(&volume, sub, true).context(subpath::SetupError)?;
                            let target = subpath::target(bundle, index);
                            std::fs::create_dir_all(target.parent().unwrap())?;
                            if opened.is_dir {
                                std::fs::create_dir(&target)?;
                            } else {
                                std::fs::File::create(&target)?;
                            }
                            sys::bind_fd(&opened.fd, &target).with_context(|| format!("failed to mount subPath {sub}"))?;
                            (target.to_string_lossy().to_string(), spec::MountKind::Bind)
                        }
                    }
                }
                MountSource::Tmpfs => (String::new(), spec::MountKind::Tmpfs),
                MountSource::GuestMemory { .. } => bail!("guest memory volumes require the microVM runtime"),
            };
            out.push(spec::ResolvedMount { source, target: m.target.clone(), kind, read_only: m.read_only, propagation: m.propagation });
        }
        Ok(out)
    }

    fn create_container(&self, id: &str, dir: &Path, sandbox: &SandboxMeta, spec: &ContainerSpec, pid: spec::PidNamespace) -> Result<ContainerMeta> {
        // If GC removed the image, the worker retries with the Pod's pull policy.
        let image = self.node_image_store()?.get(&spec.image).context("image is no longer in the local store")?;
        Self::mount_rootfs(&image, dir, &dir.join("rootfs"), spec.selinux.as_ref())?;
        self.configure_container(ContainerBundle {
            id, dir, sandbox, spec, pid, image: &image.config, image_id: &image.id,
        }, || self.resolve_mounts(spec, dir))
    }

    fn mount_rootfs(image: &image::Image, scratch: &Path, rootfs: &Path, labels: Option<&super::selinux::Labels>) -> Result<()> {
        let upper = scratch.join("upper");
        let work = scratch.join("work");
        for directory in [&upper, &work, rootfs] {
            std::fs::create_dir_all(directory)?;
        }
        let lowers: Vec<PathBuf> = image.layers.iter().rev().cloned().collect();
        let mut options = sys::overlay_options(&lowers, &upper, &work)?;
        if sys::in_user_namespace() {
            options.push_str(",userxattr");
        }
        if let Some(labels) = labels {
            options.push_str(&format!(",context=\"{}\"", labels.file));
        }
        sys::mount_overlay(rootfs, &options)
    }

    fn configure_container(
        &self, bundle: ContainerBundle<'_>, mounts: impl FnOnce() -> Result<Vec<spec::ResolvedMount>>,
    ) -> Result<ContainerMeta> {
        let ContainerBundle { id, dir, sandbox, spec, pid, image, image_id } = bundle;
        // Only consult regular files inside the image's own etc directory.
        let etc = |name: &str| {
            let directory = dir.join("rootfs/etc");
            if !std::fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir()) {
                return String::new();
            }
            let p = directory.join(name);
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_file() => std::fs::read_to_string(&p).unwrap_or_default(),
                _ => String::new(),
            }
        };
        let user_str = spec.user.clone().or_else(|| image.user.clone()).unwrap_or_default();
        let mut user = spec::resolve_user(&user_str, &etc("passwd"), &etc("group"))?;
        // runAsGroup also overrides the image's primary group when the Pod
        // keeps the image user instead of supplying runAsUser.
        if spec.supplemental_groups_policy.is_some() && let Some(group) = spec.run_as_group {
            user.gid = group.try_into().context("invalid runAsGroup")?;
        }
        // The image's passwd file names the uid here, so a named user is
        // checked too (the kubelet can only refuse those).
        if spec.run_as_non_root && user.uid == 0 {
            bail!("container has runAsNonRoot and image will run as root");
        }
        let sandbox_dir = self.sandbox_dir(&sandbox.id);
        let pod_uid = spec.labels.get(LABEL_POD_UID).cloned().unwrap_or_else(|| sandbox.id.clone());
        let cgroup = format!("/litek8s/pod{}/{id}", pod_uid.replace('-', "_"));
        let etc_files = ["hosts", "resolv.conf", "hostname"]
            .iter()
            .map(|f| (format!("/etc/{f}"), sandbox_dir.join(f).to_string_lossy().to_string()))
            .collect();
        let params = spec::BundleParams {
            spec,
            image,
            user,
            hostname: &sandbox.hostname,
            netns: sandbox.netns.clone(),
            ipcns: Some(if sandbox.host_ipc { "/proc/1/ns/ipc".into() } else { sandbox.ipc.clone() }),
            own_uts: !sandbox.host_network,
            pid,
            etc_files,
            shm: Some(if sandbox.host_ipc { "/dev/shm".into() } else { sandbox_dir.join("shm").to_string_lossy().to_string() }),
            mounts: mounts()?,
            cgroups_path: cgroup.clone(),
        };
        let mut config = spec::config(&params)?;
        for device in &spec.devices {
            super::cdi::apply_device_mapping(&mut config, device)?;
        }
        if !spec.annotations.is_empty() {
            config["annotations"] = json!(spec.annotations);
        }
        if !spec.cdi_devices.is_empty() {
            // Read now, not at startup: the vendor tool may have regenerated
            // the specs (a driver upgrade) since.
            super::cdi::Registry::load(&super::cdi::spec_dirs())
                .apply(&mut config, &spec.cdi_devices)
                .with_context(|| format!("CDI devices {}", spec.cdi_devices.join(", ")))?;
        }
        match spec.apparmor_profile.as_deref().filter(|_| !spec.privileged) {
            Some(crate::kube::agent::runtime::APPARMOR_DEFAULT) if !self.inner.apparmor => {}
            Some(profile) if !apparmor::enabled() => bail!("AppArmor profile {profile}: AppArmor is not enabled on this node"),
            Some(profile) => config["process"]["apparmorProfile"] = json!(profile),
            None => {}
        }
        std::fs::write(dir.join("config.json"), serde_json::to_vec(&config)?)?;
        Ok(ContainerMeta {
            keep_stdin_open: spec.stdin && !spec.stdin_once,
            monitor: Monitor::CURRENT,
            id: id.to_string(),
            name: spec.name.clone(),
            labels: spec.labels.clone(),
            sandbox: sandbox.id.clone(),
            image_id: image_id.to_owned(),
            cgroup,
            process: config["process"].clone(),
            pod_resources: spec.pod_resources.clone(),
            applied_limits: spec.pod_resources.as_ref().map(|_| ContainerLimits::from_spec(spec)),
            restarting_for_resize: false,
            resource_update_fields: Vec::new(),
        })
    }

    async fn launch_container(
        &self, id: &str, spec: &ContainerSpec, guest_sandbox: Option<&SandboxMeta>, policy: Option<[u64; 4]>,
        prepare: impl FnOnce(&Path) -> Result<ContainerMeta> + Send,
        prepare_mounts: impl FnOnce(&Path) -> Result<()> + Send,
    ) -> Result<String> {
        let dir = self.container_dir(id);
        let staging = self.inner.root.join("containers").join(format!("{CREATING_PREFIX}{id}"));
        // Verify the helper before acquiring any mounts. Keep all fallible
        // bundle preparation under .creating until the spawn is ready.
        let mut cmd = monitor::command()?;
        cmd.arg("crun-shim");
        if let Some(policy) = policy {
            cmd.arg("--log-policy").arg(serde_json::to_string(&policy)?);
        }
        let (meta, guard, launch) = {
            // A relist can run on another task during synchronous setup.
            let _inventory = self.inner.inventory.lock().unwrap();
            let prepared = (|| -> Result<(ContainerMeta, File, Launch)> {
                std::fs::create_dir_all(&staging)?;
                File::create_new(staging.join(CREATING_MARKER))?.sync_all()?;
                File::open(&staging)?.sync_all()?;
                std::fs::rename(&staging, &dir)?;
                File::open(dir.parent().unwrap())?.sync_all()?;
                let guard = monitor_lifecycle::lock(&dir)?;
                let meta = prepare(&dir)?;
                write_json(&dir.join("meta.json"), &meta)?;
                prepare_mounts(&dir)?;
                let launch = monitor_lifecycle::launch(&meta)?;
                // Publish committed metadata before spawning crun-shim.
                std::fs::remove_file(dir.join(CREATING_MARKER))?;
                if let Err(error) = guard.sync_all() {
                    self.discard_prelaunch_container(&dir)?;
                    return Err(error.into());
                }
                Ok((meta, guard, launch))
            })();
            if prepared.is_err() {
                let _ = self.recover_prelaunch_container(&dir);
                let _ = self.recover_prelaunch_container(&staging);
            }
            prepared?
        };
        cmd.args(["--monitor-id", id, "--bundle"])
            .arg(&dir)
            .arg("--crun")
            .arg(&self.inner.crun)
            .arg("--root")
            .arg(&self.inner.state_root)
            .arg("--shim-cgroup")
            .arg(self.shim_cgroup(guest_sandbox))
            .arg("--cgroup")
            .arg(self.cgroup_dir(&meta.cgroup));
        if spec.tty {
            cmd.arg("--tty").arg("--console").arg(Self::console_path(&id[..16]));
        }
        if spec.stdin {
            cmd.arg("--stdin");
        }
        let socket = if guest_sandbox.is_some() { dir.join(GUEST_ATTACH_SOCKET) } else { Self::attach_socket(id) };
        cmd.arg("--attach").arg(socket);
        if spec.stdin_once {
            cmd.arg("--stdin-once");
        }
        let launch = async {
            Ok::<_, anyhow::Error>(monitor_lifecycle::start(cmd, guard, launch)?.wait_with_output().await?)
        };
        let out = match launch.await.context("failed to start the container shim") {
            Ok(out) => out,
            Err(error) => {
                self.remove(id).await?;
                return Err(error);
            }
        };
        if !out.status.success() {
            // A failed launch can still leave descendants and logs behind.
            self.remove(id).await?;
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        let owner = monitor_lifecycle::container(&dir, &meta)?.context("shim did not publish a monitor owner")?;
        self.watch_owner(meta, Some(owner))?;
        Ok(id.to_owned())
    }

    // A node data path can exceed the Unix socket path limit.
    fn attach_socket(id: &str) -> PathBuf {
        Self::console_path(&format!("attach-{id}"))
    }

    fn console_path(name: &str) -> PathBuf {
        Path::new(RUN_DIR).join("console").join(format!("{name}.sock"))
    }

    fn exec_command(&self, meta: &ContainerMeta, exec_id: &str, command: Vec<String>, tty: bool)
        -> Result<(tokio::process::Command, tempfile::TempPath)>
    {
        let dir = self.container_dir(&meta.id);
        anyhow::ensure!(monitor_lifecycle::pid(&dir, meta)?.is_some(), "container {} is not running", meta.name);
        let mut process = meta.process.clone();
        process["args"] = json!(command);
        process["terminal"] = json!(tty);
        let file = tempfile::TempPath::try_from_path(dir.join(format!("exec-{exec_id}.json")))?;
        std::fs::write(&file, serde_json::to_vec(&process)?).context("write crun exec process")?;
        let mut cmd = tokio::process::Command::new(&self.inner.crun);
        cmd.arg("--root").arg(&self.inner.state_root).arg("exec").arg("--process").arg(&file);
        Ok((cmd, file))
    }

    fn cgroup_dir(&self, rel: &str) -> PathBuf {
        self.inner.cgroup_root.join(rel.trim_start_matches('/'))
    }

    fn workload_cgroup(&self, meta: &ContainerMeta) -> Result<PathBuf> {
        let pod = meta.labels.get(LABEL_POD_UID).unwrap_or(&meta.sandbox);
        anyhow::ensure!(
            !pod.is_empty() && !pod.contains('/') && !meta.id.is_empty()
                && !meta.id.contains('/') && !matches!(meta.id.as_str(), "." | "..")
                && meta.cgroup == format!("/litek8s/pod{}/{}", pod.replace('-', "_"), meta.id),
            "invalid workload cgroup for container {}", meta.id,
        );
        Ok(self.cgroup_dir(&meta.cgroup))
    }
}

fn resize_settings(actual: ResourceTarget<'_>, desired: ResourceTarget<'_>, interrupted: &[String]) -> Value {
    let settings = |target: ResourceTarget<'_>| {
        spec::workload_resources(Some(target.limits.memory), Some(target.limits.nano_cpus),
            Some(target.limits.cpu_request(target.declared)))
    };
    let old = settings(actual);
    let new = settings(desired);
    let mut result = json!({});
    let retry_cpu = interrupted.iter().any(|field| field == "cpu");
    if old["cpu"] != new["cpu"] || retry_cpu {
        let mut cpu = new["cpu"].as_object().cloned().unwrap_or_default();
        if !cpu.contains_key("quota") && (retry_cpu || old["cpu"].get("quota").is_some()) {
            cpu.insert("quota".into(), json!(-1));
            cpu.insert("period".into(), json!(100_000));
        }
        result["cpu"] = Value::Object(cpu);
    }
    if old["memory"] != new["memory"] || interrupted.iter().any(|field| field == "memory") {
        result["memory"] = if new["memory"].is_null() { json!({"limit": -1, "swap": -1}) } else { new["memory"].clone() };
    }
    result
}

fn check_memory_resize(cgroup: &Path, limit: i64) -> Result<()> {
    let current_max = std::fs::read_to_string(cgroup.join("memory.max")).context("read container memory.max")?;
    if current_max.trim() == "max" || current_max.trim().parse::<i64>()? > limit {
        let usage: i64 = std::fs::read_to_string(cgroup.join("memory.current"))
            .context("read container memory.current")?.trim().parse()?;
        anyhow::ensure!(usage < limit, "memory limit ({limit}) below current usage ({usage})");
    }
    Ok(())
}

#[cfg(test)]
fn declared_target(declared: &Value) -> ResourceTarget<'_> {
    ResourceTarget { declared, limits: ContainerLimits::resolve(declared, &Value::Null) }
}

#[cfg(test)]
#[test]
fn pod_resize_cgroup_settings_handle_equivalence_and_memory_usage() -> Result<()> {
    let resize_settings = |old: &Value, new: &Value, fields: &[String]| {
        resize_settings(declared_target(old), declared_target(new), fields)
    };
    let cpu = |req, limit| json!({"requests":{"cpu":req}, "limits":{"cpu":limit}});
    // Both configurations hit the minimum effective quota.
    assert_eq!(resize_settings(&cpu("2m", "10m"), &cpu("1m", "5m"), &[]), json!({}));
    assert_eq!(resize_settings(&json!({"requests":{"cpu":"250m"}}), &json!({}), &[]), json!({"cpu":{"shares":2}}));
    assert_eq!(resize_settings(&json!({}), &json!({"requests":{"cpu":"1m"}}), &[]), json!({}));
    let desired = json!({"requests":{"cpu":"250m"}, "limits":{"cpu":"500m", "memory":"32Mi"}});
    let settings = resize_settings(&json!({}), &desired, &[]);
    assert_eq!(settings, json!({
        "cpu": {"period": 100_000, "quota": 50_000, "shares": 256},
        "memory": {"limit": 33_554_432, "swap": 33_554_432},
    }));
    assert_eq!(resize_settings(&desired, &desired, &["memory".into()]),
        json!({"memory": {"limit": 33_554_432, "swap": 33_554_432}}));
    let work = tempfile::tempdir()?;
    std::fs::write(work.path().join("memory.max"), "max\n")?;
    std::fs::write(work.path().join("memory.current"), "33554432\n")?;
    assert!(check_memory_resize(work.path(), 33_554_432).is_err());
    assert!(check_memory_resize(work.path(), 64 * 1024 * 1024).is_ok());
    std::fs::write(work.path().join("memory.max"), "33554432\n")?;
    assert!(check_memory_resize(work.path(), 33_554_432).is_ok(), "a committed kernel limit is idempotent");
    Ok(())
}

fn kill_cgroup(dir: &Path) -> std::io::Result<()> {
    use std::io::Write;
    // Opening without create also works with the kernel's control file.
    std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("cgroup.kill"))?
        .write_all(b"1")
}

fn cgroup_populated(dir: &Path) -> Result<bool> {
    let path = dir.join("cgroup.events");
    match std::fs::read_to_string(&path) {
        Ok(events) => match events.lines().find_map(|line| line.strip_prefix("populated ")) {
            Some("0") => Ok(false),
            Some("1") => Ok(true),
            _ => bail!("invalid population state in {}", path.display()),
        },
        // A populated cgroup cannot be removed from the hierarchy.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !dir.try_exists()? => Ok(false),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn read_stream<R: AsyncRead + Unpin + Send + 'static>(reader: R, channel: u8) -> ByteStream {
    futures_util::stream::unfold(Some(reader), move |state| async move {
        let mut r = state?;
        let mut buf = vec![0u8; 32 * 1024];
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok((channel, Bytes::from(buf))), Some(r)))
            }
        }
    })
    .boxed()
}

/// The write side of an exec's pty.
struct PtyWriter(Arc<tokio::io::unix::AsyncFd<OwnedFd>>);

impl AsyncWrite for PtyWriter {
    fn poll_write(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
        use std::os::fd::AsRawFd;
        loop {
            let mut guard = std::task::ready!(self.0.poll_write_ready(cx))?;
            // SAFETY: writing from the caller's buffer to our fd.
            match guard.try_io(|fd| {
                let n = unsafe { libc::write(fd.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
                if n < 0 { Err(std::io::Error::last_os_error()) } else { Ok(n as usize) }
            }) {
                Ok(result) => return std::task::Poll::Ready(result),
                Err(_would_block) => continue,
            }
        }
    }

    fn poll_flush(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        // End of input on a terminal is ^D.
        use std::os::fd::AsRawFd;
        // SAFETY: one byte from a static buffer.
        unsafe { libc::write(self.0.as_raw_fd(), [4u8].as_ptr().cast(), 1) };
        std::task::Poll::Ready(Ok(()))
    }
}

fn pty_output(fd: Arc<tokio::io::unix::AsyncFd<OwnedFd>>) -> ByteStream {
    use std::os::fd::AsRawFd;
    futures_util::stream::unfold(fd, |fd| async move {
        loop {
            let mut guard = fd.readable().await.ok()?;
            let mut buf = vec![0u8; 32 * 1024];
            // SAFETY: reading into our buffer.
            match guard.try_io(|f| {
                let n = unsafe { libc::read(f.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 { Err(std::io::Error::last_os_error()) } else { Ok(n as usize) }
            }) {
                // EIO: the other side of the terminal closed.
                Ok(Ok(0)) | Ok(Err(_)) => return None,
                Ok(Ok(n)) => {
                    buf.truncate(n);
                    return Some((Ok((1u8, Bytes::from(buf))), fd));
                }
                Err(_would_block) => continue,
            }
        }
    })
    .boxed()
}

#[cfg(any(target_os = "linux", test))]
fn exec_parent(stat: &[u8]) -> Option<i32> {
    // The comm field can contain spaces, parentheses and non-UTF-8 bytes.
    let end = stat.iter().rposition(|b| *b == b')')?;
    let tail = std::str::from_utf8(&stat[end + 1..]).ok()?;
    tail.split_ascii_whitespace().nth(1)?.parse().ok()
}

#[cfg(target_os = "linux")]
fn kill_exec_tree(pid: i32, launcher: i32) {
    use std::os::fd::AsRawFd;

    fn pin_child(pid: i32, parent: i32) -> Option<OwnedFd> {
        if pid <= 1 {
            return None;
        }
        let fd = sys::pidfd_open(pid).ok()?;
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        (exec_parent(&stat) == Some(parent)).then_some(fd)
    }

    fn signal(fd: &OwnedFd, sig: i32) -> bool {
        // SAFETY: fd remains open for the syscall and no siginfo is supplied.
        unsafe {
            libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), sig, std::ptr::null::<libc::siginfo_t>(), 0) == 0
        }
    }

    // The launcher is unreaped. Pin and verify every edge below it, even
    // when the exec or one of its children has started a new session.
    let Some(root) = pin_child(pid, launcher) else { return };
    let mut tree = vec![(pid, root)];
    let mut next = 0;
    while next < tree.len() {
        let index = next;
        next += 1;
        let parent = tree[index].0;
        // Quiesce forking while inspecting all threads' child lists.
        if !signal(&tree[index].1, libc::SIGSTOP) {
            continue;
        }
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{parent}/task")) else { continue };
        for task in tasks.flatten() {
            let Ok(children) = std::fs::read_to_string(task.path().join("children")) else { continue };
            for pid in children.split_ascii_whitespace().filter_map(|s| s.parse().ok()) {
                if let Some(child) = pin_child(pid, parent)
                    // The numeric parent PID must still belong to our pinned process.
                    && signal(&tree[index].1, 0)
                {
                    tree.push((pid, child));
                }
            }
        }
    }
    for (_, fd) in tree.iter().rev() {
        signal(fd, libc::SIGKILL);
    }
}

/// A probe owns its launcher through waitpid, including if an outer hook
/// deadline or a worker shutdown cancels the future.
struct ExecProbe {
    child: tokio::process::Child,
    #[cfg(target_os = "linux")]
    pid_file: tempfile::TempPath,
}

impl ExecProbe {
    fn spawn(mut cmd: tokio::process::Command, id: &str, _process_file: &Path) -> Result<Self> {
        #[cfg(target_os = "linux")]
        let pid_file = {
            let path = tempfile::TempPath::try_from_path(_process_file.with_extension("pid"))?;
            cmd.arg("--pid-file").arg(&path);
            path
        };
        let child = cmd.arg(id).process_group(0).kill_on_drop(true).spawn().context("start crun exec probe")?;
        Ok(Self {
            child,
            #[cfg(target_os = "linux")]
            pid_file,
        })
    }

    fn kill(&mut self) {
        let Some(launcher) = self.child.id() else { return };
        #[cfg(target_os = "linux")]
        self.kill_exec_process(launcher);
        // SAFETY: the unreaped launcher leads a private process group.
        unsafe { libc::kill(-(launcher as i32), libc::SIGKILL) };
        let _ = self.child.start_kill();
    }

    #[cfg(target_os = "linux")]
    fn kill_exec_process(&self, launcher: u32) {
        let Some(pid) = std::fs::read_to_string(&self.pid_file).ok()
            .and_then(|raw| raw.trim().parse().ok())
        else { return };
        kill_exec_tree(pid, launcher as i32);
    }

    async fn wait(&mut self, timeout: Duration) -> Result<bool> {
        match tokio::time::timeout(timeout, self.child.wait()).await {
            Ok(status) => Ok(status.context("wait for crun exec probe")?.success()),
            Err(_) => {
                self.kill();
                self.child.wait().await.context("reap timed-out crun exec probe")?;
                Ok(false)
            }
        }
    }
}

impl Drop for ExecProbe {
    fn drop(&mut self) {
        self.kill();
    }
}

impl PodRuntime for CrunPods {
    fn runtime_handlers(&self) -> RuntimeHandlers {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if self.microvm.is_some() {
            return RuntimeHandlers::CrunWithMicrovm;
        }
        RuntimeHandlers::Builtin("crun")
    }

    fn scheme(&self) -> &'static str {
        "crun"
    }

    fn container_scheme(&self, id: &str) -> &'static str {
        if microvm_id(id) { "microvm" } else { "crun" }
    }

    fn validate_runtime_pod(&self, pod: &Value, handler: &str) -> Result<()> {
        anyhow::ensure!(crate::kube::microvm_shared::dedicated(pod) == (handler == "microvm"),
            "the dedicated microVM RuntimeClass handler has changed since Pod admission");
        if matches!(handler, "microvm" | "microvm-shared") {
            validate_microvm_pod(pod)?;
        }
        Ok(())
    }

    fn validate_pod(&self, pod: &Value) -> Result<()> {
        if self.inner.cni.is_some() {
            let sysctls = pod.pointer("/spec/securityContext/sysctls").and_then(Value::as_array);
            anyhow::ensure!(!sysctls.into_iter().flatten().any(|sysctl| {
                sysctl["name"].as_str().is_some_and(|name| name.replace('/', ".").starts_with("net.ipv6."))
            }), "the crun CNI profile supports only IPv4 Pod networking");
        }
        Ok(())
    }

    fn writes_pod_files(&self) -> bool {
        true
    }

    fn network_policy(&self, _node: &str) -> Option<crate::kube::agent::netpol::Target> {
        (self.inner.subnet.is_some() && self.inner.cni.is_none()).then_some(crate::kube::agent::netpol::Target::Node)
    }

    fn reports_runtime_health(&self) -> bool {
        self.inner.cni.is_some()
    }

    fn microvm_health(&self) -> Option<Result<()>> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(host) = &self.microvm {
            return Some(host.health());
        }
        None
    }

    fn shared_reservations(&self) -> Result<crate::kube::microvm_shared::Reservations> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(host) = &self.microvm {
            return host.shared_reservations();
        }
        Ok(Default::default())
    }

    async fn runtime_health(&self) -> Result<()> {
        match &self.inner.cni {
            Some(network) => network.health(),
            None => Ok(()),
        }
    }

    async fn machine(&self) -> Result<MachineInfo> {
        let version = tokio::process::Command::new(&self.inner.crun)
            .arg("--version")
            .output()
            .await
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.lines().next().map(|l| l.trim_start_matches("crun version ").trim().to_string()))
            .unwrap_or_default();
        Ok(super::runtime::linux_machine_info(format!("crun://{version}")))
    }

    fn cached_image_digests(&self, image: &str) -> Option<(String, String)> {
        self.node_image_store().ok()?.cached_image_digests(image)
    }

    async fn has_image(&self, image: &str) -> Result<bool> {
        Ok(self.node_image_store()?.get(image).is_some())
    }

    async fn pull_image(&self, image: &str, always: bool, auth: Option<(String, String)>) -> Result<()> {
        // Make room first (a no-op below the GC threshold), and again after:
        // a pull that failed for lack of space must not wait 10 minutes.
        self.gc(None).await;
        let result = self.node_image_store()?.pull_with(image, &image::PullOptions { always, auth, ..Default::default() }).await;
        let pods = self.clone();
        tokio::spawn(async move { pods.gc(None).await });
        result.map(|_| ())
    }

    async fn prepare_image_volume(&self, uid: &str, name: &str, image: &str, policy: super::ImagePullPolicy, auth: Option<(String, String)>) -> Result<PathBuf> {
        image_volume::prepare(self.node_image_store()?, uid, name, image, policy, auth).await
    }

    fn remove_pod_image_volumes(&self, uid: &str) -> Result<()> {
        image_volume::remove_pod(&self.node_image_store()?.volume_dir(), uid)
    }

    fn prune_pod_files(&self, keep: impl Fn(&str) -> bool) {
        if let Some(images) = &self.inner.images
            && let Err(error) = image_volume::prune_pods(&images.volume_dir(), keep)
        {
            eprintln!("node-agent: scanning orphaned image volumes: {error:#}");
        }
    }

    async fn ensure_volume(&self, name: &str, labels: HashMap<String, String>) -> Result<bool> {
        let dir = self.volume_dir(name);
        let label_path = self.inner.root.join("volumes").join(format!("{name}.labels"));
        // Only the creator publishes labels. In particular, a process Pod
        // must not reuse a legacy short-name emptyDir owned by a VM Pod.
        let fresh = match std::fs::create_dir(&dir) {
            Ok(()) => {
                if let Err(error) = write_json(&label_path, &labels) {
                    let _ = std::fs::remove_dir(&dir);
                    return Err(error);
                }
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                anyhow::ensure!(dir.symlink_metadata()?.is_dir(), "invalid volume directory {name}");
                if let Some(uid) = labels.get(LABEL_POD_UID) {
                    let existing: HashMap<String, String> = read_json(&label_path)
                        .with_context(|| format!("cannot verify ownership of scratch volume {name}"))?;
                    anyhow::ensure!(existing.get(LABEL_POD_UID) == Some(uid), "scratch volume {name} belongs to another Pod");
                    if labels.contains_key(super::runtime::LABEL_EMPTY_DIR_PUBLISH) && !existing.contains_key(super::runtime::LABEL_EMPTY_DIR_PUBLISH) {
                        write_json(&label_path, &labels)?;
                    }
                }
                false
            }
            Err(error) => return Err(error).with_context(|| format!("failed to create volume {name}")),
        };
        // `medium: Memory`: a tmpfs, mounted again if it went (a reboot).
        super::runtime::prepare_native_volume(&dir, &labels).with_context(|| format!("volume {name}"))?;
        Ok(fresh)
    }

    async fn remove_volume(&self, name: &str) -> Result<()> {
        if name.is_empty() || name.contains('/') {
            return Ok(());
        }
        let dir = self.volume_dir(name);
        #[cfg(target_os = "linux")]
        super::runtime::unpublish_empty_dir(&dir, name)?;
        // Serialize PV reclaim with guest launch, export publication and
        // teardown, including recovery after the Pod has left the API.
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let _vm_guard = match &self.microvm {
            Some(host) if name.starts_with("litek8s-pv-") => Some(host.volume_reclaim_guard(name).await?),
            _ => None,
        };
        if name.starts_with("litek8s-pv-") && self.sandboxes()?.iter().any(|sandbox| {
            !sandbox.stopped && sandbox.volumes.iter().any(|(_, path)| Path::new(path) == dir)
        }) {
            bail!("volume {name} is still in use");
        }
        if dir.exists() {
            if sys::is_mount_point(&dir) {
                sys::unmount(&dir);
            }
            std::fs::remove_dir_all(&dir).with_context(|| format!("failed to remove volume {name}"))?;
        }
        let _ = std::fs::remove_file(self.inner.root.join("volumes").join(format!("{name}.labels")));
        Ok(())
    }

    async fn list_volumes(&self, label: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(self.inner.root.join("volumes"))?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(volume) = name.strip_suffix(".labels") {
                let labels: HashMap<String, String> = read_json(&e.path()).unwrap_or_default();
                let hit = match label.split_once('=') {
                    Some((k, v)) => labels.get(k).is_some_and(|x| x == v),
                    None => labels.contains_key(label),
                };
                if hit {
                    out.push(volume.to_string());
                }
            }
        }
        Ok(out)
    }

    async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        if matches!(spec.runtime_handler.as_str(), "microvm" | "microvm-shared") {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            {
                let host = self.microvm.as_ref().context("microVM runtime is unavailable on this node")?;
                let sandbox = host.run_sandbox(spec).await?;
                self.sync_hostports().await?;
                return Ok(sandbox);
            }
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            bail!("microVM runtime is unavailable on this node");
        }
        anyhow::ensure!(matches!(spec.runtime_handler.as_str(), "" | "crun"), "unknown crun handler {:?}", spec.runtime_handler);
        anyhow::ensure!(spec.guest_memory_volumes.is_empty(), "guest memory volumes require the microVM runtime");
        let subnet = self.inner.subnet.context("the guest crun runtime needs a supplied sandbox network")?;
        for old in self.sandboxes()?.into_iter().filter(|s| s.name == spec.name) {
            self.remove(&old.id).await?;
        }
        let id = image::random_hex(16);
        let short = &id[..12];
        let dir = self.sandbox_dir(&id);
        let mut meta = SandboxMeta {
            monitor: Monitor::CURRENT,
            pause_owner: None,
            id: id.clone(),
            name: spec.name.clone(),
            labels: spec.labels.clone(),
            hostname: spec.hostname.clone(),
            ip: None,
            ip_v6: None,
            shared_guest_ip: None,
            host_network: spec.host_network,
            host_ipc: spec.host_ipc,
            netns: (!spec.host_network).then(|| format!("{}/litek8s-{short}", net::NETNS_DIR)),
            ipc: format!("{RUN_DIR}/ipc/{short}"),
            host_ports: spec.host_ports.clone(),
            host_port_ips: spec.host_port_ips.clone(),
            volumes: spec
                .mounts
                .iter()
                .filter_map(|m| match &m.source {
                    MountSource::Volume { name, .. } => Some((m.target.clone(), self.volume_dir(name).to_string_lossy().to_string())),
                    _ => None,
                })
                .collect(),
            stopped: false,
            pause_pid: None,
            cni: None,
        };
        if let (Some(network), Some(namespace)) = (&self.inner.cni, &meta.netns) {
            meta.cni = Some(network.attachment(&id, PathBuf::from(namespace), spec)?);
        }
        let mut meta = {
            let _inventory = self.inner.inventory.lock().unwrap();
            prepare_bundle(&dir, |staging| {
                std::fs::create_dir(staging.join("shm"))?;
                Ok(meta)
            })?
        };
        let result = async {
            sys::mount_tmpfs(&dir.join("shm"), "mode=1777,size=65536k")?;
            let mut ip = match &self.inner.ipam {
                Some(ipam) if !spec.host_network => Some(ipam.lock().unwrap().allocate(&id)?),
                _ => None,
            };
            let host_if = format!("lk{short}");
            let batch = if meta.cni.is_some() { Some("link set lo up\n".into()) } else { ip.map(|ip| net::pod_link_commands(&host_if, ip, &subnet, self.inner.mtu)) };
            let mut defaults = if spec.host_network { Vec::new() } else { net::default_pod_sysctls(&spec.sysctls) };
            if self.inner.cni.as_ref().is_some_and(cni::Network::dual_stack) {
                defaults.retain(|(key, _)| key != "net.ipv6.conf.default.disable_ipv6");
            }
            sys::create_namespaces(meta.netns.as_ref().map(PathBuf::from), PathBuf::from(&meta.ipc), batch, spec.sysctls.clone(), defaults)?;
            if ip.is_some() {
                sys::bridge_attach(net::BRIDGE, &host_if)?;
            }
            if let (Some(network), Some(mut attachment)) = (&self.inner.cni, meta.cni.take()) {
                let (v4, v6) = network.add(&mut attachment, |attachment| {
                    meta.cni = Some(attachment.clone());
                    write_json(&dir.join("meta.json"), &meta)
                }).await?;
                ip = Some(v4);
                meta.ip_v6 = v6.map(|ip| ip.to_string());
            }
            meta.ip = ip.map(|i| i.to_string());
            let gateway = self.gateway_ip().context("no Pod gateway is configured")?;
            Self::pod_files(spec, &dir, meta.ip.as_deref(), &gateway)?;
            if let Some(labels) = &spec.selinux {
                for name in ["shm", "resolv.conf", "hostname", "hosts"] {
                    super::selinux::relabel(&dir.join(name), &labels.file)?;
                }
            }
            write_json(&dir.join("meta.json"), &meta)?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = result {
            // A failed rollback stays in the inventory. The next sandbox
            // reconciliation retries it by name before allocating a new ID.
            self.remove(&id).await.with_context(|| format!("rolling back sandbox {id} after setup failed: {e:#}"))?;
            return Err(e.context("failed to set up the pod sandbox"));
        }
        if !spec.host_ports.is_empty() && self.inner.cni.is_none() {
            self.sync_hostports().await?;
        }
        Ok(SandboxInfo { id, ip: meta.ip, ip_v6: meta.ip_v6 })
    }

    async fn sandbox_ip(&self, id: &str) -> Result<Option<String>> {
        Ok(self.sandbox_ips(id).await?.0)
    }

    async fn sandbox_ips(&self, id: &str) -> Result<(Option<String>, Option<String>)> {
        dispatch_microvm!(self, id, host => Ok((host.sandbox_ip(id).await?, None)));
        let Some(meta) = self.sandbox_meta(id) else { return Ok((None, None)) };
        if let Some(attachment) = &meta.cni {
            attachment.check().await?;
        }
        Ok((meta.ip, meta.ip_v6))
    }

    async fn prepare_sandbox_dirs(&self, sandbox: &str, world_writable: Vec<(String, String)>, subdirs: Vec<String>) -> Result<()> {
        dispatch_microvm!(self, sandbox, host => host.prepare_sandbox_dirs(sandbox, world_writable, subdirs).await);
        let meta = self.sandbox_meta(sandbox).context("sandbox not found")?;
        let host_path = |target: &str| -> Option<(PathBuf, String)> {
            meta.volumes.iter().find_map(|(t, host)| {
                let rest = target.strip_prefix(t.as_str())?;
                (rest.is_empty() || rest.starts_with('/')).then(|| (PathBuf::from(host), rest.trim_start_matches('/').to_string()))
            })
        };
        for target in world_writable.iter().map(|(target, _)| target).chain(&subdirs) {
            if target.split('/').any(|s| s == "..") {
                continue;
            }
            if let Some((volume, rest)) = host_path(target) {
                // Containers may have written into the volume: no symlink
                // is followed on the way (see `beneath`).
                let opened = beneath::open(&volume, &rest, true)?;
                if opened.is_dir {
                    beneath::chmod_world_writable(&opened)?;
                }
            }
        }
        Ok(())
    }

    async fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> Result<String> {
        dispatch_microvm!(self, sandbox, host => host.run_container(sandbox, spec).await);
        let mut sandbox = self.read_sandbox_meta_strict(sandbox)?.context("pod sandbox not found")?;
        anyhow::ensure!(!sandbox.stopped, "pod sandbox is stopped");
        // A lost launch reply must not replace a committed attempt. Check
        // inventory before creating a new shared namespace, too.
        let existing = self.containers()?;
        for old in existing.iter().filter(|c| c.name == spec.name) {
            if old.sandbox == sandbox.id && !old.monitor.legacy()
                && let Some(owner) = monitor_lifecycle::container(&self.container_dir(&old.id), old)? {
                let image = self.node_image_store()?.get(&spec.image).context("image is no longer in the local store")?;
                anyhow::ensure!(old.labels == spec.labels && old.image_id == image.id,
                    "conflicting container attempt {}", old.id);
                self.watch_owner(old.clone(), Some(owner))?;
                return Ok(old.id.clone());
            }
            self.remove(&old.id).await?;
        }
        let pid = if spec.host_pid {
            spec::PidNamespace::Host
        } else if spec.share_process_namespace {
            spec::PidNamespace::Shared(self.shared_pid_namespace(&mut sandbox).await?)
        } else {
            spec::PidNamespace::New
        };
        // Serialize same-name retries across the final check and spawn.
        let _guard = monitor_lifecycle::lock(&self.sandbox_dir(&sandbox.id))?;
        anyhow::ensure!(!self.read_sandbox_meta_strict(&sandbox.id)?.context("pod sandbox removed")?.stopped,
            "pod sandbox stopped during launch");
        anyhow::ensure!(!self.containers()?.iter().any(|c| c.name == spec.name), "attempt already started");
        let id = image::random_hex(16);
        self.launch_container(&id, spec, None, None, |dir| self.create_container(&id, dir, &sandbox, spec, pid), |dir| {
            subpath::prepare(dir, &spec.mounts).context(subpath::SetupError)
        }).await
    }

    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        dispatch_microvm!(self, id, host => host.inspect(id).await);
        if id.is_empty() || id.contains('/') {
            return Ok(None);
        }
        if let Some(meta) = self.read_container_meta_strict(id)? {
            let dir = self.container_dir(id);
            let started_at = std::fs::read_to_string(dir.join("started")).ok();
            let exit: Option<ExitRecord> = read_json(&dir.join("exit.json"));
            let running = self.container_running(&meta)?;
            let mut info = ContainerInfo {
                state: if running { RuntimeContainerState::Running } else { RuntimeContainerState::Exited },
                // The shim records start only after crun launched the process.
                // Use the final OCI credentials (including device edits), never
                // a fresh lookup against a possibly modified /etc/group.
                initial_user: started_at.as_ref().and_then(|_| serde_json::from_value(meta.process["user"].clone()).ok()),
                started_at,
                image_id: meta.image_id,
                pod_resources: meta.pod_resources,
                applied_limits: meta.applied_limits,
                restarting_for_resize: meta.restarting_for_resize,
                resource_update_pending: !meta.resource_update_fields.is_empty(),
                ..Default::default()
            };
            match exit {
                Some(e) => {
                    info.error = e.error;
                    info.exit_code = Some(e.exit_code);
                    info.finished_at = Some(e.finished_at);
                    info.oom_killed = e.oom_killed;
                }
                None if !running => {
                    info.exit_code = Some(255);
                    info.error = Some("container shim exited unexpectedly".into());
                }
                None => {}
            }
            return Ok(Some(info));
        }
        Ok(self.read_sandbox_meta_strict(id)?.map(|s| ContainerInfo {
            state: if Self::sandbox_running(&s) { RuntimeContainerState::Running } else { RuntimeContainerState::Exited },
            ..Default::default()
        }))
    }

    fn supports_resize(&self) -> bool {
        true
    }

    fn supports_resize_for(&self, id: &str) -> bool {
        !microvm_id(id)
    }

    fn check_pod_resize(&self, uid: &str, spec: &Value) -> Result<()> {
        pod_cgroup::check_resize(&self.inner.cgroup_root, uid, spec)
    }

    fn apply_pod_cgroup(&self, uid: &str, spec: &Value) -> Result<()> {
        pod_cgroup::apply(&self.inner.cgroup_root, uid, spec)
            .with_context(|| format!("configure Pod {uid} cgroup"))
    }

    async fn update_resources(&self, id: &str, actual: ResourceTarget<'_>, desired: ResourceTarget<'_>, spec_hash: &str) -> Result<()> {
        anyhow::ensure!(!microvm_id(id), "microVM containers do not support in-place resize");
        let Some(mut meta) = self.read_container_meta_strict(id)? else { bail!("container {id} not found") };
        anyhow::ensure!(self.container_running(&meta)?, "container {id} exited before resize");
        let limits = resize_settings(actual, desired, &meta.resource_update_fields);
        let meta_path = self.container_dir(id).join("meta.json");

        if let Some(limit) = limits.pointer("/memory/limit").and_then(Value::as_i64).filter(|n| *n > 0) {
            let cgroup = self.workload_cgroup(&meta)?;
            check_memory_resize(&cgroup, limit)?;
        }
        if let Some(fields) = limits.as_object().filter(|map| !map.is_empty()) {
            // crun can apply some fields before an error. Keep the affected
            // cgroups dirty until the whole update succeeds, even on rollback.
            meta.resource_update_fields = fields.keys().cloned().collect();
            write_json(&meta_path, &meta)?;
            let mut file = tempfile::NamedTempFile::new_in(self.container_dir(id))?;
            serde_json::to_writer(file.as_file_mut(), &limits)?;
            self.crun(&["update", "--resources", file.path().to_str().context("container path is not UTF-8")?, id]).await?;
        }

        // If the agent stops before this commit, the same resource update
        // can be issued again. Container identity and logs survive it.
        meta.pod_resources = Some(desired.declared.clone());
        meta.applied_limits = Some(desired.limits);
        meta.labels.insert(LABEL_HASH.into(), spec_hash.into());
        meta.resource_update_fields.clear();
        write_json(&meta_path, &meta)
    }

    fn mark_resize_restart(&self, id: &str) -> Result<()> {
        anyhow::ensure!(!microvm_id(id), "microVM containers do not support in-place resize");
        let Some(mut meta) = self.read_container_meta_strict(id)? else { bail!("container {id} not found") };
        if !meta.restarting_for_resize {
            meta.restarting_for_resize = true;
            write_json(&self.container_dir(id).join("meta.json"), &meta)?;
        }
        Ok(())
    }

    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        dispatch_microvm!(self, id, host => host.stop(id, grace).await);
        if id.is_empty() || id.contains('/') {
            return Ok(());
        }
        if let Some(mut meta) = self.read_sandbox_meta_strict(id)? {
            // A stopped pause process does not complete CNI DEL. The
            // persisted attachment remains available for another attempt.
            self.stop_sandbox(&mut meta).await?;
            return Ok(());
        }
        let Some(meta) = self.read_container_meta_strict(id)? else { return Ok(()) };
        let cgroup = self.workload_cgroup(&meta)?;
        if matches!(self.container_running(&meta), Ok(false)) {
            return Ok(());
        }
        let _ = self.crun(&["kill", id, "TERM"]).await;
        if !matches!(self.wait_stopped(&meta, grace).await, Ok(true)) {
            let _ = self.crun(&["kill", "--all", id, "KILL"]).await;
            // If the init process is gone, crun cannot signal remaining
            // descendants; defensively kill everything in the container cgroup
            // while keeping the bundle and logs intact.
            let kill = kill_cgroup(&cgroup);
            anyhow::ensure!(
                self.wait_stopped(&meta, Duration::from_secs(10)).await?,
                "container {id} still has live processes after cgroup kill attempt: {kill:?}"
            );
        }
        Ok(())
    }

    async fn remove(&self, id: &str) -> Result<()> {
        dispatch_microvm!(self, id, host => host.remove(id).await);
        if id.is_empty() || id.contains('/') {
            return Ok(());
        }
        if let Some(mut meta) = self.read_sandbox_meta_strict(id)? {
            self.stop_sandbox(&mut meta).await?;
            let pod_uid = meta.labels.get(LABEL_POD_UID).cloned().unwrap_or_else(|| meta.id.clone());
            let _ = std::fs::remove_dir(self.cgroup_dir(&format!("/litek8s/pod{}", pod_uid.replace('-', "_"))));
            std::fs::remove_dir_all(self.sandbox_dir(id)).with_context(|| format!("failed to remove sandbox {id}"))?;
            return Ok(());
        }
        let Some(meta) = self.read_container_meta_strict(id)? else { return Ok(()) };
        let cgroup = self.workload_cgroup(&meta)?;
        let dir = self.container_dir(id);
        let owner = monitor_lifecycle::container(&dir, &meta)?;
        let _guard = if owner.is_some() || meta.monitor.legacy() { Some(monitor_lifecycle::removal_lock(&dir).await?) } else { None };
        if !matches!(self.container_running(&meta), Ok(false)) {
            let _ = self.crun(&["kill", "--all", id, "KILL"]).await;
            let _ = kill_cgroup(&cgroup);
        }
        let stopped = matches!(self.wait_stopped(&meta, Duration::from_secs(10)).await, Ok(true));
        if owner.is_some() {
            anyhow::ensure!(stopped, "container {id} still has live processes");
            self.finish_owner(&meta, &dir, &cgroup).await?;
        } else {
            // A legacy shim can publish an exit before deleting crun state.
            // Keep the bundle discoverable until that cleanup is confirmed.
            let state = self.inner.state_root.join(id);
            if state.try_exists()? {
                self.crun(&["delete", "-f", id]).await.context("delete abandoned crun state")?;
                anyhow::ensure!(!state.try_exists()?, "crun state remains for {id}");
            }
            if !stopped {
                let _ = kill_cgroup(&cgroup);
                anyhow::ensure!(self.wait_stopped(&meta, Duration::from_secs(1)).await?, "container {id} still has live processes");
            }
        }
        subpath::cleanup(&dir)?;
        let rootfs = dir.join("rootfs");
        sys::unmount(&rootfs);
        anyhow::ensure!(!sys::is_mount_point(&rootfs), "cannot unmount {}", rootfs.display());
        let _ = std::fs::remove_dir(cgroup);
        // Its logs outlive it, in the node's log archive (crate::obs::logs).
        let log_dir = logs::directory(&dir);
        if log_dir == dir && let Err(e) = crate::obs::logs::archive(&self.log_archive(), &meta.labels, &log_reader::paths(&log_dir)) {
            eprintln!("node-agent: cannot archive the logs of container {id}: {e:#}");
        }
        sys::unmount_image_volume(&dir.join(logs::RETAINED))?;
        std::fs::remove_dir_all(&dir).with_context(|| format!("failed to remove container {id}"))?;
        Ok(())
    }

    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        let mut out: Vec<RuntimeContainer> = self
            .sandboxes()?
            .into_iter()
            .map(|s| RuntimeContainer {
                state: if Self::sandbox_running(&s) { RuntimeContainerState::Running } else { RuntimeContainerState::Exited },
                id: s.id,
                labels: s.labels,
            })
            .collect();
        for c in self.containers()? {
            let state = if self.container_running(&c)? { RuntimeContainerState::Running } else { RuntimeContainerState::Exited };
            out.push(RuntimeContainer { state, id: c.id, labels: c.labels });
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(host) = &self.microvm {
            out.extend(host.list().await?);
        }
        Ok(out)
    }

    async fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> Result<ExecSession> {
        dispatch_microvm!(self, id, host => host.exec(id, command, tty, stdin).await);
        let meta = self.read_container_meta_strict(id)?.context("container not found")?;
        if command.is_empty() {
            #[cfg(any(target_os = "linux", test))]
            if !meta.monitor.legacy() {
                anyhow::ensure!(monitor_lifecycle::pid(&self.container_dir(id), &meta)?.is_some(), "monitor exited");
                let connection = crate::docker::attach::connect(&Self::attach_socket(id), Duration::from_millis(500)).await?;
                return Ok(attachment::session(id, connection, stdin, meta.keep_stdin_open));
            }
            // Older host monitors only offered a log-follow fallback.
            let output = self.logs(id, LogOptions { follow: true, tail_lines: None, timestamps: false, since_seconds: None });
            return Ok(ExecSession { id: format!("follow-{}", image::random_hex(8)), output, input: Box::pin(tokio::io::sink()) });
        }
        let exec_id = image::random_hex(8);
        let (mut cmd, process_file) = self.exec_command(&meta, &exec_id, command, tty)?;
        let listener = if tty {
            let console = tempfile::TempPath::try_from_path(Self::console_path(&format!("x{exec_id}")))?;
            let _ = std::fs::remove_file(&console);
            let l = std::os::unix::net::UnixListener::bind(&console).context("failed to create the console socket")?;
            cmd.arg("--console-socket").arg(&console);
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
            Some((l, console))
        } else {
            cmd.stdin(if stdin { std::process::Stdio::piped() } else { std::process::Stdio::null() })
                .stdout(std::process::Stdio::piped());
            None
        };
        cmd.stderr(std::process::Stdio::piped()).arg(id);
        let mut child = cmd.kill_on_drop(true).spawn().context("failed to run crun exec")?;
        let (code_tx, code_rx) = watch::channel(None);
        let (output, input, pty): (ByteStream, std::pin::Pin<Box<dyn AsyncWrite + Send>>, _) = match listener {
            Some((l, console)) => {
                let fd = match tokio::task::spawn_blocking(move || sys::receive_fd(&l, 10_000)).await? {
                    Ok(fd) => fd,
                    Err(e) => {
                        let _ = child.kill().await;
                        bail!("exec: no terminal: {e}");
                    }
                };
                drop(console);
                let afd = Arc::new(sys::register_pty(fd)?);
                let stderr = child.stderr.take().map(|e| read_stream(e, 2));
                let mut out = pty_output(afd.clone());
                if let Some(e) = stderr {
                    out = futures_util::stream::select(out, e).boxed();
                }
                (out, Box::pin(PtyWriter(afd.clone())), Some(afd))
            }
            None => {
                let stdout = read_stream(child.stdout.take().context("no stdout")?, 1);
                let stderr = read_stream(child.stderr.take().context("no stderr")?, 2);
                let input: std::pin::Pin<Box<dyn AsyncWrite + Send>> = match child.stdin.take() {
                    Some(w) => Box::pin(w),
                    None => Box::pin(tokio::io::sink()),
                };
                (futures_util::stream::select(stdout, stderr).boxed(), input, None)
            }
        };
        self.inner.execs.lock().unwrap().insert(exec_id.clone(), Exec::new(code_rx, pty));
        let pods = self.clone();
        let eid = exec_id.clone();
        tokio::spawn(async move {
            let code = child.wait().await.ok().and_then(|s| s.code()).map(i64::from);
            let _ = code_tx.send(Some(code.unwrap_or(-1)));
            drop(process_file);
            // Keep the code around for the caller, then forget it.
            tokio::time::sleep(Duration::from_secs(60)).await;
            pods.inner.execs.lock().unwrap().remove(&eid);
        });
        Ok(ExecSession { id: exec_id, output, input })
    }

    async fn exec_check(&self, id: &str, command: Vec<String>, timeout: Duration) -> Result<bool> {
        if microvm_id(id) {
            // A guest owns its own child process and streams the result.
            return Ok(tokio::time::timeout(timeout, async {
                let Ok(mut session) = self.exec(id, command, false, false).await else { return false };
                while session.output.next().await.is_some() {}
                self.exec_exit_code(&session.id).await.ok().flatten() == Some(0)
            }).await.unwrap_or(false));
        }
        if command.is_empty() {
            return Ok(false);
        }
        // Probes need only an exit status. Never detach a waiter, allocate a
        // terminal, or retain a 60-second interactive exec record for them.
        let meta = self.read_container_meta_strict(id)?.context("container not found")?;
        let (mut cmd, process_file) = self.exec_command(&meta, &image::random_hex(8), command, false)?;
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        ExecProbe::spawn(cmd, id, &process_file)?.wait(timeout).await
    }

    async fn exec_exit_code(&self, exec_id: &str) -> Result<Option<i64>> {
        dispatch_microvm!(self, exec_id, host => host.exec_exit_code(exec_id).await);
        #[cfg(any(target_os = "linux", test))]
        if let Some(id) = attachment::attach_attempt(exec_id)? {
            return Ok(self.inspect(id).await?.and_then(|info| info.exit_code));
        }
        let rx = self.inner.execs.lock().unwrap().get(exec_id).map(|e| e.code.clone());
        let Some(mut rx) = rx else { return Ok(None) };
        let _ = tokio::time::timeout(Duration::from_secs(1), rx.wait_for(|c| c.is_some())).await;
        Ok(*rx.borrow())
    }

    async fn resize_exec(&self, exec_id: &str, width: u16, height: u16) -> Result<()> {
        dispatch_microvm!(self, exec_id, host => host.resize_exec(exec_id, width, height).await);
        use std::os::fd::AsRawFd;
        #[cfg(any(target_os = "linux", test))]
        if let Some(id) = attachment::attach_attempt(exec_id)? {
            anyhow::ensure!(self.shim_pid(id).is_some(), "monitor exited");
            return attachment::resize(&Self::attach_socket(id), height, width).await;
        }
        let pty = self.inner.execs.lock().unwrap().get(exec_id).and_then(|e| e.pty.upgrade());
        if let Some(pty) = pty {
            let ws = libc::winsize { ws_row: height, ws_col: width, ws_xpixel: 0, ws_ypixel: 0 };
            // SAFETY: TIOCSWINSZ reads the winsize we pass.
            unsafe { libc::ioctl(pty.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
        }
        Ok(())
    }

    async fn forward(&self, sandbox: &str, port: u16) -> Result<Option<ExecSession>> {
        dispatch_microvm!(self, sandbox, host => host.forward(sandbox, port).await);
        let _ = port;
        Ok(None)
    }

    fn logs(&self, id: &str, options: LogOptions) -> ByteStream {
        if microvm_id(id) {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if let Some(host) = &self.microvm {
                return host.logs(id, options);
            }
            return futures_util::stream::once(async { bail!("microVM runtime is unavailable on this node") }).boxed();
        }
        struct State {
            dir: PathBuf,
            log_dir: PathBuf,
            filter: logs::Filter,
            follow: bool,
            tail: Option<usize>,
            reader: Option<crate::kube::agent::crun::log_reader::Cursor>,
            changes: crate::changes::Changes,
            pending: VecDeque<(u8, Bytes)>,
            done: bool,
        }
        let dir = self.container_dir(id);
        let state = State {
            changes: if options.follow {
                let mut watch = crate::changes::Changes::file(&logs::directory(&dir).join("log"));
                watch.add_file(&dir.join("exit.json"));
                watch
            } else { Default::default() },
            log_dir: logs::directory(&dir),
            dir,
            filter: logs::Filter {
                timestamps: options.timestamps,
                since: options.since_seconds.map(|s| chrono::Utc::now() - chrono::Duration::seconds(s)),
            },
            follow: options.follow,
            tail: options.tail_lines.filter(|t| *t >= 0).map(|t| t as usize),
            reader: None,
            pending: VecDeque::new(),
            done: false,
        };
        let render = |filter: &logs::Filter, data: &[u8], pending: &mut VecDeque<(u8, Bytes)>| {
            let mut out = Vec::new();
            filter.render(data, &mut out);
            pending.extend(out.into_iter().map(|(c, b)| (c, Bytes::from(b))));
        };
        futures_util::stream::unfold(state, move |mut st| async move {
            loop {
                if let Some(chunk) = st.pending.pop_front() {
                    return Some((Ok(chunk), st));
                }
                if st.done {
                    return None;
                }
                match &mut st.reader {
                    None => {
                        if !st.dir.join("meta.json").exists() {
                            st.done = true;
                            return Some((Err(anyhow::anyhow!("container not found")), st));
                        }
                        let mut reader = crate::kube::agent::crun::log_reader::Cursor::default();
                        let data = reader.read(&st.log_dir.join("log"));
                        let start = st.tail.map_or(0, |n| logs::tail_offset(&data, n));
                        render(&st.filter, &data[start..], &mut st.pending);
                        st.reader = Some(reader);
                        st.done = !st.follow;
                    }
                    Some(reader) => {
                        let exited = st.dir.join("exit.json").exists() || !st.dir.exists();
                        let data = reader.read(&st.log_dir.join("log"));
                        render(&st.filter, &data, &mut st.pending);
                        if st.pending.is_empty() {
                            if exited {
                                return None;
                            }
                            st.changes.wait(Duration::from_millis(250), Duration::from_secs(5)).await;
                        }
                    }
                }
            }
        })
        .boxed()
    }

    async fn stats(&self, id: &str) -> Result<Option<(u64, u64)>> {
        dispatch_microvm!(self, id, host => host.stats(id).await);
        let Some(meta) = self.container_meta(id) else { return Ok(None) };
        let dir = self.cgroup_dir(&meta.cgroup);
        let Ok(cpu) = std::fs::read_to_string(dir.join("cpu.stat")) else { return Ok(None) };
        let usage_usec: u64 = cpu.lines().find_map(|l| l.strip_prefix("usage_usec ")?.trim().parse().ok()).unwrap_or(0);
        let current: u64 = std::fs::read_to_string(dir.join("memory.current")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let inactive: u64 = std::fs::read_to_string(dir.join("memory.stat"))
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("inactive_file ")?.trim().parse().ok())
            .unwrap_or(0);
        Ok(Some((usage_usec * 1000, current.saturating_sub(inactive))))
    }

    async fn apply_service_rules(&self, update: super::runtime::RuleUpdate<'_>) -> Result<()> {
        let subnet = self.inner.subnet.context("the guest crun runtime does not own Service rules")?;
        super::runtime::apply_rules_on_host(update, self.inner.cni.as_ref().map(|_| subnet)).await
    }

    fn bundled_pod_cidr(&self) -> Option<String> {
        self.inner.subnet.filter(|_| self.inner.cni.is_none()).map(|subnet| subnet.cidr())
    }

    async fn host_gateway_ip(&self) -> Result<String> {
        self.gateway_ip().context("the guest crun runtime uses a supplied Pod gateway")
    }

    fn exits(&self) -> BoxStream<'static, String> {
        let native = match self.inner.exits_rx.lock().unwrap().take() {
            Some(rx) => futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|id| (id, rx)) }).boxed(),
            None => futures_util::stream::empty().boxed(),
        };
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(host) = &self.microvm {
            return futures_util::stream::select(native, host.exits()).boxed();
        }
        native
    }

    fn container_cgroup(&self, id: &str) -> Option<PathBuf> {
        if microvm_id(id) {
            return None;
        }
        Some(self.cgroup_dir(&self.container_meta(id)?.cgroup))
    }

    fn sandbox_netdev(&self, sandbox: &str) -> Option<String> {
        if microvm_id(sandbox) {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            return self.microvm.as_ref()?.sandbox_netdev(sandbox);
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            return None;
        }
        let meta = self.sandbox_meta(sandbox)?;
        (!meta.host_network && !meta.stopped && meta.cni.is_none() && sandbox.len() >= 12).then(|| format!("lk{}", &sandbox[..12]))
    }

    fn log_files(&self, id: &str) -> Vec<PathBuf> {
        if microvm_id(id) {
            return Vec::new();
        }
        let dir = self.container_dir(id);
        log_reader::paths(&dir)
    }

    fn microvm_cgroups(&self) -> Vec<(String, PathBuf)> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(host) = &self.microvm {
            return host.cgroups();
        }
        Vec::new()
    }

    fn volume_path(&self, name: &str) -> Option<PathBuf> {
        (!name.contains('/')).then(|| self.volume_dir(name))
    }

    async fn connect(&self, sandbox: &str, port: u16) -> std::io::Result<Option<tokio::net::TcpStream>> {
        if microvm_id(sandbox) {
            return Ok(None);
        }
        let meta = self.read_sandbox_meta_strict(sandbox).map_err(std::io::Error::other)?;
        let Some(meta) = meta.filter(Self::sandbox_running) else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "crun sandbox is no longer active"));
        };
        let Some(netns) = meta.netns else {
            if meta.host_network {
                return Ok(None);
            }
            return Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "crun sandbox has no network namespace"));
        };
        let stream = tokio::task::spawn_blocking(move || sys::connect_in_netns(PathBuf::from(netns), port))
            .await
            .map_err(std::io::Error::other)??;
        stream.set_nonblocking(true)?;
        Ok(Some(tokio::net::TcpStream::from_std(stream)?))
    }
}

#[cfg(test)]
mod device_plugin_teardown_tests {
    use super::*;

    #[test]
    fn sandbox_metadata_is_published_with_the_bundle() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let directory = parent.path().join("sandbox");
        prepare_bundle(&directory, |staging| {
            assert!(!directory.exists());
            std::fs::create_dir(staging.join("shm"))?;
            Ok(json!({"id": "sandbox"}))
        })?;
        assert!(directory.join("shm").is_dir());
        assert_eq!(read_runtime_meta::<Value>(&directory)?, Some(json!({"id": "sandbox"})));
        Ok(())
    }

    #[tokio::test]
    async fn device_plugin_crun_teardown_preserves_a_live_container_without_its_shim() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: None,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                inventory: Mutex::new(()),
                watching: Default::default(),
                cni_delete_failures: Mutex::new(0),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(), // Rejects both kill and forced delete.
                state_root: root.path().join("state"),
                images: Some(Arc::new(image::ImageStore::open(&root.path().join("images"))?)),
                ipam: None,
                cni: None,
                subnet: Some(net::Subnet::parse("10.42.0.0/24")?),
                mtu: 1500,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        };
        std::fs::create_dir_all(root.path().join("sandboxes"))?;
        let id = "live";
        let bundle = runtime.container_dir(id);
        let cgroup = runtime.cgroup_dir("/litek8s/podholding/live");
        std::fs::create_dir_all(&bundle)?;
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        let file = bundle.join("meta.json");
        write_json(&file, &ContainerMeta {
            keep_stdin_open: false,
            monitor: Monitor::Legacy,
            id: id.into(), name: "app".into(), labels: HashMap::from([(LABEL_POD_UID.into(), "holding".into())]),
            sandbox: "sandbox".into(), image_id: "image".into(), cgroup: "/litek8s/podholding/live".into(), process: Value::Null,
            applied_limits: None,
            pod_resources: None,
            restarting_for_resize: false,
            resource_update_fields: Vec::new(),
        })?;

        let saved = std::fs::read(&file)?;
        std::fs::write(&file, b"{")?;
        assert!(runtime.inspect(id).await.unwrap_err().to_string().contains("invalid runtime metadata"));
        assert!(runtime.remove(id).await.is_err());
        std::fs::remove_file(&file)?;
        assert!(runtime.inspect(id).await.unwrap_err().to_string().contains("cannot read"));
        assert!(runtime.list().await.is_err());
        std::fs::write(&file, saved)?;
        let invalid_sandbox = runtime.sandbox_dir("bad-sandbox");
        std::fs::create_dir_all(&invalid_sandbox)?;
        std::fs::write(invalid_sandbox.join("meta.json"), b"{")?;
        assert!(runtime.list().await.is_err());
        std::fs::remove_dir_all(invalid_sandbox)?;

        assert!(runtime.remove(id).await.unwrap_err().to_string().contains("still has live processes"));
        assert!(file.exists());
        let live = runtime.list().await?;
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].state, RuntimeContainerState::Running);
        assert_eq!(live[0].labels[LABEL_POD_UID], "holding");

        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        runtime.remove(id).await?;
        assert!(!file.exists());
        assert!(runtime.list().await?.is_empty());
        Ok(())
    }

    #[test]
    fn only_nonlocal_oom_kills_signal_node_pressure() {
        let mut record = json!({"exitCode":137, "finishedAt":"now", "oomKilled":true});
        let node_oom = |r: &Value| serde_json::from_value::<ExitRecord>(r.clone()).unwrap().node_oom();
        assert!(!node_oom(&record));
        record["oomLocal"] = json!(true);
        assert!(!node_oom(&record));
        record["oomLocal"] = json!(false);
        assert!(node_oom(&record));
        record["oomKilled"] = json!(false);
        assert!(!node_oom(&record));
    }

    #[tokio::test]
    async fn device_plugin_crun_watches_an_adopted_workload_without_its_shim() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: None,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                inventory: Mutex::new(()),
                watching: Default::default(),
                cni_delete_failures: Mutex::new(0),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(),
                state_root: root.path().join("state"),
                images: Some(Arc::new(image::ImageStore::open(&root.path().join("images"))?)),
                ipam: None,
                cni: None,
                subnet: Some(net::Subnet::parse("10.42.0.0/24")?),
                mtu: 1500,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        };
        let id = "adopted";
        let cgroup = runtime.cgroup_dir("/litek8s/pod/adopted");
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        let mut exits = runtime.inner.exits_rx.lock().unwrap().take().unwrap();
        runtime.watch_exit(id.into(), None, cgroup);
        assert!(tokio::time::timeout(Duration::from_millis(150), exits.recv()).await.is_err());
        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        let exited = tokio::time::timeout(Duration::from_secs(2), exits.recv()).await?.context("adopted workload exit")?;
        assert_eq!(exited, id);
        Ok(())
    }

    #[tokio::test]
    async fn device_plugin_crun_waits_for_an_empty_cgroup_after_the_shim_dies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: None,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                inventory: Mutex::new(()),
                watching: Default::default(),
                cni_delete_failures: Mutex::new(0),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(),
                state_root: root.path().join("state"),
                images: Some(Arc::new(image::ImageStore::open(&root.path().join("images"))?)),
                ipam: None,
                cni: None,
                subnet: Some(net::Subnet::parse("10.42.0.0/24")?),
                mtu: 1500,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        };
        let id = "shim-dead";
        let bundle = runtime.container_dir(id);
        let cgroup = runtime.cgroup_dir("/litek8s/podholding/shim-dead");
        std::fs::create_dir_all(&bundle)?;
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        write_json(&bundle.join("meta.json"), &ContainerMeta {
            keep_stdin_open: false,
            monitor: Monitor::Legacy,
            id: id.into(), name: "app".into(), labels: HashMap::from([(LABEL_POD_UID.into(), "holding".into())]),
            sandbox: "sandbox".into(), image_id: "image".into(), cgroup: "/litek8s/podholding/shim-dead".into(), process: Value::Null,
            applied_limits: None,
            pod_resources: None,
            restarting_for_resize: false,
            resource_update_fields: Vec::new(),
        })?;
        let mut exits = runtime.inner.exits_rx.lock().unwrap().take().unwrap();
        // The pid is already gone. The populated cgroup still owns the device.
        let metadata = std::fs::read(bundle.join("meta.json"))?;
        std::fs::remove_file(bundle.join("meta.json"))?;
        runtime.watch_exit(id.into(), Some(i32::MAX), cgroup);
        assert!(tokio::time::timeout(Duration::from_millis(150), exits.recv()).await.is_err());
        std::fs::write(bundle.join("meta.json"), metadata)?;
        assert!(runtime.container_running(&runtime.container_meta(id).unwrap())?);
        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        let exited = tokio::time::timeout(Duration::from_secs(2), exits.recv()).await?.context("shim exit after the cgroup cleared")?;
        assert_eq!(exited, id);
        Ok(())
    }

    #[tokio::test]
    async fn device_plugin_crun_retries_a_failed_cgroup_read_until_the_workload_exits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: None,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                inventory: Mutex::new(()),
                watching: Default::default(),
                cni_delete_failures: Mutex::new(0),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(),
                state_root: root.path().join("state"),
                images: Some(Arc::new(image::ImageStore::open(&root.path().join("images"))?)),
                ipam: None,
                cni: None,
                subnet: Some(net::Subnet::parse("10.42.0.0/24")?),
                mtu: 1500,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        };
        let id = "unread";
        let cgroup = runtime.cgroup_dir("/litek8s/pod/unread");
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated maybe\n")?;
        let failed = cgroup_populated(&cgroup);
        assert!(failed.is_err(), "{failed:?}");
        let mut exits = runtime.inner.exits_rx.lock().unwrap().take().unwrap();
        runtime.watch_exit(id.into(), None, cgroup);
        assert!(tokio::time::timeout(Duration::from_millis(350), exits.recv()).await.is_err());
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        assert!(tokio::time::timeout(Duration::from_millis(450), exits.recv()).await.is_err());
        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        let exited = tokio::time::timeout(Duration::from_secs(2), exits.recv()).await?.context("exit after the cgroup read recovered")?;
        assert_eq!(exited, id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn exec_parent_uses_ppid_after_the_entire_command_name() {
        assert_eq!(exec_parent(b"101 (sh) S 99 101 101"), Some(99));
        assert_eq!(exec_parent(b"101 (a ) S 42 \xff) R 99 101 101"), Some(99));
        assert_eq!(exec_parent(b"101 (truncated) S"), None);
        assert_eq!(exec_parent(b"101 S 99"), None);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn exec_tree_kills_grandchildren_without_signalling_the_launcher_group() -> Result<()> {
        let mut shell = tokio::process::Command::new("/bin/sh")
            .args(["-c", "(sleep 30 & printf x; wait) & wait"])
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut pipe = shell.stdout.take().context("probe stdout")?;
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), pipe.read_u8()).await??, b'x');
        let pid = shell.id().context("probe pid")? as i32;
        kill_exec_tree(pid, std::process::id() as i32);
        tokio::time::timeout(Duration::from_secs(3), shell.wait()).await??;
        // The innermost sleep inherited stdout. Killing the shells alone
        // would leave this pipe open for the full thirty seconds.
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), pipe.read(&mut [0])).await??, 0);
        Ok(())
    }

    #[tokio::test]
    async fn exec_probe_deadline_reaps_launcher_and_kills_its_process_group() -> Result<()> {
        let root = tempfile::tempdir()?;
        for cancel in [false, true] {
            // The background child inherits stdout. EOF proves that killing
            // the launcher did not leave a live descendant holding the pipe.
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.args(["-c", "sleep 30 & printf x; wait"]).stdout(std::process::Stdio::piped());
            let mut probe = ExecProbe::spawn(cmd, "test", &root.path().join("exec.json"))?;
            let mut pipe = probe.child.stdout.take().context("probe stdout")?;
            assert_eq!(tokio::time::timeout(Duration::from_secs(3), pipe.read_u8()).await??, b'x');
            if cancel {
                drop(probe);
            } else {
                assert!(!probe.wait(Duration::from_millis(10)).await?);
                assert!(probe.child.id().is_none(), "timed-out launcher was not reaped");
            }
            assert_eq!(tokio::time::timeout(Duration::from_secs(3), pipe.read(&mut [0])).await??, 0);
        }
        Ok(())
    }

    #[tokio::test]
    async fn cached_exec_status_does_not_hold_the_pty_open() -> Result<()> {
        use std::os::fd::FromRawFd;
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty fills both output descriptors. No name, termios
        // or initial size is requested. Take ownership only on success.
        let (master, _slave) = unsafe {
            if libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error()).context("open test terminal");
            }
            (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
        };
        let terminal = Arc::new(sys::register_pty(master)?);
        let output = pty_output(terminal.clone());
        let input = PtyWriter(terminal.clone());
        let (status, code) = watch::channel(None);
        let exec = Exec::new(code, Some(terminal));
        assert!(exec.pty.upgrade().is_some(), "running exec must remain resizable");
        status.send(Some(0))?;
        drop((input, output));
        assert!(exec.pty.upgrade().is_none());
        assert_eq!(*exec.code.borrow(), Some(0));
        Ok(())
    }

    #[tokio::test]
    async fn scratch_volume_ownership_is_checked_before_reusing_legacy_storage() -> Result<()> {
        let root = tempfile::tempdir()?;
        let runtime = open(root.path());
        let volumes = root.path().join("volumes");
        std::fs::create_dir_all(&volumes)?;
        let name = "litek8s-ed-81136c6b-data";
        let labels = |suffix: &str| HashMap::from([(LABEL_POD_UID.into(), format!("81136c6b-{suffix}"))]);
        assert!(runtime.ensure_volume(name, labels("a")).await?);
        assert!(!runtime.ensure_volume(name, labels("a")).await?);
        assert!(runtime.ensure_volume(name, labels("b")).await.is_err());
        assert_eq!(runtime.list_volumes(&format!("{LABEL_POD_UID}=81136c6b-a")).await?, [name]);
        assert!(runtime.list_volumes(&format!("{LABEL_POD_UID}=81136c6b-b")).await?.is_empty());
        std::fs::remove_file(volumes.join(format!("{name}.labels")))?;
        assert!(runtime.ensure_volume(name, labels("a")).await.is_err());
        Ok(())
    }

    const MONITOR_IMAGE: &str = "example.org/app:latest";

    fn monitor_bundle(pods: &CrunPods) -> Result<(ContainerMeta, monitor_state::Owner)> {
        pods.image_store().register(&[MONITOR_IMAGE.into()], br#"{"rootfs":{"diff_ids":[]}}"#)?;
        let image_id = pods.image_store().get(MONITOR_IMAGE).unwrap().id;
        let meta = ContainerMeta {
            keep_stdin_open: false,
            monitor: Monitor::CURRENT, id: "attempt".into(), name: "app".into(),
            labels: HashMap::from([(super::super::runtime::LABEL_ATTEMPT.to_string(), "7".into())]),
            sandbox: "sandbox".into(), image_id,
            cgroup: "/litek8s/podsandbox/attempt".into(), process: Value::Null,
            applied_limits: None,
            pod_resources: None, restarting_for_resize: false, resource_update_fields: Vec::new(),
        };
        let dir = pods.container_dir(&meta.id);
        std::fs::create_dir_all(&dir)?;
        write_json(&dir.join("meta.json"), &meta)?;
        let owner = monitor_state::Owner {
            monitor: Monitor::CURRENT, launch: monitor_lifecycle::launch(&meta)?,
            process: Process { pid: i32::MAX, boot_id: "previous-boot".into(), start_ticks: 123, device: 4, inode: 567 },
        };
        owner.publish(&dir)?;
        Ok((meta, owner))
    }

    #[tokio::test]
    async fn monitor_unknown_or_foreign_attempt_blocks_adoption_and_replacement() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let (meta, owner) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        assert!(owner.publish(&dir).is_err());
        let original = serde_json::to_value(&owner)?;
        assert_eq!(original["launch"]["attempt"], 7);
        let sandbox = pods.sandbox_dir(&meta.sandbox);
        std::fs::create_dir(&sandbox)?;
        write_json(&sandbox.join("meta.json"), &SandboxMeta {
            id: meta.sandbox.clone(), monitor: Monitor::CURRENT, ..Default::default()
        })?;
        let retry = ContainerSpec {
            name: meta.name.clone(), labels: meta.labels.clone(), image: MONITOR_IMAGE.into(), ..Default::default()
        };
        assert_eq!(pods.run_container(&meta.sandbox, &retry).await?, meta.id);
        assert_eq!(pods.run_container(&meta.sandbox, &retry).await?, meta.id);
        assert_eq!(pods.inner.watching.lock().unwrap().len(), 1);
        pods.image_store().register(&[MONITOR_IMAGE.into()], br#"{"rootfs":{"diff_ids":[]},"revision":2}"#)?;
        assert_ne!(pods.image_store().get(MONITOR_IMAGE).unwrap().id, meta.image_id);
        assert!(pods.run_container(&meta.sandbox, &retry).await.unwrap_err().to_string().contains("conflicting"));
        assert_eq!(pods.containers()?.len(), 1);
        for (field, value) in [
            ("/monitor/version", json!(99)), ("/monitor/kind", json!("future")),
            ("/launch/id", json!("another")), ("/launch/sandbox", json!("another")),
            ("/launch/attempt", json!(8)), ("/process/pid", json!(0)),
        ] {
            let mut bad = original.clone();
            *bad.pointer_mut(field).unwrap() = value;
            write_json(&dir.join("monitor.json"), &bad)?;
            assert!(pods.watch_existing_containers().is_err(), "{field}");
            assert!(pods.inspect(&meta.id).await.is_err());
            assert!(pods.remove(&meta.id).await.is_err());
            assert!(pods.run_container(&meta.sandbox, &retry).await.is_err());
            assert_eq!(std::fs::read_dir(root.path().join("containers"))?.count(), 1);
            assert!(dir.join("meta.json").is_file());
        }
        std::fs::remove_file(dir.join("monitor.json"))?;
        std::fs::write(dir.join("shim.pid"), "123")?;
        assert!(pods.list().await.is_err(), "no fallback to legacy PID files");
        Ok(())
    }

    #[tokio::test]
    async fn monitor_inflight_launch_preserves_inventory_and_blocks_duplicate_attempts() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let (meta, owner) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        let guard = monitor_lifecycle::lock(&dir)?;
        std::fs::remove_file(dir.join("monitor.json"))?;
        let sandbox = pods.sandbox_dir(&meta.sandbox);
        std::fs::create_dir(&sandbox)?;
        write_json(&sandbox.join("meta.json"), &SandboxMeta {
            id: meta.sandbox.clone(), monitor: Monitor::CURRENT, ..Default::default()
        })?;
        let mut other = meta.clone();
        other.id = "unrelated".into();
        other.sandbox = "another".into();
        other.name = "worker".into();
        other.cgroup = "/litek8s/podanother/unrelated".into();
        other.monitor = Monitor::Legacy;
        let other_dir = pods.container_dir(&other.id);
        std::fs::create_dir(&other_dir)?;
        write_json(&other_dir.join("meta.json"), &other)?;
        let inventory = pods.list().await?;
        assert!(inventory.iter().any(|c| c.id == meta.id && c.state == RuntimeContainerState::Running));
        assert!(inventory.iter().any(|c| c.id == other.id));
        let retry = ContainerSpec {
            name: meta.name.clone(), labels: meta.labels.clone(), image: MONITOR_IMAGE.into(), ..Default::default()
        };
        assert!(pods.run_container(&meta.sandbox, &retry).await.is_err());
        assert!(pods.remove(&meta.id).await.is_err());
        assert_eq!(pods.containers()?.len(), 2);
        let mut exits = pods.exits();
        pods.watch_existing_containers()?;
        owner.publish(&dir)?;
        drop(guard);
        assert_eq!(pods.run_container(&meta.sandbox, &retry).await?, meta.id);
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), exits.next()).await?, Some(meta.id));
        assert!(dir.join("monitor.cleaned").is_file());
        Ok(())
    }

    #[tokio::test]
    async fn monitor_removal_waits_for_cleanup_lock() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let (meta, _) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        let guard = monitor_lifecycle::lock(&dir)?;
        let removal = pods.remove(&meta.id);
        tokio::pin!(removal);
        assert!(tokio::time::timeout(Duration::from_millis(60), &mut removal).await.is_err());
        assert!(dir.exists());
        drop(guard);
        tokio::time::timeout(Duration::from_secs(2), removal).await??;
        assert!(!dir.exists());
        Ok(())
    }

    #[tokio::test]
    async fn monitor_launch_locks_before_mounts_and_recovers_preparation_failure() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let (meta, _) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        std::fs::remove_dir_all(&dir)?;
        let result = pods.launch_container(&meta.id, &ContainerSpec::default(), None, None, |dir| {
            assert!(monitor_lifecycle::lock(dir).is_err());
            assert!(dir.join(CREATING_MARKER).exists());
            std::fs::create_dir(dir.join("rootfs"))?;
            Ok(meta.clone())
        }, |dir| {
            std::fs::create_dir(dir.join("upper"))?;
            bail!("mount preparation failed")
        }).await;
        assert!(result.unwrap_err().to_string().contains("mount preparation failed"));
        assert!(!dir.exists());
        Ok(())
    }

    #[tokio::test]
    async fn failed_legacy_crun_delete_leaves_the_attempt_available_for_retry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut pods = open(root.path());
        Arc::get_mut(&mut pods.inner).unwrap().crun = "/usr/bin/false".into();
        let (mut meta, _) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        meta.monitor = Monitor::Legacy;
        std::fs::remove_file(dir.join("monitor.json"))?;
        write_json(&dir.join("meta.json"), &meta)?;
        write_json(&dir.join("exit.json"), &json!({"exitCode": 0, "finishedAt": "2026-01-01T00:00:00Z"}))?;
        let state = pods.inner.state_root.join(&meta.id);
        std::fs::create_dir_all(&state)?;
        assert!(pods.remove(&meta.id).await.unwrap_err().to_string().contains("delete abandoned crun state"));
        assert_eq!(pods.list().await?[0].id, meta.id);
        std::fs::remove_dir(&state)?;
        pods.remove(&meta.id).await?;
        assert!(pods.list().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn monitor_death_reclaims_crun_and_mounts_before_exit_but_keeps_logs() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let mut pods = open(root.path());
        let command = root.path().join("crun");
        std::fs::write(&command, "#!/bin/sh\ntest \"$3 $4 $5\" = 'delete -f attempt' || exit 42\nrmdir \"$2/$5\"\n")?;
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700))?;
        Arc::get_mut(&mut pods.inner).unwrap().crun = command;
        let (meta, _) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        let state = pods.inner.state_root.join(&meta.id);
        std::fs::create_dir_all(&state)?;
        std::fs::create_dir(dir.join("upper"))?;
        std::fs::write(dir.join("log"), "last output")?;
        let cgroup = pods.workload_cgroup(&meta)?;
        std::fs::create_dir_all(&cgroup)?;
        std::fs::write(cgroup.join("cgroup.events"), "populated 1\n")?;
        std::fs::write(cgroup.join("cgroup.kill"), "")?;
        let mut exits = pods.exits();
        pods.watch_existing_containers()?;
        tokio::time::timeout(Duration::from_secs(3), async {
            while std::fs::read_to_string(cgroup.join("cgroup.kill")).unwrap() != "1" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        assert!(state.exists() && !dir.join("exit.json").exists());
        assert_eq!(exits.next().now_or_never(), None);
        std::fs::write(cgroup.join("cgroup.events"), "populated 0\n")?;
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), exits.next()).await?, Some(meta.id.clone()));
        assert!(!state.exists() && !dir.join("upper").exists());
        assert_eq!(std::fs::read_to_string(dir.join("log"))?, "last output");
        let info = pods.inspect(&meta.id).await?.unwrap();
        assert_eq!(info.exit_code, Some(255));
        assert!(info.error.unwrap().contains("shim"));
        pods.watch_existing_containers()?;
        assert!(tokio::time::timeout(Duration::from_millis(100), exits.next()).await.is_err());
        pods.remove(&meta.id).await?;
        assert!(!dir.exists());
        Ok(())
    }

    #[tokio::test]
    async fn monitor_recovery_preserves_real_exit_and_only_reports_it_once() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let (meta, _) = monitor_bundle(&pods)?;
        let dir = pods.container_dir(&meta.id);
        let exit = json!({"exitCode":137,"oomKilled":true,"oomLocal":false,"finishedAt":"2026-01-01T00:00:01Z"});
        write_json(&dir.join("exit.json"), &exit)?;
        let mut exits = pods.exits();
        pods.watch_existing_containers()?;
        pods.watch_existing_containers()?;
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), exits.next()).await?, Some(meta.id.clone()));
        assert!(pods.take_node_oom());
        assert_eq!(read_json::<Value>(&dir.join("exit.json")), Some(exit));
        assert!(tokio::time::timeout(Duration::from_millis(150), exits.next()).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn monitor_adopts_pause_published_before_agent_ack_and_rejects_unknown_versions() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let mut meta = SandboxMeta { id: "pause".into(), monitor: Monitor::CURRENT, ..Default::default() };
        let dir = pods.sandbox_dir(&meta.id);
        std::fs::create_dir(&dir)?;
        write_json(&dir.join("meta.json"), &meta)?;
        let (_, mut owner) = monitor_bundle(&pods)?;
        owner.launch = Launch::Pause { sandbox: meta.id.clone() };
        owner.publish(&dir)?;
        let adopted = pods.read_sandbox_meta_strict(&meta.id)?.unwrap();
        assert_eq!(adopted.pause_pid, Some(owner.process.pid));
        assert!(pods.shared_pid_namespace(&mut meta).await.is_err(), "never replace a dead PID namespace");
        meta.monitor = Monitor::Standalone { version: 999 };
        write_json(&dir.join("meta.json"), &meta)?;
        assert!(pods.sandboxes().is_err());
        assert!(pods.remove(&meta.id).await.is_err());
        assert!(dir.join("monitor.json").exists());
        Ok(())
    }

    fn open(root: &std::path::Path) -> CrunPods {
        std::fs::create_dir_all(root.join("sandboxes")).unwrap();
        let subnet = net::Subnet::parse("10.42.0.0/24").unwrap();
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        CrunPods {
            inner: Arc::new(Inner {
                root: root.to_path_buf(),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: None,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                cgroup_root: root.join("cgroups"),
                inventory: Mutex::new(()),
                watching: Default::default(),
                crun: PathBuf::from("crun"),
                state_root: root.join("state"),
                images: Some(Arc::new(image::ImageStore::open(&root.join("images")).unwrap())),
                ipam: Some(Mutex::new(
                    net::Ipam::open(&root.join("ipam"), subnet).unwrap(),
                )),
                cni: None,
                subnet: Some(subnet),
                mtu: 1500,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::new(HashMap::new()),
                hostports: tokio::sync::Mutex::new(()),
                apparmor: false,
                cni_delete_failures: Mutex::new(0),
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        }
    }

    #[tokio::test]
    async fn supplemental_groups_policy_applies_to_the_bundle_and_saved_exec_process() -> Result<()> {
        use crate::kube::agent::{Agent, AgentConfig, podcert_e2e::{FakeRuntime, eventually}, pod::PodMsg};

        for (policy, use_image_user) in [(Some("Strict"), false), (Some("Merge"), false), (None, false), (Some("Strict"), true)] {
            let root = tempfile::tempdir()?;
            let agent = Agent::new(FakeRuntime::with_resize(), AgentConfig {
                node_name: "test".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "test"}}),
                node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false,
                enable_dra: false, service_dataplane: Default::default(),
            });
            let _frames = agent.install_test_link();
            let mut security = json!({"supplementalGroups": [4200, 4200], "fsGroup": 4300});
            if use_image_user {
                security["runAsGroup"] = json!(1400);
            } else {
                security["runAsUser"] = json!(1200);
            }
            if let Some(policy) = policy {
                security["supplementalGroupsPolicy"] = json!(policy);
            }
            agent.upsert(json!({
                "metadata": {"uid": "pod-1", "name": "job", "namespace": "app"},
                "spec": {"securityContext": security, "containers": [{"name": "app", "image": "cached:test", "command": ["id"]}]},
            }));
            let spec = eventually("Pod container spec", || agent.runtime().containers.lock().unwrap().values().next().cloned()).await;
            agent.tell("pod-1", PodMsg::Delete { force: false });
            eventually("Pod cleanup", || (!agent.has_worker("pod-1")).then_some(())).await;

            let runtime = open(root.path());
            let dir = runtime.container_dir("test");
            let etc = dir.join("rootfs/etc");
            std::fs::create_dir_all(&etc)?;
            std::fs::write(etc.join("passwd"), "app:x:1200:1300::/:/bin/sh\n")?;
            std::fs::write(etc.join("group"), "sensitive:x:4100:app\n")?;
            let meta = runtime.configure_container(ContainerBundle {
                id: "test", dir: &dir, sandbox: &SandboxMeta::default(), spec: &spec, pid: spec::PidNamespace::New,
                image: &spec::ImageConfig { user: Some("app".into()), ..Default::default() }, image_id: "image",
            }, || Ok(Vec::new()))?;
            let config: Value = serde_json::from_slice(&std::fs::read(dir.join("config.json"))?)?;
            let gid = if use_image_user { 1400 } else { 1300 };
            let groups = if policy == Some("Strict") { vec![gid, 4200, 4300] } else { vec![gid, 4100, 4200, 4300] };
            assert_eq!(config["process"]["user"], json!({"uid": 1200, "gid": gid, "additionalGids": groups}), "{policy:?}");
            assert_eq!(meta.process["user"], config["process"]["user"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn supplemental_groups_policy_inspects_the_saved_process_only_after_start() -> Result<()> {
        let root = tempfile::tempdir()?;
        let runtime = open(root.path());
        let (mut meta, _) = monitor_bundle(&runtime)?;
        let dir = runtime.container_dir(&meta.id);
        meta.process = json!({"user": {"uid": 1200, "gid": 1300, "additionalGids": [1300, 4200, 4300]}});
        write_json(&dir.join("meta.json"), &meta)?;
        let before = runtime.inspect(&meta.id).await?.context("unstarted container")?;
        assert!(serde_json::to_value(before)?["initial_user"].is_null());
        std::fs::write(dir.join("started"), "2026-01-01T00:00:00Z")?;
        let after = runtime.inspect(&meta.id).await?.context("saved container")?;
        assert_eq!(serde_json::to_value(after)?["initial_user"],
            json!({"uid": 1200, "gid": 1300, "supplementalGroups": [1300, 4200, 4300]}));
        Ok(())
    }

    #[test]
    fn crun_pod_cgroup_enforces_pod_and_complete_aggregate_limits() -> Result<()> {
        use std::fs;
        let root = tempfile::tempdir()?;
        let pods = open(root.path());
        let base = &pods.inner.cgroup_root;
        let pod = base.join("litek8s/podtest_uid");
        fs::create_dir_all(&pod)?;
        for dir in [base.clone(), base.join("litek8s"), pod.clone()] {
            fs::write(dir.join("cgroup.subtree_control"), "cpu memory pids")?;
        }
        fs::write(pod.join("cpu.weight"), "100")?;
        fs::write(pod.join("cpu.max"), "max 100000")?;
        fs::write(pod.join("memory.max"), "max")?;
        fs::write(pod.join("memory.current"), "0")?;
        let runtime = crate::kube::agent::runtime::NodeRuntime::Crun(pods);
        let apply = |spec: Value| runtime.apply_pod_cgroup("test-uid", &spec);
        let values = || ["cpu.weight", "cpu.max", "memory.max"].map(|file| fs::read_to_string(pod.join(file)).unwrap());
        let limit = json!({"cpu":"100m","memory":"100Mi"});
        apply(json!({"resources":{"requests":{"cpu":"50m","memory":"50Mi"},"limits":limit},"containers":[{}]}))?;
        assert_eq!(values(), ["2", "10000 100000", "104857600"]);
        apply(json!({"resources":{"requests":limit,"limits":limit},"containers":[{}]}))?;
        assert_eq!(values(), ["4", "10000 100000", "104857600"]);
        let app = json!({"resources":{"limits":limit}});
        let helper = json!({"resources":{"limits":{"cpu":"20m","memory":"20Mi"}}});
        apply(json!({"containers":[app, helper]}))?;
        assert_eq!(values(), ["5", "12000 100000", "125829120"]);
        apply(json!({"containers":[app],"initContainers":[
            {"restartPolicy":"Always","resources":helper["resources"]},
            {"resources":{"limits":{"cpu":"150m","memory":"125Mi"}}}
        ]}))?;
        assert_eq!(values(), ["7", "17000 100000", "152043520"]);
        apply(json!({"containers":[app, {"resources":{"limits":{"cpu":"20m"}}}]}))?;
        assert_eq!(values(), ["5", "12000 100000", "max"]);
        apply(json!({"resources":{"requests":limit},"containers":[{}]}))?;
        assert_eq!(values(), ["4", "max 100000", "max"]);
        fs::write(pod.join("memory.current"), "104857600")?;
        assert!(apply(json!({"containers":[app]})).is_err());
        assert_eq!(values(), ["4", "max 100000", "max"]);
        assert!(runtime.apply_pod_cgroup("a/../../b", &json!({"containers":[app]})).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn pod_resize_crun_update_recovers_a_failed_command_on_rollback() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir()?;
        let mut pods = open(root.path());
        let command = root.path().join("crun");
        std::fs::write(&command, r#"#!/bin/sh
test "$3" = update && test "$4" = --resources || exit 42
cp "$5" "$0.last-update" || exit 43
test ! -f "$0.fail"
"#)?;
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700))?;
        let inner = Arc::get_mut(&mut pods.inner).unwrap();
        inner.crun = command;

        let id = "workload";
        let original = json!({"requests":{"cpu":"100m"}, "limits":{"cpu":"200m","memory":"32Mi"}});
        let desired = json!({"requests":{"cpu":"150m"}, "limits":{"cpu":"300m","memory":"16Mi"}});
        let meta = ContainerMeta {
            keep_stdin_open: false,
            monitor: Monitor::Legacy,
            id: id.into(), name: "app".into(), labels: HashMap::new(), sandbox: "sandbox".into(),
            image_id: "image".into(), cgroup: "/litek8s/podsandbox/workload".into(), process: Value::Null,
            applied_limits: None,
            pod_resources: Some(original.clone()), restarting_for_resize: false, resource_update_fields: Vec::new(),
        };
        let bundle = pods.container_dir(id);
        let cgroup = pods.workload_cgroup(&meta)?;
        std::fs::create_dir_all(&bundle)?;
        std::fs::create_dir_all(&cgroup)?;
        std::fs::write(cgroup.join("cgroup.events"), "populated 1\n")?;
        std::fs::write(cgroup.join("memory.current"), "8388608\n")?;
        std::fs::write(cgroup.join("memory.max"), "33554432\n")?;
        write_json(&bundle.join("meta.json"), &meta)?;

        let runtime = crate::kube::agent::runtime::NodeRuntime::Crun(pods.clone());
        assert!(runtime.supports_resize());
        let fault = root.path().join("crun.fail");
        std::fs::write(&fault, "")?;
        assert!(runtime.update_resources(id, declared_target(&original), declared_target(&desired), "resize:compatible").await.is_err());
        let interrupted = runtime.inspect(id).await?.unwrap();
        assert!(interrupted.resource_update_pending);
        assert_eq!(interrupted.pod_resources.as_ref(), Some(&original));
        let sent: Value = read_json(&root.path().join("crun.last-update")).context("missing update payload")?;
        assert_eq!(sent["cpu"]["quota"], 30_000);
        assert_eq!(sent["memory"]["limit"], 16_777_216);

        std::fs::remove_file(fault)?;
        runtime.update_resources(id, declared_target(&original), declared_target(&original), "resize:compatible").await?;
        let sent: Value = read_json(&root.path().join("crun.last-update")).context("missing rollback payload")?;
        assert_eq!(sent["cpu"]["quota"], 20_000);
        assert_eq!(sent["memory"]["limit"], 33_554_432);
        let restored = runtime.inspect(id).await?.unwrap();
        assert!(!restored.resource_update_pending);
        assert_eq!(restored.pod_resources, Some(original));
        assert_eq!(restored.state, RuntimeContainerState::Running);
        assert_eq!(pods.container_meta(id).unwrap().labels[LABEL_HASH], "resize:compatible");
        runtime.mark_resize_restart(id)?;
        assert!(runtime.inspect(id).await?.unwrap().restarting_for_resize);
        Ok(())
    }

    #[tokio::test]
    async fn inventory_errors_do_not_hide_runtime_objects_during_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let pods = open(root.path());
        let child = pods.container_dir("unconfirmed-child");
        std::fs::create_dir_all(&child).unwrap();
        assert!(pods.list().await.unwrap_err().to_string().contains("meta.json"));
        std::fs::remove_dir(&child).unwrap();

        let sandbox = pods.sandbox_dir("unconfirmed-sandbox");
        std::fs::create_dir_all(&sandbox).unwrap();
        std::fs::write(sandbox.join("meta.json"), b"invalid").unwrap();
        assert!(pods.list().await.unwrap_err().to_string().contains("invalid runtime metadata"));
        std::fs::remove_dir_all(&sandbox).unwrap();
        assert!(pods.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn stopped_sandbox_retries_failed_cni_and_ipam_release() {
        let root = tempfile::tempdir().unwrap();
        let pods = open(root.path());
        let id = "sb-1";
        std::fs::create_dir_all(pods.sandbox_dir(id)).unwrap();
        let ip = pods
            .inner
            .ipam
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .allocate(id)
            .unwrap();
        assert!(root.path().join("ipam").join(ip.to_string()).exists());
        let meta = SandboxMeta {
            id: id.into(),
            name: "job".into(),
            stopped: true,
            pause_pid: None,
            cni: Some(super::cni::test_attachment(id)),
            ip: Some(ip.to_string()),
            ..SandboxMeta::default()
        };
        write_json(&pods.sandbox_dir(id).join("meta.json"), &meta).unwrap();
        *pods.inner.cni_delete_failures.lock().unwrap() = 1;

        let error = pods.stop(id, Duration::from_secs(1)).await.unwrap_err();
        assert!(error.to_string().contains("CNI DEL failed"), "{error:#}");
        let stored: SandboxMeta = read_json(&pods.sandbox_dir(id).join("meta.json")).unwrap();
        assert!(
            stored.stopped,
            "the sandbox stays stopped while cleanup is pending"
        );
        assert!(stored.cni.is_some(), "a failed CNI DEL stays attached");
        assert!(
            stored.pause_pid.is_none(),
            "retrying cleanup must not start the pause process"
        );
        assert!(
            root.path().join("ipam").join(ip.to_string()).exists(),
            "IPAM stays reserved when DEL fails"
        );

        pods.stop(id, Duration::from_secs(1)).await.unwrap();
        let stored: SandboxMeta = read_json(&pods.sandbox_dir(id).join("meta.json")).unwrap();
        assert!(stored.stopped);
        assert!(stored.cni.is_none());
        assert!(stored.pause_pid.is_none());
        assert!(!root.path().join("ipam").join(ip.to_string()).exists());
        assert!(!root.path().join("containers").exists());

        pods.stop(id, Duration::from_secs(1)).await.unwrap();
        let stored: SandboxMeta = read_json(&pods.sandbox_dir(id).join("meta.json")).unwrap();
        assert!(stored.pause_pid.is_none());
        assert!(stored.cni.is_none());
        assert_eq!(*pods.inner.cni_delete_failures.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn strict_inventory_recovers_prelaunch_records_and_keeps_committed_uncertainty() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("containers")).unwrap();
        let pods = open(root.path());

        // Existing persisted committed records (no pre-launch marker) are preserved.
        let committed_sb = pods.sandbox_dir("sb-existing");
        std::fs::create_dir_all(&committed_sb).unwrap();
        write_json(
            &committed_sb.join("meta.json"),
            &SandboxMeta {
                id: "sb-existing".into(),
                name: "existing".into(),
                stopped: true,
                ..SandboxMeta::default()
            },
        )
        .unwrap();

        let committed_ctr = pods.container_dir("ctr-existing");
        std::fs::create_dir_all(&committed_ctr).unwrap();
        write_json(
            &committed_ctr.join("meta.json"),
            &ContainerMeta {
                keep_stdin_open: false,
                monitor: Monitor::Legacy,
                id: "ctr-existing".into(),
                name: "app".into(),
                labels: HashMap::new(),
                sandbox: "sb-existing".into(),
                image_id: "img".into(),
                cgroup: "/litek8s/podsb_existing/ctr-existing".into(),
                process: Value::Null,
                applied_limits: None,
                pod_resources: None,
                restarting_for_resize: false,
                resource_update_fields: Vec::new(),
            },
        )
        .unwrap();

        // Interrupted sandbox staging directory is recovered cleanly.
        let staged_sb = root.path().join("sandboxes").join(format!("{CREATING_PREFIX}sb-interrupted"));
        std::fs::create_dir_all(staged_sb.join("shm")).unwrap();

        // Interrupted container staging directory and marked pre-launch directories are recovered.
        let staged_ctr = root.path().join("containers").join(format!("{CREATING_PREFIX}ctr-staged"));
        std::fs::create_dir_all(&staged_ctr).unwrap();
        std::fs::write(staged_ctr.join(CREATING_MARKER), b"").unwrap();

        let legacy_staged = root.path().join("containers").join(format!("{CREATING_PREFIX}random"));
        std::fs::create_dir_all(&legacy_staged).unwrap();
        write_json(&legacy_staged.join("meta.json"), &ContainerMeta {
            keep_stdin_open: false,
            monitor: Monitor::Legacy,
            id: "ctr-legacy".into(),
            name: "app".into(),
            labels: HashMap::new(),
            sandbox: "sb-existing".into(),
            image_id: "img".into(),
            cgroup: "/litek8s/podsb_existing/ctr-legacy".into(),
            process: Value::Null,
            applied_limits: None,
            pod_resources: None,
            restarting_for_resize: false,
            resource_update_fields: Vec::new(),
        }).unwrap();

        let prelaunch_ctr = pods.container_dir("ctr-prelaunch");
        std::fs::create_dir_all(&prelaunch_ctr).unwrap();
        std::fs::write(prelaunch_ctr.join(CREATING_MARKER), b"").unwrap();

        let prelaunch_with_meta = pods.container_dir("ctr-prelaunch-meta");
        std::fs::create_dir_all(&prelaunch_with_meta).unwrap();
        std::fs::write(prelaunch_with_meta.join(CREATING_MARKER), b"").unwrap();
        write_json(
            &prelaunch_with_meta.join("meta.json"),
            &ContainerMeta {
                keep_stdin_open: false,
                monitor: Monitor::Legacy,
                id: "ctr-prelaunch-meta".into(),
                name: "app".into(),
                labels: HashMap::new(),
                sandbox: "sb-existing".into(),
                image_id: "img".into(),
                cgroup: "/litek8s/podsb_existing/ctr-prelaunch-meta".into(),
                process: Value::Null,
                applied_limits: None,
                pod_resources: None,
                restarting_for_resize: false,
                resource_update_fields: Vec::new(),
            },
        )
        .unwrap();

        let listed = pods.list().await.unwrap();
        let ids: HashSet<_> = listed.into_iter().map(|c| c.id).collect();
        assert_eq!(ids, HashSet::from(["sb-existing".to_string(), "ctr-existing".to_string()]));
        assert!(!staged_sb.exists());
        assert!(!staged_ctr.exists());
        assert!(!legacy_staged.exists());
        assert!(!prelaunch_ctr.exists());
        assert!(!prelaunch_with_meta.exists());

        // A marked directory with launch artifacts cannot be proven pre-launch
        // and must surface uncertainty instead of being deleted.
        let launched = pods.container_dir("ctr-launched-artifact");
        std::fs::create_dir_all(&launched).unwrap();
        std::fs::write(launched.join(CREATING_MARKER), b"").unwrap();
        std::fs::write(launched.join("log"), b"2026-01-01T00:00:00Z stdout F hello\n").unwrap();
        assert!(pods.list().await.is_err());
        assert!(launched.exists());
        std::fs::remove_dir_all(&launched).unwrap();

        // A committed directory without marker and without meta.json still errors.
        let broken = pods.container_dir("ctr-missing-meta");
        std::fs::create_dir_all(&broken).unwrap();
        assert!(pods.list().await.is_err());
        assert!(broken.exists());
        std::fs::remove_dir_all(&broken).unwrap();

        let meta = pods.container_meta("ctr-existing").unwrap();
        std::fs::create_dir_all(pods.workload_cgroup(&meta).unwrap()).unwrap();
        assert!(pods.list().await.is_err(), "an existing cgroup with no events file is uncertain");
        assert!(committed_ctr.exists());
    }

    #[tokio::test]
    async fn recorded_init_exit_cleans_descendants_before_reporting() {
        let root = tempfile::tempdir().unwrap();
        let pods = open(root.path());
        let id = "ctr-descendant";
        let dir = pods.container_dir(id);
        std::fs::create_dir_all(&dir).unwrap();
        let meta = ContainerMeta {
            keep_stdin_open: false,
            monitor: Monitor::Legacy,
            id: id.into(),
            name: "init".into(),
            labels: HashMap::new(),
            sandbox: "sb-1".into(),
            image_id: "img".into(),
            cgroup: format!("/litek8s/podsb_1/{id}"),
            process: Value::Null,
            applied_limits: None,
            pod_resources: None,
            restarting_for_resize: false,
            resource_update_fields: Vec::new(),
        };
        write_json(&dir.join("meta.json"), &meta).unwrap();
        let cgroup = pods.workload_cgroup(&meta).unwrap();
        std::fs::create_dir_all(&cgroup).unwrap();
        let events = cgroup.join("cgroup.events");
        let kill = cgroup.join("cgroup.kill");
        std::fs::write(&events, "populated 1\n").unwrap();
        std::fs::write(&kill, "").unwrap();
        std::fs::write(dir.join("log"), "2026-01-01T00:00:01Z stdout F init complete\n").unwrap();
        let mut exits = pods.exits();
        pods.watch_exit(id.into(), None, cgroup);
        tokio::task::yield_now().await;
        assert_eq!(std::fs::read_to_string(&kill).unwrap(), "");
        write_json(&dir.join("exit.json"), &serde_json::json!({
            "exitCode": 0, "finishedAt": "2026-01-01T00:00:01Z",
        })).unwrap();
        tokio::select! {
            exit = exits.next() => panic!("exit reported while the cgroup was populated: {exit:?}"),
            result = tokio::time::timeout(Duration::from_secs(3), async {
                while std::fs::read_to_string(&kill).unwrap() != "1" {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.unwrap(),
        }
        assert_eq!(pods.inspect(id).await.unwrap().unwrap().state, RuntimeContainerState::Running);
        assert_eq!(exits.next().now_or_never(), None);
        std::fs::write(&events, "populated 0\n").unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), exits.next()).await.unwrap().as_deref(),
            Some(id),
        );
        let info = pods.inspect(id).await.unwrap().unwrap();
        assert_eq!(info.state, RuntimeContainerState::Exited);
        assert_eq!(info.exit_code, Some(0));
        assert!(dir.join("log").is_file());
    }

    #[tokio::test]
    async fn connect_rejects_retired_or_missing_sandbox() {
        let root = tempfile::tempdir().unwrap();
        let pods = open(root.path());
        let id = "sb-old";
        let dir = pods.sandbox_dir(id);
        std::fs::create_dir_all(&dir).unwrap();
        write_json(&dir.join("meta.json"), &SandboxMeta {
            id: id.into(), stopped: true, host_network: true, ..Default::default()
        }).unwrap();
        for sandbox in [id, "sb-missing"] {
            assert_eq!(pods.connect(sandbox, 8080).await.unwrap_err().kind(), std::io::ErrorKind::NotConnected);
        }
    }

    #[tokio::test]
    async fn stop_kills_recorded_cgroup_after_grace_and_preserves_logs() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("containers")).unwrap();
        let mut pods = open(root.path());
        // Simulate crun failing because the container init process is gone.
        let inner = Arc::get_mut(&mut pods.inner).unwrap();
        inner.crun = PathBuf::from("/usr/bin/false");

        let id = "ctr-orphan-descendant";
        let rel_cgroup = format!("/litek8s/podsb_1/{id}");
        let dir = pods.container_dir(id);
        std::fs::create_dir_all(&dir).unwrap();
        let cgroup = pods.cgroup_dir(&rel_cgroup);
        std::fs::create_dir_all(&cgroup).unwrap();
        let events = cgroup.join("cgroup.events");
        let kill = cgroup.join("cgroup.kill");
        std::fs::write(&events, "populated 1\nfrozen 0\n").unwrap();
        std::fs::write(&kill, "").unwrap();
        std::fs::write(dir.join("log.1"), "2026-01-01T00:00:00Z stdout F earlier\n").unwrap();
        std::fs::write(dir.join("log"), "2026-01-01T00:00:01Z stdout F latest\n").unwrap();
        write_json(
            &dir.join("meta.json"),
            &ContainerMeta {
                keep_stdin_open: false,
                monitor: Monitor::Legacy,
                id: id.into(),
                name: "app".into(),
                labels: HashMap::new(),
                sandbox: "sb-1".into(),
                image_id: "img".into(),
                cgroup: rel_cgroup,
                process: Value::Null,
                applied_limits: None,
                pod_resources: None,
                restarting_for_resize: false,
                resource_update_fields: Vec::new(),
            },
        )
        .unwrap();

        let grace = Duration::from_millis(50);
        let start = tokio::time::Instant::now();
        let mut exits = pods.exits();
        pods.watch_exit(id.into(), None, cgroup.clone());
        let stop = pods.stop(id, grace);
        tokio::pin!(stop);
        tokio::select! {
            result = &mut stop => panic!("stop returned before the cgroup was empty: {result:?}"),
            exit = exits.next() => panic!("exit reported while the cgroup was populated: {exit:?}"),
            result = tokio::time::timeout(Duration::from_secs(3), async {
                while std::fs::read_to_string(&kill).unwrap() != "1" {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.unwrap(),
        }
        assert!(start.elapsed() >= grace);
        std::fs::write(&events, "populated 0\nfrozen 0\n").unwrap();
        stop.await.unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), exits.next()).await.unwrap().as_deref(),
            Some(id),
        );
        assert!(!pods.container_running(&pods.container_meta(id).unwrap()).unwrap());

        // Bundle and logs are preserved after confirmed stop.
        assert!(dir.join("meta.json").exists());
        assert!(dir.join("log.1").exists());
        assert!(dir.join("log").exists());
        let mut stream = pods.logs(id, LogOptions::default());
        let mut collected = String::new();
        while let Some(chunk) = stream.next().await {
            let (_, bytes) = chunk.unwrap();
            collected.push_str(&String::from_utf8_lossy(&bytes));
        }
        assert!(collected.contains("earlier"), "{collected:?}");
        assert!(collected.contains("latest"), "{collected:?}");
    }
}
