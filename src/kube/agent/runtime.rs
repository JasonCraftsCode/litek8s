//! The container runtime the node agent drives, behind a small trait so a
//! daemonless backend (crun/litecontainer) can replace Docker later.
//!
//! A pod is a *sandbox* container that owns the network namespace (and the
//! hostname, `/etc/hosts`, `/etc/resolv.conf`) plus one container per pod
//! container joined to it. The trait speaks in those terms only; everything
//! Kubernetes-specific stays in the agent.

pub use super::proxy::kernel::RuleUpdate;

use std::collections::HashMap;
use std::sync::Arc;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use bollard::Docker;
use sha2::{Digest, Sha256};
use bollard::container::{
    Config, CreateContainerOptions, InspectContainerOptions, KillContainerOptions, ListContainersOptions, LogOutput,
    LogsOptions, MemoryStatsStats, RemoveContainerOptions, StartContainerOptions, StatsOptions,
};
use bollard::errors::Error as BollardError;
use bollard::exec::{CreateExecOptions, ResizeExecOptions, StartExecOptions, StartExecResults};
use bollard::image::CreateImageOptions;
use bollard::models::{
    HostConfig, Mount, MountBindOptions, MountBindOptionsPropagationEnum, MountTmpfsOptions, MountTypeEnum,
    MountVolumeOptions, PortBinding,
};
use bollard::network::CreateNetworkOptions;
use bollard::system::EventsOptions;
use bollard::volume::{CreateVolumeOptions, RemoveVolumeOptions};
use futures_util::stream::{BoxStream, StreamExt};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// Effective child cgroup limits. Zero denotes unlimited. Keep these
/// separate from the container's declared requirements in API status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerLimits {
    pub nano_cpus: i64,
    pub memory: i64,
}

impl ContainerLimits {
    pub(super) fn resolve(declared: &serde_json::Value, budget: &serde_json::Value) -> Self {
        use crate::kube::resize;
        Self {
            nano_cpus: resize::cpu_limit(declared).filter(|n| *n > 0)
                .or_else(|| resize::cpu_limit(budget)).unwrap_or(0),
            memory: resize::memory_limit(declared).or_else(|| resize::memory_limit(budget)).unwrap_or(0),
        }
    }

    pub(super) fn from_spec(spec: &ContainerSpec) -> Self {
        Self { nano_cpus: spec.nano_cpus.unwrap_or(0), memory: spec.memory_limit.unwrap_or(0) }
    }

    pub(super) fn cpu_request(self, declared: &serde_json::Value) -> i64 {
        if declared["requests"].get("cpu").is_none() {
            self.nano_cpus / 1_000_000
        } else {
            crate::kube::resize::cpu_request(declared)
        }
    }
}

#[derive(Clone, Copy)]
pub struct ResourceTarget<'a> {
    pub declared: &'a serde_json::Value,
    pub limits: ContainerLimits,
}

pub const LABEL_POD_UID: &str = "litek8s.pod.uid";
pub const LABEL_POD_NAME: &str = "litek8s.pod.name";
pub const LABEL_POD_NAMESPACE: &str = "litek8s.pod.namespace";
pub const LABEL_CONTAINER: &str = "litek8s.container.name";
pub(super) const LABEL_RUNTIME_HANDLER: &str = "litek8s.runtime.handler";
pub const LABEL_ROLE: &str = "litek8s.role";
pub const LABEL_ATTEMPT: &str = "litek8s.container.attempt";
pub const LABEL_HASH: &str = "litek8s.container.hash";
pub(super) const LABEL_VOLUME_SOURCES_HASH: &str = "litek8s.container.volume-sources-hash";
pub(super) const LABEL_SERVICE_ENV_HASH: &str = "litek8s.container.service-env-hash";
/// The node whose agent made a container or volume (several agents may
/// share one runtime).
pub const LABEL_NODE: &str = "litek8s.node";
/// A volume backed by memory (`emptyDir.medium: Memory`).
pub(super) const LABEL_EMPTY_DIR_PUBLISH: &str = "litek8s.empty-dir-publish";
pub const LABEL_TMPFS: &str = "litek8s.tmpfs";
pub(super) const LABEL_TMPFS_BYTES: &str = "litek8s.tmpfs-bytes";
pub(super) const LABEL_EMPTY_DIR_GROUP: &str = "litek8s.empty-dir-group";

fn tmpfs_options(labels: &HashMap<String, String>) -> Result<String> {
    let mut options = "mode=1777".to_string();
    if let Some(bytes) = labels.get(LABEL_TMPFS_BYTES) {
        let bytes: u64 = bytes.parse().context("invalid emptyDir size")?;
        options.push_str(&format!(",size={bytes}"));
    }
    Ok(options)
}

/// Native runtimes own the volume root. Set the group before any container
/// starts so the kernel assigns it to new files and subdirectories.
pub(super) fn prepare_native_volume(dir: &std::path::Path, labels: &HashMap<String, String>) -> Result<()> {
    use super::crun::sys;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, fchown};
    let memory = labels.get(LABEL_TMPFS).is_some_and(|v| v == "true");
    if memory && !sys::is_mount_point(dir) {
        sys::mount_tmpfs_volume(dir, &tmpfs_options(labels)?)?;
    }
    if let Some(group) = labels.get(LABEL_EMPTY_DIR_GROUP) {
        let root = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir)?;
        fchown(&root, None, Some(group.parse()?))?;
        root.set_permissions(std::fs::Permissions::from_mode(if memory { 0o3777 } else { 0o2777 }))?;
    }
    #[cfg(target_os = "linux")]
    if labels.contains_key(LABEL_EMPTY_DIR_PUBLISH) && let Some(uid) = labels.get(LABEL_POD_UID)
        && let Some(volume) = dir.file_name().and_then(|n| n.to_str()) {
        super::volumes::empty_dir_publication(dir, uid, volume, false)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn unpublish_empty_dir(dir: &std::path::Path, name: &str) -> Result<()> {
    if name.starts_with("litek8s-ed-") && dir.try_exists()? {
        let path = dir.with_file_name(format!("{name}.labels"));
        if path.try_exists()? {
            let labels: HashMap<String, String> = serde_json::from_slice(&std::fs::read(path)?)?;
            if labels.contains_key(LABEL_EMPTY_DIR_PUBLISH) && let Some(uid) = labels.get(LABEL_POD_UID) {
                super::volumes::empty_dir_publication(dir, uid, name, true)?;
            }
        }
    }
    Ok(())
}

/// The AppArmor profile of `appArmorProfile: RuntimeDefault`.
pub const APPARMOR_DEFAULT: &str = "litek8s-default";

/// The network pods join, so they get an address of their own.
const POD_NETWORK: &str = "litek8s-pods";
const SANDBOX_IMAGE: &str = "busybox:1.36";
/// A small image with iptables (k3s's service load balancer), used as the
/// helper that edits NAT rules in Docker's host network namespace.
const PROXY_IMAGE: &str = "rancher/klipper-lb:v0.4.13";
const PROXY_CONTAINER: &str = "litek8s-service-proxy";

/// The local Docker (or Podman's Docker API): `$DOCKER_HOST`, else the
/// first socket of OrbStack, Docker Desktop or `/var/run/docker.sock` that
/// exists.
pub fn connect_docker() -> Result<Docker> {
    if let Some(host) = std::env::var("DOCKER_HOST").ok().filter(|h| !h.is_empty()) {
        if let Some(path) = host.strip_prefix("unix://") {
            return Docker::connect_with_unix(path, 120, bollard::API_DEFAULT_VERSION).with_context(|| format!("failed to connect to Docker on {host}"));
        }
        if host.starts_with("tcp://") || host.starts_with("http://") || host.starts_with("https://") {
            return Docker::connect_with_http(&host, 120, bollard::API_DEFAULT_VERSION).with_context(|| format!("failed to connect to Docker on {host}"));
        }
        bail!("unsupported DOCKER_HOST scheme in `{host}`");
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let candidates = home.iter().flat_map(|h| [h.join(".orbstack/run/docker.sock"), h.join(".docker/run/docker.sock")]).chain([std::path::PathBuf::from("/var/run/docker.sock")]);
    for candidate in candidates {
        if candidate.exists() {
            return Docker::connect_with_unix(&candidate.to_string_lossy(), 120, bollard::API_DEFAULT_VERSION)
                .with_context(|| format!("failed to connect to Docker on {}", candidate.display()));
        }
    }
    bail!("failed to locate a usable Docker socket; set DOCKER_HOST or ensure Docker is running")
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub enum MountSource {
    /// A directory or file on the node.
    Bind(String),
    /// A verified native mount or a pinned subPath. Never mkdir the source.
    Nfs { path: String, noexec: bool },
    /// A registered ext4 publication. Preserve node restrictions on remount.
    LocalMedia { path: String, subpath: Option<String> },
    /// A node path with an optional subPath that must be pinned before launch.
    HostPath { path: String, subpath: Option<String>, create_dir: bool },
    /// An existing bind source supplied by a device plugin or pinned by the worker.
    ExistingBind(String),
    /// A mount of an immutable filesystem from the runtime's image store.
    Image { path: std::path::PathBuf, subpath: Option<String> },
    /// A named runtime volume (emptyDir, persistent volumes).
    Volume { name: String, subpath: Option<String> },
    /// A memory-backed emptyDir owned by the guest sandbox.
    GuestMemory { name: String, subpath: Option<String> },
    Tmpfs,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MountSpec {
    pub source: MountSource,
    pub target: String,
    pub read_only: bool,
    pub propagation: Propagation,
}

/// A block device published for one of the container's volumeDevices.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BlockDeviceSpec {
    /// Native crun gets device numbers from the pinned descriptor.
    #[cfg(target_os = "linux")]
    #[serde(skip)]
    pub(super) pinned: Option<std::sync::Arc<std::fs::File>>,
    pub source: std::path::PathBuf,
    pub target: String,
    pub read_only: bool,
}

impl BlockDeviceSpec {
    pub fn permissions(&self) -> &'static str {
        if self.read_only { "r" } else { "rwm" }
    }
}

pub(super) fn block_device_metadata(path: &std::path::Path) -> Result<std::fs::Metadata> {
    use std::os::unix::fs::FileTypeExt;

    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("stat CSI block publish path {}", path.display()))?;
    anyhow::ensure!(
        metadata.file_type().is_block_device(),
        "CSI publish path {} is not a block device",
        path.display()
    );
    Ok(metadata)
}

/// A volume mount's `mountPropagation`.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Propagation {
    /// `None`: private.
    #[default]
    Private,
    /// Mounts the host makes later under the source show up in the container.
    HostToContainer,
    /// Both ways (privileged containers only).
    Bidirectional,
}

impl Propagation {
    pub fn parse(mode: &str) -> Self {
        match mode {
            "HostToContainer" => Self::HostToContainer,
            "Bidirectional" => Self::Bidirectional,
            _ => Self::Private,
        }
    }
}

/// Local boot cancellation never crosses the guest boundary. Only race waits
/// which can safely be dropped. VM launch and journaled teardown must finish.
#[derive(Clone, Debug, Default)]
pub(super) struct BootCancellation(pub(super) Option<tokio::sync::watch::Receiver<bool>>);

impl BootCancellation {
    pub(super) fn cancelled(&self) -> bool {
        self.0.as_ref().is_some_and(|rx| *rx.borrow())
    }

    #[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
    pub(super) async fn launch<T>(
        &self, start: impl Future<Output = Result<()>>, handshake: impl Future<Output = T>,
    ) -> Result<T> {
        anyhow::ensure!(!self.cancelled(), "microVM boot cancelled during Pod teardown");
        // Starting a process creates owned host resources. Settle the
        // launch before allowing the caller to unwind through cleanup.
        start.await?;
        self.wait(handshake).await
    }

    #[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
    pub(super) async fn wait<T>(&self, work: impl Future<Output = T>) -> Result<T> {
        let Some(mut rx) = self.0.clone() else { return Ok(work.await) };
        tokio::select! {
            biased;
            _ = rx.wait_for(|stop| *stop) => bail!("microVM boot cancelled during Pod teardown"),
            result = work => Ok(result),
        }
    }
}

#[tokio::test]
async fn microvm_cancel_during_process_start_settles_before_cleanup() {
    use futures_util::FutureExt;
    let (cancel, rx) = tokio::sync::watch::channel(false);
    let (finish, started) = tokio::sync::oneshot::channel();
    let boot = BootCancellation(Some(rx));
    let start = async {
        cancel.send_replace(true);
        started.await?;
        Ok(())
    };
    let launch = boot.launch(start, async { panic!("cancelled launch entered the handshake") });
    tokio::pin!(launch);
    assert!(launch.as_mut().now_or_never().is_none());
    assert!(boot.cancelled());
    finish.send(()).unwrap();
    assert!(launch.now_or_never().unwrap().is_err());
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SandboxSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selinux: Option<super::selinux::Labels>,
    #[serde(skip)]
    pub(super) boot_cancel: BootCancellation,
    pub name: String,
    pub hostname: String,
    /// `<hostname>.<subdomain>.<ns>.svc.<domain>` when the pod has a
    /// subdomain: listed before the hostname in `/etc/hosts`.
    pub fqdn: Option<String>,
    pub labels: HashMap<String, String>,
    pub host_network: bool,
    pub host_pid: bool,
    pub host_ipc: bool,
    pub share_process_namespace: bool,
    pub privileged: bool,
    pub runtime_handler: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm_budget: Option<VmBudget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_vm: Option<SharedVmSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_vm_requests: Option<(u64, u64)>,
    /// `name:ip` entries for `/etc/hosts` (`ip` may be `host-gateway`).
    pub extra_hosts: Vec<String>,
    /// (container port, host port, protocol)
    pub host_ports: Vec<(u16, u16, String)>,
    /// The `hostIP` of each entry of `host_ports` (empty: all addresses).
    pub host_port_ips: Vec<String>,
    pub dns_servers: Vec<String>,
    pub dns_search: Vec<String>,
    pub dns_options: Vec<String>,
    /// Volumes mounted into the sandbox too, so the agent can prepare them.
    pub mounts: Vec<MountSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filesystem_group: Option<FilesystemGroup>,
    /// Shared tmpfs mounts created before the guest starts its first container.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guest_memory_volumes: Vec<GuestMemoryVolume>,
    /// Pod sysctls (`spec.securityContext.sysctls`), set in the pod's
    /// network and IPC namespaces.
    pub sysctls: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct FilesystemGroup {
    pub gid: u32,
    pub only_on_mismatch: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GuestMemoryVolume {
    pub name: String,
    pub size_bytes: u64,
    pub fs_group: Option<u32>,
}

/// Dedicated guest limits and the resources reserved by its host process.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct VmBudget {
    pub memory_mib: usize,
    pub vcpus: u8,
    pub host_memory_bytes: u64,
    pub host_cpu_milli: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SharedVmSpec {
    pub class_uid: String,
    pub namespace_uid: String,
    pub cpu_milli: u64,
    pub memory_bytes: u64,
    pub idle_seconds: u64,
}

impl VmBudget {
    pub(super) const GUEST_SYSTEM_MIB: usize = 64;

    /// The scheduler must reserve the same host cgroup that crun will launch.
    /// Both resource aggregations already include RuntimeClass overhead.
    pub(crate) fn dedicated(spec: &serde_json::Value) -> Result<Self> {
        use crate::kube::resources::{limit_nanos, request_nanos, units};

        const MIB: i128 = 1024 * 1024;
        const GUEST_SYSTEM_BYTES: i128 = VmBudget::GUEST_SYSTEM_MIB as i128 * MIB;
        const HOST_HELPER_BYTES: i128 = 64 * MIB;
        let round_up = |value: i128, unit: i128| value / unit + i128::from(value % unit != 0);
        let memory = units(request_nanos(spec, "memory").max(limit_nanos(spec, "memory")));
        let memory_mib = round_up(memory + GUEST_SYSTEM_BYTES, MIB).max(crate::kube::microvm_shared::MIN_GUEST_MIB.into());
        let milli = |nanos: i128| round_up(nanos, 1_000_000);
        let cpu_request = milli(request_nanos(spec, "cpu"));
        let cpu_limit = milli(limit_nanos(spec, "cpu"));
        let host_cpu_milli = cpu_request.max(cpu_limit).max(250);
        Ok(Self {
            memory_mib: usize::try_from(memory_mib)?,
            vcpus: u8::try_from(round_up(host_cpu_milli, 1000).max(1))?,
            host_memory_bytes: u64::try_from(memory_mib * MIB + HOST_HELPER_BYTES)?,
            host_cpu_milli: u64::try_from(host_cpu_milli)?,
        })
    }

    pub(super) fn workload_memory_bytes(self, shared: Option<&SharedVmSpec>) -> u64 {
        let available = (self.memory_mib.saturating_sub(Self::GUEST_SYSTEM_MIB) as u64).saturating_mul(1_048_576);
        shared.map_or(available, |group| available.min(group.memory_bytes))
    }
}

#[test]
fn microvm_memory_volumes_respect_the_shared_workload_pool() {
    let budget = VmBudget { memory_mib: 256, vcpus: 1, host_memory_bytes: 320 << 20, host_cpu_milli: 350 };
    let mut group = SharedVmSpec {
        class_uid: "class".into(), namespace_uid: "namespace".into(), cpu_milli: 350,
        memory_bytes: 32 << 20, idle_seconds: 0,
    };
    assert_eq!(budget.workload_memory_bytes(None), 192 << 20);
    assert_eq!(budget.workload_memory_bytes(Some(&group)), 32 << 20);
    group.memory_bytes = 512 << 20;
    assert_eq!(budget.workload_memory_bytes(Some(&group)), 192 << 20);
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SandboxInfo {
    pub id: String,
    pub ip: Option<String>,
    pub ip_v6: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeviceMapping {
    pub host_path: String,
    pub container_path: String,
    pub permissions: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum SupplementalGroupsPolicy {
    Merge,
    Strict,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ContainerSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selinux: Option<super::selinux::Labels>,
    pub name: String,
    pub image: String,
    pub entrypoint: Option<Vec<String>>,
    pub cmd: Option<Vec<String>>,
    pub env: Vec<String>,
    pub working_dir: Option<String>,
    pub user: Option<String>,
    /// The Pod's primary GID override, even when it keeps the image user.
    pub run_as_group: Option<i64>,
    pub labels: HashMap<String, String>,
    pub mounts: Vec<MountSpec>,
    pub block_devices: Vec<BlockDeviceSpec>,
    pub tty: bool,
    pub stdin: bool,
    pub stdin_once: bool,
    pub privileged: bool,
    pub cap_add: Vec<String>,
    pub cap_drop: Vec<String>,
    pub read_only_rootfs: bool,
    pub memory_limit: Option<i64>,
    /// Linux OOM adjustment for a new Pod container process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oom_score_adj: Option<i32>,
    pub nano_cpus: Option<i64>,
    /// The CPU request, for the container's CPU weight.
    pub cpu_request_milli: Option<i64>,
    /// Pod resource requirements recorded with a bundled runtime attempt.
    pub pod_resources: Option<serde_json::Value>,
    pub sysctls: HashMap<String, String>,
    /// `allowPrivilegeEscalation: false`.
    pub no_new_privileges: bool,
    /// `seccompProfile: Unconfined` (otherwise the runtime's default filter).
    pub seccomp_unconfined: bool,
    /// The filter also refuses new user (and other) namespaces through
    /// `clone`, and `ptrace` and its relatives: pods of untrusted namespaces.
    pub seccomp_strict: bool,
    /// AppArmor profile to run under ([`APPARMOR_DEFAULT`] for the
    /// runtime's own: `appArmorProfile: RuntimeDefault`).
    pub apparmor_profile: Option<String>,
    /// `runAsNonRoot`: the container does not start as uid 0.
    pub run_as_non_root: bool,
    /// Processes and threads the container may have (the pod's
    /// `litek8s.dev/pids-limit` annotation).
    pub pids_limit: Option<i64>,
    /// The pod's `fsGroup` and `supplementalGroups`.
    pub supplemental_groups: Vec<u32>,
    /// Only Pod launches opt into Kubernetes group resolution. The Docker
    /// API also creates crun bundles and keeps Docker's USER semantics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplemental_groups_policy: Option<SupplementalGroupsPolicy>,
    /// `spec.shareProcessNamespace`: join the sandbox's PID namespace.
    pub share_process_namespace: bool,
    /// `spec.hostPID`: use the node's PID namespace.
    pub host_pid: bool,
    /// CDI devices for the container, fully qualified (`nvidia.com/gpu=0`).
    pub cdi_devices: Vec<String>,
    pub devices: Vec<DeviceMapping>,
    pub annotations: HashMap<String, String>,
}

/// Why a container with `runAsNonRoot` may not start as `user` (the pod's
/// `runAsUser`, else the image's `USER`), in the kubelet's words. Only a
/// numeric uid can be checked without the image's passwd file.
pub fn non_root_violation(user: &str) -> Option<String> {
    let uid = user.split(':').next().unwrap_or_default();
    match uid.parse::<u64>() {
        Ok(0) => Some("container has runAsNonRoot and image will run as root".into()),
        Ok(_) => None,
        Err(_) if uid.is_empty() => Some("container has runAsNonRoot and image will run as root".into()),
        Err(_) => Some(format!("container has runAsNonRoot and image has non-numeric user ({uid}), cannot verify user is non-root")),
    }
}

/// Capacity and identity of the machine the containers run on (for a
/// VM-backed Docker, the VM).
#[derive(Debug, Clone, Default)]
pub struct MachineInfo {
    pub cpus: i64,
    pub memory: i64,
    pub arch: String,
    pub kernel: String,
    pub os: String,
    /// `docker://29.1.0`, `crun://1.14.1`
    pub runtime_version: String,
}

pub(crate) fn linux_machine_info(runtime_version: String) -> MachineInfo {
    let mem_kb: i64 = std::fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:")?.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0);
    let os = std::fs::read_to_string("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
        .unwrap_or_else(|| "Linux".into());
    MachineInfo {
        cpus: std::thread::available_parallelism().map(|n| n.get() as i64).unwrap_or(0),
        memory: mem_kb * 1024,
        arch: super::crun::image::host_platform().0.to_string(),
        kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string(),
        os,
        runtime_version,
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum RuntimeContainerState {
    Created,
    Running,
    #[default]
    Exited,
    Unknown,
}

impl RuntimeContainerState {
    pub(crate) fn is_active(self) -> bool {
        self != Self::Exited
    }

    pub(crate) fn may_be_running(self) -> bool {
        matches!(self, Self::Running | Self::Unknown)
    }
}

/// Credentials attached to the first process, before the workload can
/// change them. OCI uses `additionalGids` for the supplementary group list.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxContainerUser {
    pub uid: u32,
    pub gid: u32,
    #[serde(default, alias = "additionalGids")]
    pub supplemental_groups: Vec<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ContainerInfo {
    pub state: RuntimeContainerState,
    pub exit_code: Option<i64>,
    pub oom_killed: bool,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub image_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_user: Option<LinuxContainerUser>,
    pub error: Option<String>,
    /// Service environment captured at creation, if Start has never been issued.
    pub unstarted_service_env_hash: Option<String>,
    pub volume_sources_hash: Option<String>,
    /// CRI container path and host source pairs as configured at creation.
    pub configured_mounts: Vec<(String, String)>,
    /// Requirements last applied to this attempt, independent of Pod spec.
    pub pod_resources: Option<serde_json::Value>,
    pub applied_limits: Option<ContainerLimits>,
    pub restarting_for_resize: bool,
    pub resource_update_pending: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeContainer {
    pub id: String,
    pub labels: HashMap<String, String>,
    pub state: RuntimeContainerState,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct LogOptions {
    pub follow: bool,
    pub tail_lines: Option<i64>,
    pub timestamps: bool,
    pub since_seconds: Option<i64>,
}

pub type ByteStream = BoxStream<'static, Result<(u8, Bytes)>>;

pub struct ExecSession {
    pub id: String,
    /// (channel, bytes): 1 stdout, 2 stderr.
    pub output: ByteStream,
    pub input: Pin<Box<dyn AsyncWrite + Send>>,
}

/// Built-in handlers are checked locally. CRI resolves non-reserved handlers.
#[derive(Clone, Copy)]
pub enum RuntimeHandlers {
    Builtin(&'static str),
    CrunWithMicrovm,
    External,
}

impl RuntimeHandlers {
    pub(super) fn supports_supplemental_groups_policy(self) -> bool {
        // The Node feature covers all handlers. A guest may run older code.
        matches!(self, Self::Builtin("crun"))
    }

    pub(super) fn supports(self, handler: &str) -> bool {
        match self {
            Self::Builtin(name) => handler.is_empty() || handler == name,
            Self::CrunWithMicrovm => matches!(handler, "" | "crun" | "microvm" | "microvm-shared"),
            Self::External => handler != crate::kube::microvm_shared::HANDLER,
        }
    }

    pub(super) fn legacy_process_handler(self) -> Option<&'static str> {
        match self {
            Self::Builtin(name) => Some(name),
            Self::CrunWithMicrovm => Some("crun"),
            Self::External => None,
        }
    }
}

pub trait PodRuntime: Send + Sync + 'static {
    fn runtime_handlers(&self) -> RuntimeHandlers;
    /// The prefix of container IDs in pod status (`docker://<id>`).
    fn scheme(&self) -> &'static str {
        "docker"
    }
    fn container_scheme(&self, _id: &str) -> &'static str {
        self.scheme()
    }
    fn machine(&self) -> impl Future<Output = Result<MachineInfo>> + Send;
    fn validate_pod(&self, _pod: &serde_json::Value) -> Result<()> {
        Ok(())
    }
    fn validate_runtime_pod(&self, _pod: &serde_json::Value, _handler: &str) -> Result<()> {
        Ok(())
    }
    fn reports_runtime_health(&self) -> bool {
        false
    }
    fn microvm_health(&self) -> Option<Result<()>> {
        None
    }
    fn shared_reservations(&self) -> Result<crate::kube::microvm_shared::Reservations> {
        Ok(Default::default())
    }
    fn runtime_health(&self) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }
    /// Verified (top-level digest, selected platform manifest) of a local image.
    fn cached_image_digests(&self, _image: &str) -> Option<(String, String)> {
        None
    }
    /// Check the local image store without contacting a registry.
    fn has_image(&self, image: &str) -> impl Future<Output = Result<bool>> + Send;
    /// `auth`: (user, password) for the image's registry, from the pod's
    /// `imagePullSecrets`.
    fn pull_image(&self, image: &str, always: bool, auth: Option<(String, String)>) -> impl Future<Output = Result<()>> + Send;
    fn prepare_image_volume(
        &self, _uid: &str, _name: &str, _image: &str, _policy: super::ImagePullPolicy, _auth: Option<(String, String)>,
    ) -> impl Future<Output = Result<std::path::PathBuf>> + Send {
        async { bail!("image volumes require the crun runtime") }
    }
    fn remove_pod_image_volumes(&self, _uid: &str) -> Result<()> {
        Ok(())
    }
    fn ensure_volume(&self, name: &str, labels: HashMap<String, String>) -> impl Future<Output = Result<bool>> + Send;
    fn remove_volume(&self, name: &str) -> impl Future<Output = Result<()>> + Send;
    /// Volumes with a label: `key`, or `key=value`.
    fn list_volumes(&self, label: &str) -> impl Future<Output = Result<Vec<String>>> + Send;
    /// Remove runtime-owned files whose Pod UIDs are no longer in use.
    fn prune_pod_files(&self, _keep: impl Fn(&str) -> bool) {}
    fn run_sandbox(&self, spec: &SandboxSpec) -> impl Future<Output = Result<SandboxInfo>> + Send;
    fn sandbox_ip(&self, id: &str) -> impl Future<Output = Result<Option<String>>> + Send;
    fn sandbox_ips(&self, id: &str) -> impl Future<Output = Result<(Option<String>, Option<String>)>> + Send {
        async move { Ok((self.sandbox_ip(id).await?, None)) }
    }

    /// Make named volume roots world-writable. Each root gives its
    /// sandbox mount target and validated runtime volume name. Subdirectories
    /// use sandbox mount paths.
    fn prepare_sandbox_dirs(&self, sandbox: &str, world_writable: Vec<(String, String)>, subdirs: Vec<String>) -> impl Future<Output = Result<()>> + Send;
    /// Create a container, starting it on runtimes that combine both operations.
    fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> impl Future<Output = Result<String>> + Send;
    fn inspect(&self, id: &str) -> impl Future<Output = Result<Option<ContainerInfo>>> + Send;
    /// Start an attempt already registered for exit delivery and observed as Created.
    fn start_created(&self, _id: &str) -> impl Future<Output = Result<()>> + Send {
        async { bail!("runtime cannot resume a created container") }
    }
    fn supports_resize(&self) -> bool {
        false
    }
    fn supports_resize_for(&self, _id: &str) -> bool {
        self.supports_resize()
    }
    /// Check live Pod memory before restarting or shrinking any children.
    fn check_pod_resize(&self, _uid: &str, _spec: &serde_json::Value) -> Result<()> {
        bail!("runtime does not support Pod resize")
    }
    /// Apply the granted Pod budget when this runtime manages the parent cgroup.
    fn apply_pod_cgroup(&self, _uid: &str, _spec: &serde_json::Value) -> Result<()> {
        Ok(())
    }
    fn update_resources(
        &self, _id: &str, _actual: ResourceTarget<'_>, _desired: ResourceTarget<'_>, _spec_hash: &str,
    ) -> impl Future<Output = Result<()>> + Send {
        async { bail!("runtime does not support container resize") }
    }
    /// Persist the intent before stopping, so a clean exit can be
    /// distinguished from a planned restart after agent recovery.
    fn mark_resize_restart(&self, _id: &str) -> Result<()> {
        bail!("runtime does not support container resize")
    }
    fn stop(&self, id: &str, grace: Duration) -> impl Future<Output = Result<()>> + Send;
    /// Release a terminal Pod sandbox after its workload containers stop.
    /// Runtimes with cascading sandbox removal must retain the sandbox for logs.
    fn release_terminal_sandbox(&self, id: &str) -> impl Future<Output = Result<()>> + Send {
        self.stop(id, Duration::from_secs(1))
    }
    fn remove(&self, id: &str) -> impl Future<Output = Result<()>> + Send;
    /// Remove an attempt only if it is still Created and no Start was issued.
    fn remove_unstarted(&self, _id: &str) -> impl Future<Output = Result<()>> + Send {
        async { bail!("runtime cannot remove an unstarted container") }
    }
    /// Containers carrying the pod label (sandboxes and pod containers).
    fn list(&self) -> impl Future<Output = Result<Vec<RuntimeContainer>>> + Send;
    fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> impl Future<Output = Result<ExecSession>> + Send;
    fn exec_exit_code(&self, exec_id: &str) -> impl Future<Output = Result<Option<i64>>> + Send;
    /// Run a probe or hook with a command deadline. Backends that distinguish
    /// runtime errors from command failures return an error for the former.
    fn exec_check(&self, id: &str, command: Vec<String>, timeout: Duration) -> impl Future<Output = Result<bool>> + Send {
        async move {
            let outcome = tokio::time::timeout(timeout, async {
                let Ok(mut session) = self.exec(id, command, false, false).await else {
                    return false;
                };
                while session.output.next().await.is_some() {}
                self.exec_exit_code(&session.id).await.ok().flatten() == Some(0)
            }).await;
            Ok(outcome.unwrap_or(false))
        }
    }
    fn resize_exec(&self, exec_id: &str, width: u16, height: u16) -> impl Future<Output = Result<()>> + Send;
    /// Open a runtime-provided port-forward stream when it has one.
    fn forward(&self, _sandbox: &str, _port: u16) -> impl Future<Output = Result<Option<ExecSession>>> + Send {
        async { Ok(None) }
    }
    fn logs(&self, id: &str, options: LogOptions) -> ByteStream;
    /// (cumulative CPU nanoseconds, memory working set bytes) of a container.
    fn stats(&self, id: &str) -> impl Future<Output = Result<Option<(u64, u64)>>> + Send;
    /// Reconcile Service rules where pod traffic is routed.
    fn apply_service_rules(&self, update: RuleUpdate<'_>) -> impl Future<Output = Result<()>> + Send;

    fn apply_peer_node_port_rules(&self, update: RuleUpdate<'_>) -> impl Future<Output = Result<()>> + Send {
        super::proxy::transparent::apply(update)
    }

    /// The Pod subnet on the bundled bridge, where the proxy can intercept
    /// Pod connections before they leave the node.
    fn bundled_pod_cidr(&self) -> Option<String> {
        None
    }
    /// The address containers reach the host at (Docker's `host-gateway`).
    fn host_gateway_ip(&self) -> impl Future<Output = Result<String>> + Send;
    /// Ids of pod containers as they exit, for as long as the runtime runs.
    fn exits(&self) -> BoxStream<'static, String>;
    /// Whether the node always reaches pod addresses (and a hostNetwork
    /// pod's loopback is the node's). False for Docker, which may run in a
    /// VM: then probes, NodePort relays and port-forwards fall back to
    /// running `nc`/`wget` inside the pod's sandbox.
    fn reaches_pods_directly(&self) -> bool {
        false
    }
    /// Where the NetworkPolicies of node `node` are enforced (`netpol.rs`);
    /// `None`: they are not.
    fn network_policy(&self, node: &str) -> Option<super::netpol::Target> {
        let _ = node;
        None
    }
    /// Whether the runtime writes each pod's `/etc/hosts` and
    /// `/etc/resolv.conf` itself; otherwise the agent writes kubelet-style
    /// ones and bind-mounts them into the containers.
    fn writes_pod_files(&self) -> bool {
        false
    }
    /// Connect to `port` on the pod's loopback from inside its network
    /// namespace; `None` when the runtime cannot (callers then dial the pod
    /// IP).
    fn connect(&self, sandbox: &str, port: u16) -> impl Future<Output = std::io::Result<Option<tokio::net::TcpStream>>> + Send {
        let _ = (sandbox, port);
        async { Ok(None) }
    }
    /// A container's cgroup directory, for detailed metrics; `None`: only
    /// [`PodRuntime::stats`].
    fn container_cgroup(&self, id: &str) -> Option<std::path::PathBuf> {
        let _ = id;
        None
    }
    /// The host side of a pod sandbox's network interface.
    fn sandbox_netdev(&self, sandbox: &str) -> Option<String> {
        let _ = sandbox;
        None
    }
    fn microvm_cgroups(&self) -> Vec<(String, std::path::PathBuf)> {
        Vec::new()
    }
    /// A container's CRI log files, oldest first; empty: read them with
    /// [`PodRuntime::logs`].
    fn log_files(&self, id: &str) -> Vec<std::path::PathBuf> {
        let _ = id;
        Vec::new()
    }
    /// Where a named volume's data is on this node.
    fn volume_path(&self, name: &str) -> Option<std::path::PathBuf> {
        let _ = name;
        None
    }
}

// ---------------------------------------------------------------------------
// Docker

#[derive(Clone)]
pub struct DockerPods {
    docker: Docker,
    /// Round-robin pod address allocation in the pod network (see `next_ip`).
    ips: Arc<std::sync::Mutex<Option<IpRing>>>,
}

/// Named volumes standing in for an image's VOLUMEs (see `run_container`).
const IMAGE_VOLUME_PREFIX: &str = "litek8s-imgvol-";

/// The pod subnet and where the next allocation starts.
#[derive(Debug, Clone, Copy)]
struct IpRing {
    base: u32,
    size: u32,
    next: u32,
}

/// The pod network's preferred subnet (k3s's pod CIDR).
const POD_SUBNET: &str = "10.42.0.0/16";

impl DockerPods {
    pub fn new(docker: Docker) -> Self {
        Self { docker, ips: Arc::default() }
    }

    /// The next pod address, round robin over the subnet like CNI's
    /// host-local IPAM: a just-freed address is not handed out again right
    /// away (with a VM-backed Docker the host's path to a reused address can
    /// stay stale for a while).
    async fn next_ip(&self) -> Option<std::net::Ipv4Addr> {
        let ring = *self.ips.lock().unwrap();
        let mut ring = match ring {
            Some(r) => r,
            None => {
                let net = self.docker.inspect_network::<String>(POD_NETWORK, None).await.ok()?;
                let subnet = net.ipam?.config?.into_iter().find_map(|c| c.subnet)?;
                let (addr, prefix) = subnet.split_once('/')?;
                let addr: std::net::Ipv4Addr = addr.parse().ok()?;
                let prefix: u32 = prefix.parse().ok()?;
                let size = 1u32.checked_shl(32 - prefix)?;
                let mut seed = [0u8; 4];
                rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut seed);
                IpRing { base: u32::from(addr), size, next: u32::from_le_bytes(seed) % size.max(1) }
            }
        };
        if ring.size < 8 {
            return None;
        }
        // Skip the network address, the gateway (.1) and the broadcast.
        let mut offset = ring.next % ring.size;
        if offset < 2 || offset == ring.size - 1 {
            offset = 2;
        }
        ring.next = offset + 1;
        *self.ips.lock().unwrap() = Some(ring);
        Some(std::net::Ipv4Addr::from(ring.base + offset))
    }

    async fn ensure_network(&self) -> Result<()> {
        if self.docker.inspect_network::<String>(POD_NETWORK, None).await.is_ok() {
            return Ok(());
        }
        let options = |subnet: Option<&str>| CreateNetworkOptions {
            name: POD_NETWORK.to_string(),
            driver: "bridge".to_string(),
            labels: HashMap::from([(LABEL_ROLE.to_string(), "pod-network".to_string())]),
            ipam: bollard::models::Ipam {
                config: subnet.map(|s| vec![bollard::models::IpamConfig { subnet: Some(s.to_string()), ..Default::default() }]),
                ..Default::default()
            },
            ..Default::default()
        };
        // Prefer a /16 (plenty of room for round-robin allocation); fall
        // back to whatever Docker picks if that range is taken.
        let mut result = self.docker.create_network(options(Some(POD_SUBNET))).await;
        if matches!(result, Err(BollardError::DockerResponseServerError { status_code, .. }) if status_code != 409) {
            result = self.docker.create_network(options(None)).await;
        }
        match result {
            Ok(_) => Ok(()),
            Err(BollardError::DockerResponseServerError { status_code: 409, .. }) => Ok(()),
            Err(e) => Err(e).context("failed to create the pod network"),
        }
    }

    /// The long-running helper that owns the service NAT chain.
    async fn ensure_proxy_helper(&self) -> Result<String> {
        if let Ok(details) = self.docker.inspect_container(PROXY_CONTAINER, None::<InspectContainerOptions>).await {
            if details.state.and_then(|s| s.running) == Some(true) {
                return Ok(details.id.unwrap_or_default());
            }
            let _ = self.remove(PROXY_CONTAINER).await;
        }
        self.pull_image(PROXY_IMAGE, false, None).await?;
        let config = Config {
            image: Some(PROXY_IMAGE.to_string()),
            entrypoint: Some(vec!["sleep".into(), "infinity".into()]),
            // Not `litek8s.managed`: that label marks the daemon's deployment
            // containers, and the daemon expects a deployment on them.
            labels: Some(HashMap::from([(LABEL_ROLE.to_string(), "service-proxy".to_string())])),
            host_config: Some(HostConfig {
                network_mode: Some("host".into()),
                privileged: Some(true),
                restart_policy: Some(bollard::models::RestartPolicy {
                    name: Some(bollard::models::RestartPolicyNameEnum::UNLESS_STOPPED),
                    maximum_retry_count: None,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let created = self
            .docker
            .create_container(Some(CreateContainerOptions { name: PROXY_CONTAINER.to_string(), platform: None }), config)
            .await
            .context("failed to create the service proxy helper")?;
        self.docker.start_container(&created.id, None::<StartContainerOptions<String>>).await?;
        let setup = service_chains_setup(super::proxy::CHAIN);
        let session = self.exec(&created.id, vec!["sh".into(), "-c".into(), setup], false, false).await?;
        let mut out = session.output;
        while out.next().await.is_some() {}
        Ok(created.id)
    }

    /// `sh -c script` in Docker's host network namespace (the helper
    /// container), with `stdin`; its stdout.
    async fn host_shell(&self, script: &str, stdin: Option<&str>) -> Result<String> {
        let id = self.ensure_proxy_helper().await?;
        let mut session = self.exec(&id, vec!["sh".into(), "-c".into(), script.to_string()], false, stdin.is_some()).await?;
        if let Some(input) = stdin {
            session.input.write_all(input.as_bytes()).await?;
            session.input.shutdown().await?;
        }
        let (mut out, mut errors) = (String::new(), String::new());
        while let Some(message) = session.output.next().await {
            let (channel, bytes) = message.context("read Docker host shell output")?;
            let text = String::from_utf8_lossy(&bytes);
            if channel == 2 { errors.push_str(&text) } else { out.push_str(&text) }
        }
        match self.exec_exit_code(&session.id).await? {
            Some(0) | None => Ok(out),
            Some(code) => bail!("exited with {code}: {}", errors.trim()),
        }
    }

    async fn image_present(&self, image: &str) -> bool {
        self.docker.inspect_image(image).await.is_ok()
    }
}

/// Whether service rules can go straight into this host's NAT table: a
/// Linux host where the agent is root, next to a local Docker. Otherwise
/// (Docker in a VM, rootless) a helper container in Docker's host network
/// namespace applies them.
fn host_iptables() -> bool {
    use std::os::unix::fs::MetadataExt;
    static ON_HOST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON_HOST.get_or_init(|| {
        cfg!(target_os = "linux")
            && std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
            && std::env::var("DOCKER_HOST").map_or(true, |h| h.starts_with("unix://"))
            && std::process::Command::new("iptables-restore")
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
    })
}

/// Creates the service proxy's chains and jumps to them when missing: nat
/// from PREROUTING and OUTPUT (ClusterIP DNAT), filter from FORWARD (pods)
/// and OUTPUT (the node) for the REJECT of ports without endpoints.
fn service_chains_setup(chain: &str) -> String {
    let external = super::proxy::LOCAL_EXTERNAL_CHAIN;
    let lb = super::proxy::LOCAL_LB_CHAIN;
    format!(
        "iptables -t nat -N {lb} 2>/dev/null; iptables -t nat -N {external} 2>/dev/null; \
         iptables -t nat -N {chain} 2>/dev/null; for c in PREROUTING OUTPUT; do \
         iptables -t nat -C $c -j {chain} 2>/dev/null || iptables -t nat -I $c 1 -j {chain}; done; \
         iptables -t filter -N {chain} 2>/dev/null; for c in FORWARD OUTPUT; do \
         iptables -t filter -C $c -j {chain} 2>/dev/null || iptables -t filter -I $c 1 -j {chain}; done"
    )
}

const SAVE_SERVICE_RULES: &str = "iptables-save -t nat && iptables-save -t filter";

pub(crate) async fn apply_rules_on_host(update: RuleUpdate<'_>, external_subnet: Option<super::crun::net::Subnet>) -> Result<()> {
    use tokio::process::Command;
    let chain = super::proxy::CHAIN;
    let mut setup = service_chains_setup(chain);
    let installed = if update.needs_installed_rules() {
        local_shell(SAVE_SERVICE_RULES, None).await.context("read installed Service rules")?
    } else {
        String::new()
    };
    let mut rules = update.restore_input(&installed);
    if let Some(subnet) = external_subnet {
        // Pods on the same CNI link can reply directly to each other.
        // Masquerade local Service connections so replies go through conntrack.
        let hairpin = super::proxy::HAIRPIN_CHAIN;
        setup.push_str(&format!(
            "; iptables -w -t nat -N {hairpin} 2>/dev/null; \
             iptables -w -t nat -C POSTROUTING -j {hairpin} 2>/dev/null || iptables -w -t nat -I POSTROUTING 1 -j {hairpin}"
        ));
        let (nat, rest) = rules.split_once("COMMIT\n").context("expected the service NAT table")?;
        let subnet = subnet.cidr();
        let services = crate::kube::join::SERVICE_CIDR;
        rules = std::borrow::Cow::Owned(format!(
            "{nat}:{hairpin} - [0:0]\n-A {hairpin} -s {subnet} -d {subnet} -m conntrack --ctstate DNAT --ctorigdst {services} -j MASQUERADE\nCOMMIT\n{rest}"
        ));
    }
    let status = Command::new("sh").arg("-c").arg(setup).status().await.context("failed to run iptables")?;
    anyhow::ensure!(status.success(), "failed to set up iptables service chains: {status}");
    restore_rules(&rules).await
}

pub(super) async fn restore_rules(rules: &str) -> Result<()> {
    use tokio::process::Command;
    let mut child = Command::new("iptables-restore")
        .arg("--noflush")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed to run iptables-restore")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(rules.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!("iptables-restore failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// `sh -c script` on this host, with `stdin`; its stdout.
async fn local_shell(script: &str, stdin: Option<&str>) -> Result<String> {
    use tokio::process::Command;
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed to run sh")?;
    if let (Some(mut input), Some(text)) = (child.stdin.take(), stdin) {
        input.write_all(text.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) const DAEMON_HOST_SUBPATH_LIMIT: &str =
    "hostPath subPath requires the bundled crun runtime to pin the source on the mount host";

fn docker_mount(m: &MountSpec) -> Result<Mount> {
    let mut bind_options = None;
    // A memory-backed emptyDir is world-writable, as the kubelet makes it;
    // Docker would otherwise copy the mode of the image's directory there
    // (e.g. a root-owned 0775 /run for a non-root container).
    let tmpfs_options = matches!(m.source, MountSource::Tmpfs).then(|| MountTmpfsOptions { mode: Some(0o777), ..Default::default() });
    let (typ, source, volume_options) = match &m.source {
        MountSource::Bind(path) => {
            bind_options = Some(MountBindOptions { create_mountpoint: Some(true), ..Default::default() });
            (MountTypeEnum::BIND, Some(path.clone()), None)
        }
        MountSource::HostPath { path, subpath, create_dir } => {
            if subpath.is_some() {
                bail!(DAEMON_HOST_SUBPATH_LIMIT);
            }
            let propagation = match m.propagation {
                Propagation::Private => None,
                Propagation::HostToContainer => Some(MountBindOptionsPropagationEnum::RSLAVE),
                Propagation::Bidirectional => Some(MountBindOptionsPropagationEnum::RSHARED),
            };
            bind_options = Some(MountBindOptions {
                create_mountpoint: Some(*create_dir),
                propagation,
                ..Default::default()
            });
            (MountTypeEnum::BIND, Some(path.clone()), None)
        }
        MountSource::ExistingBind(path) => (MountTypeEnum::BIND, Some(path.clone()), None),
        MountSource::LocalMedia { .. } => bail!("local media require crun"),
        MountSource::Nfs { .. } => bail!("NFS requires crun or containerd"),
        MountSource::Image { .. } => bail!("image volumes require the crun runtime"),
        MountSource::GuestMemory { .. } => bail!("guest memory volumes require the microVM runtime"),
        MountSource::Volume { name, subpath } => (
            MountTypeEnum::VOLUME,
            Some(name.clone()),
            subpath.as_ref().map(|s| MountVolumeOptions { subpath: Some(s.clone()), ..Default::default() }),
        ),
        MountSource::Tmpfs => (MountTypeEnum::TMPFS, None, None),
    };
    Ok(Mount {
        target: Some(m.target.clone()),
        source,
        typ: Some(typ),
        read_only: Some(m.read_only),
        volume_options,
        bind_options,
        tmpfs_options,
        ..Default::default()
    })
}

fn not_found(e: &BollardError) -> bool {
    matches!(e, BollardError::DockerResponseServerError { status_code: 404, .. })
}

fn log_chunk(out: LogOutput) -> (u8, Bytes) {
    match out {
        LogOutput::StdErr { message } => (2, message),
        LogOutput::StdOut { message } | LogOutput::Console { message } => (1, message),
        LogOutput::StdIn { message } => (0, message),
    }
}

impl PodRuntime for DockerPods {
    fn runtime_handlers(&self) -> RuntimeHandlers {
        RuntimeHandlers::Builtin("docker")
    }

    async fn has_image(&self, image: &str) -> Result<bool> {
        match self.docker.inspect_image(image).await {
            Ok(_) => Ok(true),
            Err(error) if not_found(&error) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    async fn machine(&self) -> Result<MachineInfo> {
        let info = self.docker.info().await.context("failed to query Docker")?;
        let arch = match info.architecture.as_deref().unwrap_or("") {
            "aarch64" | "arm64" => "arm64",
            "x86_64" | "amd64" => "amd64",
            "armv7l" | "arm" => "arm",
            other => other,
        }
        .to_string();
        Ok(MachineInfo {
            cpus: info.ncpu.unwrap_or(0),
            memory: info.mem_total.unwrap_or(0),
            arch,
            kernel: info.kernel_version.unwrap_or_default(),
            os: info.operating_system.unwrap_or_default(),
            runtime_version: format!("docker://{}", info.server_version.unwrap_or_default()),
        })
    }

    async fn prepare_sandbox_dirs(&self, sandbox: &str, world_writable: Vec<(String, String)>, subdirs: Vec<String>) -> Result<()> {
        let mut script = String::new();
        for (target, _) in &world_writable {
            script.push_str(&format!("chmod 0777 '{}'; ", target.replace('\'', "")));
        }
        for dir in &subdirs {
            script.push_str(&format!("mkdir -p -m 0777 '{}'; ", dir.replace('\'', "")));
        }
        if script.is_empty() {
            return Ok(());
        }
        let session = self.exec(sandbox, vec!["sh".into(), "-c".into(), script], false, false).await?;
        let mut out = session.output;
        while out.next().await.is_some() {}
        Ok(())
    }

    async fn pull_image(&self, image: &str, always: bool, auth: Option<(String, String)>) -> Result<()> {
        if !always && self.image_present(image).await {
            return Ok(());
        }
        let credentials = auth.map(|(username, password)| bollard::auth::DockerCredentials { username: Some(username), password: Some(password), ..Default::default() });
        let mut stream = self.docker.create_image(
            Some(CreateImageOptions { from_image: image.to_string(), ..Default::default() }),
            None,
            credentials,
        );
        let mut result = Ok(());
        while let Some(event) = stream.next().await {
            if let Err(e) = event {
                result = Err(anyhow::anyhow!("failed to pull image \"{image}\": {e}"));
                break;
            }
        }
        // With `Always`, a registry hiccup is not fatal if the image is here.
        if result.is_err() && always && self.image_present(image).await {
            return Ok(());
        }
        result
    }

    async fn ensure_volume(&self, name: &str, labels: HashMap<String, String>) -> Result<bool> {
        if self.docker.inspect_volume(name).await.is_ok() {
            return Ok(false);
        }
        // `medium: Memory` emptyDirs: a tmpfs-backed volume, so every
        // container of the pod (and each restart) sees the same files.
        let driver_opts = if labels.get(LABEL_TMPFS).is_some_and(|v| v == "true") {
            HashMap::from([("type".to_string(), "tmpfs".to_string()), ("device".to_string(), "tmpfs".to_string()), ("o".to_string(), tmpfs_options(&labels)?)])
        } else {
            HashMap::new()
        };
        self.docker
            .create_volume(CreateVolumeOptions { name: name.to_string(), driver: "local".to_string(), labels, driver_opts })
            .await
            .with_context(|| format!("failed to create volume {name}"))?;
        Ok(true)
    }

    async fn remove_volume(&self, name: &str) -> Result<()> {
        match self.docker.remove_volume(name, Some(RemoveVolumeOptions { force: true })).await {
            Ok(()) => Ok(()),
            Err(e) if not_found(&e) => Ok(()),
            Err(e) => Err(e).with_context(|| format!("failed to remove volume {name}")),
        }
    }

    async fn list_volumes(&self, label: &str) -> Result<Vec<String>> {
        let filters = HashMap::from([("label".to_string(), vec![label.to_string()])]);
        let resp = self
            .docker
            .list_volumes(Some(bollard::volume::ListVolumesOptions { filters }))
            .await?;
        Ok(resp.volumes.unwrap_or_default().into_iter().map(|v| v.name).collect())
    }

    async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        if !spec.host_network {
            self.ensure_network().await?;
        }
        self.pull_image(SANDBOX_IMAGE, false, None).await?;
        let mut exposed = HashMap::new();
        let mut bindings: HashMap<String, Option<Vec<PortBinding>>> = HashMap::new();
        for (i, (container_port, host_port, protocol)) in spec.host_ports.iter().enumerate() {
            let key = format!("{container_port}/{}", protocol.to_lowercase());
            let host_ip = spec.host_port_ips.get(i).filter(|ip| !ip.is_empty()).cloned().unwrap_or_else(|| "0.0.0.0".into());
            exposed.insert(key.clone(), HashMap::new());
            bindings
                .entry(key)
                .or_insert_with(|| Some(Vec::new()))
                .get_or_insert_with(Vec::new)
                .push(PortBinding { host_ip: Some(host_ip), host_port: Some(host_port.to_string()) });
        }
        let mounts = spec.mounts.iter().map(docker_mount).collect::<Result<Vec<_>>>()?;
        let host_config = HostConfig {
            network_mode: Some(if spec.host_network { "host".into() } else { POD_NETWORK.into() }),
            extra_hosts: (!spec.extra_hosts.is_empty()).then(|| spec.extra_hosts.clone()),
            port_bindings: (!bindings.is_empty()).then_some(bindings),
            dns: (!spec.dns_servers.is_empty()).then(|| spec.dns_servers.clone()),
            dns_search: (!spec.dns_search.is_empty()).then(|| spec.dns_search.clone()),
            dns_options: (!spec.dns_options.is_empty()).then(|| spec.dns_options.clone()),
            mounts: (!mounts.is_empty()).then_some(mounts),
            ipc_mode: Some("shareable".into()),
            init: Some(true),
            sysctls: (!spec.sysctls.is_empty()).then(|| spec.sysctls.iter().cloned().collect()),
            ..Default::default()
        };
        // A few attempts: a chosen address may be in use by a pod that
        // survived an agent restart.
        let mut last_error = None;
        for _ in 0..8 {
            let address = if spec.host_network { None } else { self.next_ip().await };
            let networking_config = address.map(|ip| bollard::container::NetworkingConfig {
                endpoints_config: HashMap::from([(
                    POD_NETWORK.to_string(),
                    bollard::models::EndpointSettings {
                        ipam_config: Some(bollard::models::EndpointIpamConfig {
                            ipv4_address: Some(ip.to_string()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )]),
            });
            let config = Config {
                image: Some(SANDBOX_IMAGE.to_string()),
                cmd: Some(vec!["sleep".into(), "infinity".into()]),
                hostname: (!spec.host_network).then(|| spec.hostname.clone()),
                labels: Some(spec.labels.clone()),
                exposed_ports: (!exposed.is_empty()).then(|| exposed.clone()),
                host_config: Some(host_config.clone()),
                networking_config,
                ..Default::default()
            };
            let _ = self.remove(&spec.name).await;
            let created = self
                .docker
                .create_container(Some(CreateContainerOptions { name: spec.name.clone(), platform: None }), config)
                .await
                .context("failed to create pod sandbox")?;
            match self.docker.start_container(&created.id, None::<StartContainerOptions<String>>).await {
                Ok(()) => {
                    let ip = self.sandbox_ip(&created.id).await?;
                    return Ok(SandboxInfo { id: created.id, ip, ip_v6: None });
                }
                Err(e) => {
                    let _ = self.remove(&created.id).await;
                    let in_use = e.to_string().contains("in use") || e.to_string().contains("already");
                    last_error = Some(e);
                    if address.is_none() || !in_use {
                        break;
                    }
                }
            }
        }
        Err(anyhow::anyhow!("failed to start pod sandbox: {}", last_error.map(|e| e.to_string()).unwrap_or_default()))
    }

    async fn sandbox_ip(&self, id: &str) -> Result<Option<String>> {
        let details = self.docker.inspect_container(id, None::<InspectContainerOptions>).await?;
        Ok(details
            .network_settings
            .and_then(|n| n.networks)
            .and_then(|nets| nets.get(POD_NETWORK).and_then(|n| n.ip_address.clone()))
            .filter(|ip| !ip.is_empty()))
    }

    async fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> Result<String> {
        if !spec.block_devices.is_empty() {
            bail!("CSI block devices require the crun or CRI runtime");
        }
        if !spec.cdi_devices.is_empty() {
            bail!("CDI devices ({}) need the crun runtime", spec.cdi_devices.join(", "));
        }
        let ns = format!("container:{sandbox}");
        let mut mounts = spec.mounts.iter().map(docker_mount).collect::<Result<Vec<_>>>()?;
        // The image's VOLUMEs: Docker would make anonymous volumes, named by
        // 64 hex digits, which some apps (vaultwarden) take for "no persistent
        // volume" and refuse to start. Kubernetes runtimes never do that; give
        // each one a named volume that lives as long as this container.
        let image_volumes = match self.docker.inspect_image(&spec.image).await {
            Ok(image) => image.config.and_then(|c| c.volumes).map(|v| v.into_keys().collect::<Vec<_>>()).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        for path in image_volumes {
            if spec.mounts.iter().any(|m| m.target.trim_end_matches('/') == path.trim_end_matches('/')) {
                continue;
            }
            let digest = Sha256::digest(format!("{}\0{path}", spec.name));
            mounts.push(Mount {
                target: Some(path),
                source: Some(format!("{IMAGE_VOLUME_PREFIX}{}", hex::encode(&digest[..8]))),
                typ: Some(MountTypeEnum::VOLUME),
                ..Default::default()
            });
        }
        if spec.run_as_non_root {
            let user = match &spec.user {
                Some(u) => u.clone(),
                None => self.docker.inspect_image(&spec.image).await.ok().and_then(|i| i.config).and_then(|c| c.user).unwrap_or_default(),
            };
            if let Some(why) = non_root_violation(&user) {
                anyhow::bail!(why);
            }
        }
        let pid_mode = if spec.host_pid {
            Some("host".to_string())
        } else {
            spec.share_process_namespace.then(|| ns.clone())
        };
        let host_config = HostConfig {
            network_mode: Some(ns.clone()),
            ipc_mode: Some(ns),
            pid_mode,
            mounts: (!mounts.is_empty()).then_some(mounts),
            privileged: Some(spec.privileged),
            cap_add: (!spec.cap_add.is_empty()).then(|| spec.cap_add.clone()),
            cap_drop: (!spec.cap_drop.is_empty()).then(|| spec.cap_drop.clone()),
            readonly_rootfs: Some(spec.read_only_rootfs),
            memory: spec.memory_limit,
            nano_cpus: spec.nano_cpus,
            pids_limit: spec.pids_limit,
            cpu_shares: spec.cpu_request_milli.filter(|m| *m > 0).map(|m| (m * 1024 / 1000).max(2)),
            sysctls: (!spec.sysctls.is_empty()).then(|| spec.sysctls.clone()),
            group_add: (!spec.supplemental_groups.is_empty()).then(|| spec.supplemental_groups.iter().map(u32::to_string).collect()),
            security_opt: {
                let mut opts = Vec::new();
                if spec.no_new_privileges && !spec.privileged {
                    opts.push("no-new-privileges".to_string());
                }
                if spec.seccomp_unconfined {
                    opts.push("seccomp=unconfined".to_string());
                }
                // Docker's default profile is its own `RuntimeDefault`.
                if let Some(profile) = spec.apparmor_profile.as_deref().filter(|p| *p != APPARMOR_DEFAULT) {
                    opts.push(format!("apparmor={profile}"));
                }
                (!opts.is_empty()).then_some(opts)
            },
            ..Default::default()
        };
        let config = Config {
            image: Some(spec.image.clone()),
            entrypoint: spec.entrypoint.clone(),
            cmd: spec.cmd.clone(),
            env: Some(spec.env.clone()),
            working_dir: spec.working_dir.clone(),
            user: spec.user.clone(),
            labels: Some(spec.labels.clone()),
            tty: Some(spec.tty),
            open_stdin: Some(spec.stdin),
            attach_stdin: Some(false),
            host_config: Some(host_config),
            ..Default::default()
        };
        let _ = self.remove(&spec.name).await;
        let created = self.docker.create_container(
            Some(CreateContainerOptions { name: spec.name.clone(), platform: None }),
            config,
        ).await.context("failed to create container")?;
        if let Err(error) = self.docker.start_container(&created.id, None::<StartContainerOptions<String>>).await {
            let _ = self.remove(&created.id).await;
            bail!("failed to start container: {error}");
        }
        Ok(created.id)
    }

    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        let details = match self.docker.inspect_container(id, None::<InspectContainerOptions>).await {
            Ok(d) => d,
            Err(e) if not_found(&e) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let state = details.state.unwrap_or_default();
        let clean = |t: Option<String>| t.filter(|t| !t.starts_with("0001-"));
        Ok(Some(ContainerInfo {
            state: match (state.running, state.paused) {
                (Some(true), _) | (_, Some(true)) => RuntimeContainerState::Running,
                (None, _) => RuntimeContainerState::Unknown,
                _ => RuntimeContainerState::Exited,
            },
            exit_code: state.exit_code,
            oom_killed: state.oom_killed.unwrap_or(false),
            started_at: clean(state.started_at),
            finished_at: clean(state.finished_at),
            image_id: details.image.unwrap_or_default(),
            error: state.error.filter(|e| !e.is_empty()),
            ..Default::default()
        }))
    }

    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        let term = Some(KillContainerOptions { signal: "SIGTERM" });
        if self.docker.kill_container(id, term.clone()).await.is_err() {
            match self.docker.inspect_container(id, None::<InspectContainerOptions>).await {
                Ok(container) if container.state.as_ref().is_some_and(|state| state.paused == Some(true)) => {
                    self.docker.unpause_container(id).await?;
                    let _ = self.docker.kill_container(id, term).await;
                }
                Ok(_) => {}
                Err(error) if not_found(&error) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
        let deadline = tokio::time::Instant::now() + grace;
        while tokio::time::Instant::now() < deadline {
            match self.inspect(id).await {
                Ok(Some(info)) if info.state == RuntimeContainerState::Running => tokio::time::sleep(Duration::from_millis(100)).await,
                _ => return Ok(()),
            }
        }
        let _ = self.docker.kill_container(id, Some(KillContainerOptions { signal: "SIGKILL" })).await;
        Ok(())
    }

    async fn release_terminal_sandbox(&self, id: &str) -> Result<()> {
        // Docker preserves the network endpoint of a stopped container.
        // Its workload containers are independent and keep their logs.
        self.remove(id).await?;
        anyhow::ensure!(self.inspect(id).await?.is_none(), "Docker sandbox {id} still holds networking");
        Ok(())
    }

    async fn remove(&self, id: &str) -> Result<()> {
        let image_volumes: Vec<String> = match self.docker.inspect_container(id, None).await {
            Ok(container) => container.mounts.unwrap_or_default().into_iter().filter_map(|mount| mount.name).filter(|name| name.starts_with(IMAGE_VOLUME_PREFIX)).collect(),
            Err(_) => Vec::new(),
        };
        let removed = self.docker.remove_container(id, Some(RemoveContainerOptions { force: true, v: true, ..Default::default() })).await;
        match removed {
            Ok(()) => {
                for name in image_volumes {
                    let _ = self.docker.remove_volume(&name, None).await;
                }
                Ok(())
            }
            Err(e) if not_found(&e) => Ok(()),
            Err(BollardError::DockerResponseServerError { status_code: 409, .. }) => Ok(()),
            Err(e) => Err(e).with_context(|| format!("failed to remove container {id}")),
        }
    }

    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        let filters = HashMap::from([("label".to_string(), vec![LABEL_POD_UID.to_string()])]);
        let containers = self
            .docker
            .list_containers(Some(ListContainersOptions::<String> { all: true, filters, ..Default::default() }))
            .await?;
        Ok(containers
            .into_iter()
            .map(|c| RuntimeContainer {
                id: c.id.unwrap_or_default(),
                labels: c.labels.unwrap_or_default(),
                state: match c.state.as_deref() {
                    Some("running" | "paused" | "restarting") => RuntimeContainerState::Running,
                    None | Some("removing") => RuntimeContainerState::Unknown,
                    _ => RuntimeContainerState::Exited,
                },
            })
            .collect())
    }

    async fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> Result<ExecSession> {
        let created = self
            .docker
            .create_exec(
                id,
                CreateExecOptions {
                    attach_stdin: Some(stdin),
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    tty: Some(tty),
                    cmd: Some(command),
                    ..Default::default()
                },
            )
            .await?;
        match self
            .docker
            .start_exec(&created.id, Some(StartExecOptions { detach: false, tty, output_capacity: None }))
            .await?
        {
            StartExecResults::Attached { output, input } => Ok(ExecSession {
                id: created.id,
                output: output.map(|r| r.map(log_chunk).map_err(anyhow::Error::from)).boxed(),
                input,
            }),
            StartExecResults::Detached => bail!("exec started detached"),
        }
    }

    async fn exec_exit_code(&self, exec_id: &str) -> Result<Option<i64>> {
        for _ in 0..50 {
            let inspect = self.docker.inspect_exec(exec_id).await?;
            if inspect.running != Some(true) {
                return Ok(inspect.exit_code);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(None)
    }

    async fn resize_exec(&self, exec_id: &str, width: u16, height: u16) -> Result<()> {
        self.docker
            .resize_exec(exec_id, ResizeExecOptions { width, height })
            .await?;
        Ok(())
    }

    fn logs(&self, id: &str, options: LogOptions) -> ByteStream {
        let since = options
            .since_seconds
            .map(|s| chrono::Utc::now().timestamp() - s)
            .unwrap_or(0);
        self.docker
            .logs(
                id,
                Some(LogsOptions::<String> {
                    follow: options.follow,
                    stdout: true,
                    stderr: true,
                    since,
                    until: 0,
                    timestamps: options.timestamps,
                    tail: options.tail_lines.filter(|t| *t >= 0).map(|t| t.to_string()).unwrap_or_else(|| "all".into()),
                }),
            )
            .map(|r| r.map(log_chunk).map_err(anyhow::Error::from))
            .boxed()
    }

    async fn stats(&self, id: &str) -> Result<Option<(u64, u64)>> {
        let mut stream = self.docker.stats(id, Some(StatsOptions { stream: false, one_shot: true }));
        let Some(stats) = stream.next().await else { return Ok(None) };
        let stats = match stats {
            Ok(s) => s,
            Err(e) if not_found(&e) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let inactive = match &stats.memory_stats.stats {
            Some(MemoryStatsStats::V1(v1)) => v1.total_inactive_file,
            Some(MemoryStatsStats::V2(v2)) => v2.inactive_file,
            None => 0,
        };
        let usage = stats.memory_stats.usage.unwrap_or(0);
        Ok(Some((stats.cpu_stats.cpu_usage.total_usage, usage.saturating_sub(inactive))))
    }

    async fn apply_service_rules(&self, update: RuleUpdate<'_>) -> Result<()> {
        if host_iptables() {
            return apply_rules_on_host(update, None).await;
        }
        let installed = if update.needs_installed_rules() {
            self.host_shell(SAVE_SERVICE_RULES, None).await.context("read installed Docker Service rules")?
        } else {
            String::new()
        };
        let rules = update.restore_input(&installed);
        // Re-check the PREROUTING/OUTPUT jumps every time: Docker (or its VM)
        // restarting rebuilds those chains without them.
        let script = format!("{}; exec iptables-restore --noflush", service_chains_setup(super::proxy::CHAIN));
        self.host_shell(&script, Some(&rules)).await.map(drop)
    }

    fn network_policy(&self, node: &str) -> Option<super::netpol::Target> {
        let rt = self.clone();
        let shell: super::netpol::Shell = Arc::new(move |script: String, stdin: Option<String>| {
            let rt = rt.clone();
            Box::pin(async move {
                if host_iptables() {
                    return local_shell(&script, stdin.as_deref()).await;
                }
                rt.host_shell(&script, stdin.as_deref()).await
            })
        });
        Some(super::netpol::Target::Docker { node: node.to_string(), shell })
    }

    async fn host_gateway_ip(&self) -> Result<String> {
        self.pull_image(SANDBOX_IMAGE, false, None).await?;
        let config = Config {
            image: Some(SANDBOX_IMAGE.to_string()),
            cmd: Some(vec!["cat".into(), "/etc/hosts".into()]),
            host_config: Some(HostConfig { extra_hosts: Some(vec!["litek8s-gateway:host-gateway".into()]), ..Default::default() }),
            ..Default::default()
        };
        let created = self.docker.create_container(None::<CreateContainerOptions<String>>, config).await?;
        let result = async {
            self.docker.start_container(&created.id, None::<StartContainerOptions<String>>).await?;
            let mut wait = self.docker.wait_container(&created.id, None::<bollard::container::WaitContainerOptions<String>>);
            while wait.next().await.is_some() {}
            let mut out = String::new();
            let mut logs = self.logs(&created.id, LogOptions::default());
            while let Some(Ok((_, bytes))) = logs.next().await {
                out.push_str(&String::from_utf8_lossy(&bytes));
            }
            out.lines()
                .find(|l| l.contains("litek8s-gateway"))
                .and_then(|l| l.split_whitespace().next())
                .map(str::to_string)
                .context("Docker did not resolve host-gateway")
        }
        .await;
        let _ = self.remove(&created.id).await;
        result
    }

    fn exits(&self) -> BoxStream<'static, String> {
        let docker = self.docker.clone();
        futures_util::stream::unfold(None, move |state: Option<BoxStream<'static, String>>| {
            let docker = docker.clone();
            async move {
                let mut events = match state {
                    Some(s) => s,
                    None => {
                        let filters = HashMap::from([
                            ("type".to_string(), vec!["container".to_string()]),
                            ("event".to_string(), vec!["die".to_string()]),
                            ("label".to_string(), vec![LABEL_POD_UID.to_string()]),
                        ]);
                        docker
                            .events(Some(EventsOptions::<String> { since: None, until: None, filters }))
                            .filter_map(|e| async move { e.ok().and_then(|e| e.actor).and_then(|a| a.id) })
                            .boxed()
                    }
                };
                match events.next().await {
                    Some(id) => Some((id, Some(events))),
                    None => {
                        // The event stream broke (Docker restarted): reconnect.
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        Some((String::new(), None))
                    }
                }
            }
        })
        .filter(|id| std::future::ready(!id.is_empty()))
        .boxed()
    }
}

// ---------------------------------------------------------------------------
// Either backend, chosen at startup

/// The runtime a node runs pods with: crun on Linux, Docker elsewhere (or
/// when asked for).
pub enum NodeRuntime {
    Docker(DockerPods),
    Crun(super::crun::CrunPods),
    Cri(super::cri::CriPods),
}

impl NodeRuntime {
    /// Where image archives for [`Self::import_images`] are staged.
    /// The crun runtime's image store (the Docker API shares it).
    pub(crate) fn image_store(&self) -> Option<std::sync::Arc<super::crun::image::ImageStore>> {
        match self {
            NodeRuntime::Crun(rt) => Some(rt.image_store()),
            NodeRuntime::Docker(_) | NodeRuntime::Cri(_) => None,
        }
    }

    pub fn image_staging_dir(&self) -> std::path::PathBuf {
        match self {
            NodeRuntime::Crun(rt) => rt.image_staging_dir(),
            NodeRuntime::Docker(_) | NodeRuntime::Cri(_) => std::env::temp_dir(),
        }
    }

    /// Load the images of an image archive (`docker save` output) so pods
    /// can use them without a registry.
    pub async fn import_images(&self, archive: std::path::PathBuf) -> Result<Vec<String>> {
        match self {
            NodeRuntime::Crun(rt) => rt.import_images(archive).await,
            NodeRuntime::Cri(_) => bail!("load CRI images with containerd in its k8s.io namespace or pull them from a registry"),
            NodeRuntime::Docker(rt) => {
                let body = Bytes::from(tokio::fs::read(&archive).await?);
                let mut stream = rt.docker.import_image(bollard::image::ImportImageOptions { quiet: true }, body, None);
                let mut names = Vec::new();
                while let Some(item) = stream.next().await {
                    let info = item.context("docker load failed")?;
                    if let Some(line) = info.stream {
                        if let Some(name) = line.trim().strip_prefix("Loaded image: ") {
                            names.push(name.to_string());
                        }
                    }
                }
                Ok(names)
            }
        }
    }
}

macro_rules! each {
    ($self:ident, $rt:ident => $body:expr) => {
        match $self {
            NodeRuntime::Docker($rt) => $body,
            NodeRuntime::Crun($rt) => $body,
            NodeRuntime::Cri($rt) => $body,
        }
    };
}

impl PodRuntime for NodeRuntime {
    fn cached_image_digests(&self, image: &str) -> Option<(String, String)> {
        each!(self, rt => rt.cached_image_digests(image))
    }
    fn runtime_handlers(&self) -> RuntimeHandlers {
        each!(self, rt => rt.runtime_handlers())
    }

    fn scheme(&self) -> &'static str {
        each!(self, rt => rt.scheme())
    }
    fn container_scheme(&self, id: &str) -> &'static str {
        each!(self, rt => rt.container_scheme(id))
    }
    async fn machine(&self) -> Result<MachineInfo> {
        each!(self, rt => rt.machine().await)
    }
    fn validate_pod(&self, pod: &serde_json::Value) -> Result<()> {
        // PSA allows different security settings for Windows and user namespaces.
        // Never fall back to an ordinary Linux sandbox for either request.
        anyhow::ensure!(pod.pointer("/spec/os/name").and_then(serde_json::Value::as_str) != Some("windows"),
            "this Linux node cannot run Windows Pods");
        anyhow::ensure!(pod.pointer("/spec/hostUsers").and_then(serde_json::Value::as_bool) != Some(false),
            "this node does not support Pod user namespaces");
        super::selinux::validate(pod, !matches!(self, NodeRuntime::Docker(_)))?;
        each!(self, rt => rt.validate_pod(pod))
    }
    fn validate_runtime_pod(&self, pod: &serde_json::Value, handler: &str) -> Result<()> {
        each!(self, rt => rt.validate_runtime_pod(pod, handler))
    }
    fn reports_runtime_health(&self) -> bool {
        each!(self, rt => rt.reports_runtime_health())
    }
    fn microvm_health(&self) -> Option<Result<()>> {
        each!(self, rt => rt.microvm_health())
    }
    fn shared_reservations(&self) -> Result<crate::kube::microvm_shared::Reservations> {
        each!(self, rt => rt.shared_reservations())
    }
    async fn runtime_health(&self) -> Result<()> {
        each!(self, rt => rt.runtime_health().await)
    }
    async fn has_image(&self, image: &str) -> Result<bool> {
        each!(self, rt => rt.has_image(image).await)
    }
    async fn pull_image(&self, image: &str, always: bool, auth: Option<(String, String)>) -> Result<()> {
        each!(self, rt => rt.pull_image(image, always, auth).await)
    }
    async fn prepare_image_volume(&self, uid: &str, name: &str, image: &str, policy: super::ImagePullPolicy, auth: Option<(String, String)>) -> Result<std::path::PathBuf> {
        each!(self, rt => rt.prepare_image_volume(uid, name, image, policy, auth).await)
    }
    fn remove_pod_image_volumes(&self, uid: &str) -> Result<()> {
        each!(self, rt => rt.remove_pod_image_volumes(uid))
    }
    async fn ensure_volume(&self, name: &str, labels: HashMap<String, String>) -> Result<bool> {
        each!(self, rt => rt.ensure_volume(name, labels).await)
    }
    async fn remove_volume(&self, name: &str) -> Result<()> {
        each!(self, rt => rt.remove_volume(name).await)
    }
    async fn list_volumes(&self, label: &str) -> Result<Vec<String>> {
        each!(self, rt => rt.list_volumes(label).await)
    }
    fn prune_pod_files(&self, keep: impl Fn(&str) -> bool) {
        each!(self, rt => rt.prune_pod_files(keep))
    }
    async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        each!(self, rt => rt.run_sandbox(spec).await)
    }
    async fn sandbox_ip(&self, id: &str) -> Result<Option<String>> {
        each!(self, rt => rt.sandbox_ip(id).await)
    }

    async fn sandbox_ips(&self, id: &str) -> Result<(Option<String>, Option<String>)> {
        each!(self, rt => rt.sandbox_ips(id).await)
    }

    async fn prepare_sandbox_dirs(&self, sandbox: &str, world_writable: Vec<(String, String)>, subdirs: Vec<String>) -> Result<()> {
        each!(self, rt => rt.prepare_sandbox_dirs(sandbox, world_writable, subdirs).await)
    }
    async fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> Result<String> {
        each!(self, rt => rt.run_container(sandbox, spec).await)
    }
    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        each!(self, rt => rt.inspect(id).await)
    }
    async fn start_created(&self, id: &str) -> Result<()> {
        each!(self, rt => rt.start_created(id).await)
    }
    fn supports_resize(&self) -> bool {
        each!(self, rt => rt.supports_resize())
    }
    fn supports_resize_for(&self, id: &str) -> bool {
        each!(self, rt => rt.supports_resize_for(id))
    }
    fn check_pod_resize(&self, uid: &str, spec: &serde_json::Value) -> Result<()> {
        each!(self, rt => rt.check_pod_resize(uid, spec))
    }
    fn apply_pod_cgroup(&self, uid: &str, spec: &serde_json::Value) -> Result<()> {
        each!(self, rt => rt.apply_pod_cgroup(uid, spec))
    }
    async fn update_resources(&self, id: &str, actual: ResourceTarget<'_>, desired: ResourceTarget<'_>, spec_hash: &str) -> Result<()> {
        each!(self, rt => rt.update_resources(id, actual, desired, spec_hash).await)
    }
    fn mark_resize_restart(&self, id: &str) -> Result<()> {
        each!(self, rt => rt.mark_resize_restart(id))
    }
    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        each!(self, rt => rt.stop(id, grace).await)
    }
    async fn release_terminal_sandbox(&self, id: &str) -> Result<()> {
        each!(self, rt => rt.release_terminal_sandbox(id).await)
    }
    async fn remove(&self, id: &str) -> Result<()> {
        each!(self, rt => rt.remove(id).await)
    }
    async fn remove_unstarted(&self, id: &str) -> Result<()> {
        each!(self, rt => rt.remove_unstarted(id).await)
    }
    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        each!(self, rt => rt.list().await)
    }
    async fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> Result<ExecSession> {
        each!(self, rt => rt.exec(id, command, tty, stdin).await)
    }
    async fn exec_exit_code(&self, exec_id: &str) -> Result<Option<i64>> {
        each!(self, rt => rt.exec_exit_code(exec_id).await)
    }
    async fn exec_check(&self, id: &str, command: Vec<String>, timeout: Duration) -> Result<bool> {
        each!(self, rt => rt.exec_check(id, command, timeout).await)
    }
    async fn resize_exec(&self, exec_id: &str, width: u16, height: u16) -> Result<()> {
        each!(self, rt => rt.resize_exec(exec_id, width, height).await)
    }
    async fn forward(&self, sandbox: &str, port: u16) -> Result<Option<ExecSession>> {
        each!(self, rt => rt.forward(sandbox, port).await)
    }
    fn logs(&self, id: &str, options: LogOptions) -> ByteStream {
        each!(self, rt => rt.logs(id, options))
    }
    async fn stats(&self, id: &str) -> Result<Option<(u64, u64)>> {
        each!(self, rt => rt.stats(id).await)
    }
    async fn apply_service_rules(&self, update: RuleUpdate<'_>) -> Result<()> {
        each!(self, rt => rt.apply_service_rules(update).await)
    }
    fn bundled_pod_cidr(&self) -> Option<String> {
        each!(self, rt => rt.bundled_pod_cidr())
    }
    async fn host_gateway_ip(&self) -> Result<String> {
        each!(self, rt => rt.host_gateway_ip().await)
    }
    fn exits(&self) -> BoxStream<'static, String> {
        each!(self, rt => rt.exits())
    }
    fn reaches_pods_directly(&self) -> bool {
        each!(self, rt => rt.reaches_pods_directly())
    }
    fn network_policy(&self, node: &str) -> Option<super::netpol::Target> {
        each!(self, rt => rt.network_policy(node))
    }
    fn writes_pod_files(&self) -> bool {
        each!(self, rt => rt.writes_pod_files())
    }
    async fn connect(&self, sandbox: &str, port: u16) -> std::io::Result<Option<tokio::net::TcpStream>> {
        each!(self, rt => rt.connect(sandbox, port).await)
    }
    fn container_cgroup(&self, id: &str) -> Option<std::path::PathBuf> {
        each!(self, rt => rt.container_cgroup(id))
    }
    fn sandbox_netdev(&self, sandbox: &str) -> Option<String> {
        each!(self, rt => rt.sandbox_netdev(sandbox))
    }
    fn microvm_cgroups(&self) -> Vec<(String, std::path::PathBuf)> {
        each!(self, rt => rt.microvm_cgroups())
    }
    fn log_files(&self, id: &str) -> Vec<std::path::PathBuf> {
        each!(self, rt => rt.log_files(id))
    }
    fn volume_path(&self, name: &str) -> Option<std::path::PathBuf> {
        each!(self, rt => rt.volume_path(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_binds_bound_hostpath_on_the_daemon() {
        let mut mount = MountSpec {
            source: MountSource::HostPath {
                path: "/daemon-only/bound-path".into(),
                subpath: None,
                create_dir: false,
            },
            target: "/data".into(),
            read_only: true,
            propagation: Propagation::HostToContainer,
        };
        let docker = docker_mount(&mount).unwrap();
        assert_eq!(docker.typ, Some(MountTypeEnum::BIND));
        assert_eq!(docker.source.as_deref(), Some("/daemon-only/bound-path"));
        assert_eq!(docker.target.as_deref(), Some("/data"));
        assert_eq!(docker.read_only, Some(true));
        assert_eq!(docker.volume_options, None);
        let options = docker.bind_options.unwrap();
        assert_eq!(options.create_mountpoint, Some(false));
        assert_eq!(options.propagation, Some(MountBindOptionsPropagationEnum::RSLAVE));

        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("volume");
        std::fs::create_dir(&volume).unwrap();
        std::fs::create_dir(volume.join("nested")).unwrap();
        let file = volume.join("nested").join("file");
        std::fs::write(&file, b"kept").unwrap();
        let volume_path = volume.to_string_lossy().into_owned();

        mount.source = MountSource::HostPath {
            path: volume_path.clone(),
            subpath: Some("nested".into()),
            create_dir: true,
        };
        let refused = docker_mount(&mount).unwrap_err().to_string();
        assert_eq!(refused, DAEMON_HOST_SUBPATH_LIMIT);
        assert!(!refused.contains(&volume_path));
        assert_eq!(std::fs::read(&file).unwrap(), b"kept");
    }

    #[test]
    fn empty_dir_mount_options_use_only_numeric_sizes() {
        let mut labels = HashMap::new();
        assert_eq!(tmpfs_options(&labels).unwrap(), "mode=1777");
        labels.insert(LABEL_TMPFS_BYTES.to_string(), "10485760".to_string());
        assert_eq!(tmpfs_options(&labels).unwrap(), "mode=1777,size=10485760");
        labels.insert(LABEL_TMPFS_BYTES.to_string(), "123,exec".to_string());
        assert!(tmpfs_options(&labels).is_err());
    }

    #[test]
    fn native_empty_dir_sets_group_inheritance_before_start() -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir()?;
        let gid = unsafe { libc::getegid() };
        let labels = HashMap::from([(LABEL_EMPTY_DIR_GROUP.to_string(), gid.to_string())]);
        prepare_native_volume(dir.path(), &labels)?;
        let metadata = dir.path().metadata()?;
        assert_eq!(metadata.gid(), gid);
        assert_eq!(metadata.mode() & 0o7777, 0o2777);
        Ok(())
    }

    #[test]
    fn run_as_non_root_needs_a_numeric_non_zero_uid() {
        assert!(non_root_violation("65534").is_none());
        assert!(non_root_violation("1000:0").is_none());
        for root in ["", "0", "0:0", ":5"] {
            assert_eq!(non_root_violation(root).unwrap(), "container has runAsNonRoot and image will run as root", "{root:?}");
        }
        assert!(non_root_violation("nginx").unwrap().contains("non-numeric user (nginx)"));
    }
}
