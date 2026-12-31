//! The node agent: runs the pods the scheduler binds to its node.
//!
//! An agent holds ONE persistent connection to the API server (see
//! [`protocol`]): pods arrive as pushed events, status goes back on the same
//! connection, and log/exec/port-forward streams are multiplexed over it.
//! Nothing polls and nothing opens a connection per request, which is what
//! makes remote nodes cheap (an `ssh` exec per call costs ~7 ms and ~9 ms of
//! CPU, a resident socket ~0.2 ms; see bench/RESULTS.md).
//!
//! The local node runs in-process over an in-memory pipe; a remote node runs
//! `litek8s node-agent --server http://<apiserver>:6443`, which upgrades one
//! HTTP connection to the same protocol and reconnects if it drops. Running
//! pods survive reconnects: the server resends the node's pods and the agent
//! reconciles.
//!
//! The agent sends a heartbeat every [`HEARTBEAT_INTERVAL`] (the server
//! renews the node's Lease and answers), and drops a connection on which
//! the server has been silent for [`SERVER_SILENCE`], so a half-open
//! connection (after a laptop slept, or a NAT forgot it) is replaced quickly.

pub(crate) mod crun;
pub mod cdi;
mod cni;
mod cri;
#[cfg(test)]
pub(crate) mod quiet_tests;
mod csi;
mod device_plugin;
mod dra;
pub mod hub;
#[cfg(test)]
mod image_pull;
pub(crate) mod image_trust;
mod kube_router;
mod kubelet;
mod node_rpc;
#[cfg(target_os = "linux")]
mod iscsi;
#[cfg(target_os = "linux")]
mod local_device;
#[cfg(target_os = "linux")]
mod local_media;
mod local_resize;
#[cfg(target_os = "linux")]
mod mount_slot;
#[cfg(target_os = "linux")]
mod nfs;
#[cfg(target_os = "linux")]
mod registered;
#[cfg(any(target_os = "linux", test))]
pub mod microvm;
pub mod netpol;
mod obs;
pub(crate) mod policy;
pub mod overlay;
mod pod;
mod podcert;
mod pressure;
mod selinux;
mod shared_starts;
#[cfg(test)]
mod podcert_e2e;
pub(crate) mod probe;
pub mod protocol;
mod proxy;
#[cfg(target_os = "linux")]
pub(crate) use proxy::cleanup_peer_node_ports;
mod pull_secrets;
pub mod relay;
mod rtt;
pub mod runtime;
#[cfg(target_os = "linux")]
mod volume_group;
mod volumes;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use hyper::body::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, BufWriter};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use protocol::{Frame, Message, read_frame, write_frame};
use runtime::{DockerPods, LogOptions, NodeRuntime, PodRuntime};

pub use hub::AgentHub;

/// How often an agent renews its node's Lease.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// A connection the server has been silent on for this long is dead.
pub const SERVER_SILENCE: Duration = Duration::from_secs(35);
/// Node annotation: this node's own heartbeat grace period, in seconds
/// (e.g. a laptop that sleeps), used when longer than the cluster's.
pub const ANNOTATION_GRACE_PERIOD: &str = "litek8s.dev/node-monitor-grace-period";
pub(crate) const ANNOTATION_NETWORK_PROFILE: &str = "litek8s.dev/pod-network-profile";
pub(crate) const ANNOTATION_SERVICE_DATAPLANE: &str = "litek8s.dev/service-dataplane";
pub(crate) const DEFAULT_NETWORK_PROFILE: &str = "builtin/builtin";

/// The crun binary the crun runtime would use, if installed.
pub fn crun_binary() -> Option<PathBuf> {
    crun::find_crun()
}

/// Which container runtime a node runs pods with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum RuntimeChoice {
    /// crun on a Linux host where it is installed (and the agent is root),
    /// Docker otherwise.
    Auto,
    Crun,
    Docker,
    Cri,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PodNetworkMode {
    #[default]
    Builtin,
    Cni,
    Runtime,
}

impl PodNetworkMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Cni => "cni",
            Self::Runtime => "runtime",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PolicyProvider {
    #[default]
    Builtin,
    External,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceDataplane {
    #[default]
    Builtin,
    External,
}

impl ServiceDataplane {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::External => "external",
        }
    }

    pub(crate) fn is_builtin(&self) -> bool {
        *self == Self::Builtin
    }
}

/// External Service forwarding was requested and this host cannot take it
/// over. Startup and install treat it as a failure when a node was requested.
#[derive(Debug)]
pub(crate) struct ExternalTakeover {
    pub(crate) message: String,
}

impl std::fmt::Display for ExternalTakeover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExternalTakeover {}

pub(crate) fn is_external_takeover(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.downcast_ref::<ExternalTakeover>().is_some())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, clap::Args, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeIntegrationOptions {
    /// Local CRI v1 Unix socket, for example unix:///run/containerd/containerd.sock.
    #[arg(long)]
    pub cri_endpoint: Option<String>,
    /// Loopback address of the CRI HTTP streaming server. Defaults to 127.0.0.1:10010.
    #[arg(long)]
    pub cri_stream_address: Option<std::net::SocketAddr>,
    /// Owner of pod interfaces, IPAM, egress NAT and host port rules.
    #[arg(long, value_enum, default_value = "builtin")]
    pub pod_network: PodNetworkMode,
    /// NetworkPolicy enforcement provider.
    #[arg(long, value_enum, default_value = "builtin")]
    pub policy_provider: PolicyProvider,
    /// Owner of Service forwarding on each node (ClusterIP and NodePort).
    #[arg(long, value_enum, default_value = "builtin")]
    pub service_dataplane: ServiceDataplane,
    /// Administrator-owned CNI network configuration list for crun.
    #[arg(long)]
    pub cni_config: Option<PathBuf>,
    /// Administrator-owned CNI executable directory for crun.
    #[arg(long)]
    pub cni_bin_dir: Option<PathBuf>,
    /// Name of the external NetworkPolicy implementation.
    #[arg(long)]
    pub external_policy_provider: Option<String>,
    /// Require CSI support (automatic on new eligible nodes and servers).
    #[arg(long, conflicts_with = "disable_csi")]
    pub enable_csi: bool,
    /// Disable CSI on this server or standalone node.
    #[arg(long)]
    pub disable_csi: bool,
    /// Require the device plugin listener (automatic on new eligible nodes).
    #[arg(long, conflicts_with = "disable_device_plugins")]
    pub enable_device_plugins: bool,
    /// Disable the node-local device plugin listener.
    #[arg(long)]
    pub disable_device_plugins: bool,
    /// Require device plugins in this dedicated directory.
    #[arg(long, conflicts_with = "disable_device_plugins")]
    pub device_plugin_dir: Option<PathBuf>,
    /// Require device plugins and give this resource precedence over bundled CDI.
    #[arg(long = "device-plugin-resource", conflicts_with = "disable_device_plugins")]
    pub device_plugin_resources: Vec<String>,
    /// Require DRA support (automatic on new eligible nodes and servers).
    #[arg(long, conflicts_with = "disable_dra")]
    pub enable_dra: bool,
    /// Disable DRA on this server or standalone node.
    #[arg(long)]
    pub disable_dra: bool,
    /// Enable bundled dedicated microVM Pods alongside crun on Linux amd64.
    #[arg(long)]
    pub enable_microvm: bool,
    /// Override the installed microVM guest asset directory.
    #[arg(long, requires = "enable_microvm")]
    pub microvm_assets: Option<PathBuf>,
    /// Override the installed Dragonball VMM helper.
    #[arg(long, requires = "enable_microvm")]
    pub microvm_helper: Option<PathBuf>,
    /// OS reservations, e.g. cpu=50m,memory=64Mi,ephemeral-storage=1Gi.
    #[arg(long)]
    pub system_reserved: Option<String>,
    /// Orchestrator reservations, using the same format as --system-reserved.
    #[arg(long)]
    pub kube_reserved: Option<String>,
    /// Hard eviction reserves (default memory=32Mi,ephemeral-storage=64Mi).
    #[arg(long)]
    pub eviction_reserved: Option<String>,
    /// Reject runtimes without the requested per-container enforcement.
    #[arg(long = "require-node-limit", value_delimiter = ',', value_parser = ["scratch", "pids", "io"])]
    pub required_node_limits: Vec<String>,
}

pub(super) const MICROVM_NODE_LABEL: &str = "litek8s.dev.node-restriction.kubernetes.io/microvm";
const MICROVM_HEALTH_FEATURE: &str = "microvm-health-v1";

impl NodeIntegrationOptions {
    pub fn network_profile(&self) -> String {
        let policy = match self.policy_provider {
            PolicyProvider::Builtin => "builtin",
            PolicyProvider::None => "none",
            PolicyProvider::External => self.external_policy_provider.as_deref().unwrap_or("external"),
        };
        format!("{}/{policy}", self.pod_network.name())
    }

    pub fn validate(&self, runtime: RuntimeChoice) -> Result<()> {
        self.check_modes(false)?;
        self.validate_network_profile()?;
        pressure::Reservations::parse(self)?;
        if self.enable_microvm {
            anyhow::ensure!(cfg!(all(target_os = "linux", target_arch = "x86_64")),
                "--enable-microvm requires Linux amd64");
            anyhow::ensure!(matches!(runtime, RuntimeChoice::Auto | RuntimeChoice::Crun)
                    && self.pod_network == PodNetworkMode::Builtin
                    && self.policy_provider == PolicyProvider::Builtin && self.service_dataplane.is_builtin(),
                "--enable-microvm requires crun with built-in Pod networking, NetworkPolicy and Service forwarding");
            anyhow::ensure!(self.microvm_assets.as_ref().is_none_or(|path| path.is_absolute())
                    && self.microvm_helper.as_ref().is_none_or(|path| path.is_absolute()),
                "--microvm-assets and --microvm-helper require absolute paths");
        } else {
            anyhow::ensure!(self.microvm_assets.is_none() && self.microvm_helper.is_none(),
                "microVM asset overrides require --enable-microvm");
        }
        for control in &self.required_node_limits {
            anyhow::ensure!(control == "pids" && matches!(runtime, RuntimeChoice::Crun | RuntimeChoice::Auto),
                "{runtime:?} cannot guarantee {control} enforcement");
        }
        match (runtime, self.pod_network) {
            (RuntimeChoice::Cri, PodNetworkMode::Runtime) => {
                let endpoint = self.cri_endpoint.as_deref().context("--runtime=cri requires --cri-endpoint")?;
                let _ = cri_socket_path(endpoint)?;
            }
            (RuntimeChoice::Cri, _) | (_, PodNetworkMode::Runtime) => {
                bail!("--runtime=cri and --pod-network=runtime must be selected together");
            }
            (RuntimeChoice::Crun, PodNetworkMode::Cni) => {
                for path in [&self.cni_config, &self.cni_bin_dir] {
                    anyhow::ensure!(path.as_ref().is_some_and(|p| p.is_absolute()), "--pod-network=cni requires absolute --cni-config and --cni-bin-dir paths");
                }
            }
            (_, PodNetworkMode::Cni) => bail!("--pod-network=cni requires --runtime=crun"),
            _ => {}
        }
        anyhow::ensure!(runtime == RuntimeChoice::Cri || self.cri_endpoint.is_none(), "--cri-endpoint requires --runtime=cri");
        if let Some(address) = self.cri_stream_address {
            anyhow::ensure!(runtime == RuntimeChoice::Cri && address.ip().is_loopback() && address.port() != 0, "--cri-stream-address requires --runtime=cri and a fixed loopback address");
        }
        anyhow::ensure!(self.pod_network == PodNetworkMode::Cni || (self.cni_config.is_none() && self.cni_bin_dir.is_none()), "CNI plugin paths require --pod-network=cni");
        if self.pod_network != PodNetworkMode::Builtin || self.enable_csi || self.device_required() || self.enable_dra {
            anyhow::ensure!(cfg!(target_os = "linux"), "external node integrations require Linux");
        }
        if self.enable_csi {
            anyhow::ensure!(runtime != RuntimeChoice::Docker, "CSI requires the crun or CRI runtime");
        }
        if !self.service_dataplane.is_builtin() {
            anyhow::ensure!(cfg!(target_os = "linux") && runtime != RuntimeChoice::Docker, "external Service forwarding requires Linux with crun or CRI");
        }
        if self.device_required() {
            anyhow::ensure!(runtime != RuntimeChoice::Docker, "device plugins require the crun or CRI runtime");
            anyhow::ensure!(self.device_plugin_dir.as_ref().is_none_or(|path| path.is_absolute()), "--device-plugin-dir must be an absolute path");
            for resource in &self.device_plugin_resources {
                anyhow::ensure!(device_plugin::valid_resource(resource), "invalid --device-plugin-resource {resource:?}");
            }
        } else {
            anyhow::ensure!(self.device_plugin_dir.is_none() && self.device_plugin_resources.is_empty(), "device plugin options require --enable-device-plugins");
        }
        if self.enable_dra {
            anyhow::ensure!(runtime != RuntimeChoice::Docker, "DRA requires the crun or CRI runtime");
        }
        Ok(())
    }

    /// Validate the cluster-wide contract on control-plane-only servers.
    pub fn validate_network_profile(&self) -> Result<()> {
        anyhow::ensure!(self.pod_network == PodNetworkMode::Builtin || self.policy_provider != PolicyProvider::Builtin, "external Pod networking requires an explicit --policy-provider");
        anyhow::ensure!(self.policy_provider == PolicyProvider::External || self.external_policy_provider.is_none(), "--external-policy-provider requires --policy-provider=external");
        if self.policy_provider == PolicyProvider::External {
            anyhow::ensure!(self.external_policy_provider.as_deref() == Some(kube_router::PROVIDER), "--policy-provider=external requires --external-policy-provider=kube-router");
            anyhow::ensure!(self.pod_network == PodNetworkMode::Cni, "kube-router NetworkPolicy requires --pod-network=cni");
        }
        Ok(())
    }

    /// Check host prerequisites before installing or starting a selected node.
    pub fn check_node_host(&self, runtime: RuntimeChoice) -> Result<()> {
        use std::os::unix::fs::FileTypeExt;
        if self.enable_microvm {
            crun::available().map_err(anyhow::Error::msg).context("--enable-microvm requires the built-in crun runtime")?;
        }
        if !self.required_node_limits.is_empty() {
            anyhow::ensure!(crun::available().is_ok() && std::fs::read_to_string("/sys/fs/cgroup/cgroup.controllers")
                .is_ok_and(|controllers| controllers.split_whitespace().any(|name| name == "pids")),
                "--require-node-limit=pids requires crun and the cgroup v2 pids controller");
        }
        if self.enable_csi || self.device_required() || self.enable_dra {
            anyhow::ensure!(!policy::rootless(), "node plugins require privileged Linux outside a rootless user namespace");
            if runtime == RuntimeChoice::Auto {
                crun::available().map_err(anyhow::Error::msg).context("node plugins cannot use the Docker fallback")?;
            }
        }
        if self.enable_csi || self.device_required() || self.enable_dra || self.pod_network != PodNetworkMode::Builtin {
            anyhow::ensure!(cfg!(target_os = "linux") && unsafe { libc::geteuid() } == 0, "external node integrations require privileged Linux");
            anyhow::ensure!(std::path::Path::new("/sys/fs/cgroup/cgroup.controllers").is_file(), "external node integrations require cgroup v2");
        }
        if runtime == RuntimeChoice::Cri {
            let endpoint = cri_socket_path(self.cri_endpoint.as_deref().context("CRI endpoint is required")?)?;
            let metadata = std::fs::metadata(&endpoint).with_context(|| format!("open CRI socket {}", endpoint.display()))?;
            anyhow::ensure!(metadata.file_type().is_socket(), "CRI endpoint is not a Unix socket");
        }
        if self.policy_provider == PolicyProvider::External {
            anyhow::ensure!(std::fs::read_to_string("/proc/sys/net/bridge/bridge-nf-call-iptables").is_ok_and(|v| v.trim() == "1"), "kube-router requires br_netfilter and net.bridge.bridge-nf-call-iptables=1");
        }
        if !self.service_dataplane.is_builtin() {
            anyhow::ensure!(cfg!(target_os = "linux") && unsafe { libc::geteuid() } == 0, "external Service forwarding requires privileged Linux");
            proxy::check_external_host()?;
        }
        Ok(())
    }
}

fn cri_socket_path(endpoint: &str) -> Result<PathBuf> {
    let path = endpoint.strip_prefix("unix://").context("CRI endpoint must use the unix:// scheme")?;
    anyhow::ensure!(path.starts_with('/') && !path.starts_with("//") && !path.contains(['?', '#', '\0']), "CRI endpoint must be an absolute Unix socket path");
    Ok(PathBuf::from(path))
}

pub struct AgentConfig {
    pub node_name: String,
    /// Where pod volumes (configMap, secret, projected) are materialized.
    pub root_dir: PathBuf,
    /// The Node object announced on connect.
    pub node: Value,
    /// This node's address (`status.hostIP`, hostNetwork pods' IP).
    pub node_ip: String,
    /// CDI devices (GPUs...) pods can ask for as extended resources.
    pub devices: Arc<cdi::Devices>,
    pub enable_csi: bool,
    pub service_dataplane: ServiceDataplane,
    pub enable_dra: bool,
}

/// Where pods reach the API server, as announced by the server.
#[derive(Clone, Debug)]
pub(crate) struct ApiEndpoint {
    pub host: String,
    pub port: u16,
    pub dns_host: Option<String>,
}

/// The live connection to the server, while there is one.
pub(crate) struct Link {
    /// Ask this session's single heartbeat writer to publish before a VM launch.
    publish_groups: Option<mpsc::Sender<oneshot::Sender<()>>>,
    tx: mpsc::Sender<Frame>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Option<Value>>>>,
    next_id: AtomicU64,
    /// The nonce sent in this connection's Hello, before any server reply.
    host_source_session: Option<u64>,
    host_source_ack: std::sync::atomic::AtomicBool,
    resource_reports: std::sync::atomic::AtomicBool,
    csi_empty_repair: std::sync::atomic::AtomicBool,
    dra_driver_reports: std::sync::atomic::AtomicBool,
}

struct PendingLookup<'a> {
    link: &'a Link,
    id: u64,
}

impl Drop for PendingLookup<'_> {
    fn drop(&mut self) {
        self.link.pending.lock().unwrap().remove(&self.id);
    }
}

impl Link {
    fn new(tx: mpsc::Sender<Frame>) -> Self {
        Self {
            tx,
            publish_groups: None,
            pending: Mutex::default(),
            next_id: AtomicU64::new(1),
            host_source_session: None,
            host_source_ack: Default::default(),
            resource_reports: Default::default(),
            csi_empty_repair: Default::default(),
            dra_driver_reports: Default::default(),
        }
    }

    pub(crate) async fn get(&self, resource: &str, namespace: &str, name: &str) -> Result<Option<Value>> {
        self.get_with_identity(None, resource, namespace, name).await
    }

    pub(super) async fn get_for_pod(&self, pod: &Value, resource: &str, namespace: &str, name: &str) -> Result<Option<Value>> {
        self.get_with_identity(Some(protocol::PodIdentity::of(pod)), resource, namespace, name).await
    }

    async fn get_with_identity(&self, pod: Option<protocol::PodIdentity>, resource: &str, namespace: &str, name: &str) -> Result<Option<Value>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let _pending = PendingLookup { link: self, id };
        let msg = Message::Get { id, resource: resource.into(), namespace: namespace.into(), name: name.into(), pod };
        if self.tx.send(Frame::Control(msg)).await.is_err() {
            bail!("disconnected from the API server");
        }
        match tokio::time::timeout(Duration::from_secs(15), rx).await {
            Ok(Ok(obj)) => Ok(obj),
            _ => bail!("lookup of {resource} {namespace}/{name} timed out"),
        }
    }

    pub(crate) async fn send(&self, msg: Message) -> bool {
        self.tx.send(Frame::Control(msg)).await.is_ok()
    }
}

/// What stream handlers need to know about a pod, kept by its worker.
#[derive(Default, Clone, Debug)]
pub(crate) struct PodView {
    pub resource_containers: BTreeMap<String, Vec<node_rpc::api::DynamicResource>>,
    pub start_time: String,
    pub started: HashMap<String, String>,
    pub namespace: String,
    pub name: String,
    pub phase: &'static str,
    pub terminal: bool,
    workload: pressure::Workload,
    pub ip: Option<String>,
    /// The pod sandbox's runtime id; it owns the pod's network namespace.
    pub sandbox: Option<String>,
    /// container name → (current container id, previous container id)
    pub containers: HashMap<String, (Option<String>, Option<String>)>,
    /// The pod's labels (log search by selector).
    pub labels: std::collections::BTreeMap<String, String>,
    /// container name → image
    pub images: HashMap<String, String>,
}

enum StreamInput {
    Data(#[allow(dead_code)] u8, Bytes),
    Close,
    Resize(u16, u16),
}

struct OverlayUpdate {
    peers: Vec<overlay::NodePeer>,
    relay: bool,
    link: Arc<Link>,
}

/// A boot can block the worker before it drains its mailbox. Signal teardown
/// immediately, keeping the original message for grace and deletion handling.
/// This belongs to the Pod UID for the worker's lifetime, across HA sessions.
#[derive(Clone)]
struct WorkerMailbox {
    tx: mpsc::UnboundedSender<pod::PodMsg>,
    cancel_boot: Option<watch::Sender<bool>>,
    // Force deletion must interrupt even a long-running replacement hook.
    force_delete: watch::Sender<bool>,
}

impl WorkerMailbox {
    fn send(&self, msg: pod::PodMsg) -> Result<(), mpsc::error::SendError<pod::PodMsg>> {
        if matches!(&msg, pod::PodMsg::Delete { force: true })
            || matches!(&msg, pod::PodMsg::Update(p) if crate::kube::controllers::util::is_deleting(p)
                && p.pointer("/metadata/deletionGracePeriodSeconds").and_then(Value::as_i64) == Some(0))
        {
            self.force_delete.send_replace(true);
        }
        if let Some(cancel) = &self.cancel_boot {
            let stopping = match &msg {
                pod::PodMsg::Delete { .. } | pod::PodMsg::Evict(_) => true,
                pod::PodMsg::Update(pod) => crate::kube::controllers::util::is_deleting(pod),
                _ => false,
            };
            if stopping {
                cancel.send_replace(true);
            }
        }
        self.tx.send(msg)
    }
}

pub struct Agent<R: PodRuntime> {
    rt: Arc<R>,
    config: AgentConfig,
    csi: Option<csi::NodeVolumes>,
    device_plugins: Option<device_plugin::Registration>,
    node_servers: std::sync::OnceLock<node_rpc::Servers>,
    plugin_locks: std::sync::OnceLock<Vec<std::fs::File>>,
    dra: Option<dra::NodeResources>,
    link: watch::Sender<Option<Arc<Link>>>,
    api: Mutex<Option<ApiEndpoint>>,
    workers: Mutex<HashMap<String, WorkerMailbox>>,
    views: Mutex<HashMap<String, PodView>>,
    probe_counts: Mutex<kubelet::ProbeCounts>,
    terminated_containers: Mutex<BTreeMap<(&'static str, i64, &'static str), u64>>,
    view_changes: watch::Sender<()>,
    resources: Mutex<Option<pressure::Report>>,
    /// container id → pod uid, to route exits.
    containers: Mutex<HashMap<String, String>>,
    streams: Mutex<HashMap<u32, (mpsc::UnboundedSender<StreamInput>, JoinHandle<()>)>>,
    image_trust: Option<PathBuf>,
    images: Mutex<HashMap<(String, ImagePullPolicy), ImageState>>,
    /// The address `host-gateway` stands for in pods (found once).
    gateway_ip: tokio::sync::OnceCell<Option<String>>,
    services: Arc<proxy::ServiceCache>,
    proxy: Option<Arc<proxy::Proxy>>,
    /// NetworkPolicy enforcement, when the runtime can.
    netpol: Option<Arc<netpol::NetPol>>,
    /// A selected external provider must complete its first policy sync.
    external_policy_ready: Option<std::sync::atomic::AtomicBool>,
    overlay: Option<Arc<overlay::Overlay>>,
    overlay_updates: watch::Sender<Option<Arc<OverlayUpdate>>>,
    /// The server takes `OverlayStatus` reports on this connection.
    overlay_reports: std::sync::atomic::AtomicBool,
    /// The server takes `PodEvent`s on this connection.
    pod_events: std::sync::atomic::AtomicBool,
    /// pod uid → its persistent volume claims (volume metrics).
    claims: Mutex<HashMap<String, Vec<crate::obs::node::ClaimRef>>>,
    volume_stats: Arc<Mutex<crate::obs::node::VolumeStats>>,
    #[cfg(target_os = "linux")]
    local_mounts: Arc<volume_group::LocalMounts>,
    volume_reclaim: tokio::sync::Mutex<()>,
    shared_starts: shared_starts::Starts,
    /// Observability settings from the server, and the sampler task.
    obs: Mutex<(Option<crate::obs::ObsSettings>, Option<JoinHandle<()>>)>,
}

/// Both EOF and cancellation (including HA failover) end the session.
struct SessionGuard<'a, R: PodRuntime> {
    agent: &'a Agent<R>,
    tasks: [JoinHandle<()>; 3],
}

impl<R: PodRuntime> Drop for SessionGuard<'_, R> {
    fn drop(&mut self) {
        if let Some(proxy) = &self.agent.proxy {
            proxy.disconnect();
        }
        self.agent.clear_overlay_update();
        for task in &self.tasks {
            task.abort();
        }
        if let Some(ready) = &self.agent.external_policy_ready {
            ready.store(false, Ordering::Release);
        }
        self.agent.link.send_replace(None);
        for (_, (_, task)) in self.agent.streams.lock().unwrap().drain() {
            task.abort();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImagePullPolicy {
    Always,
    IfNotPresent,
    Never,
}

#[derive(Clone)]
pub(crate) struct ImageError {
    pub reason: &'static str,
    pub message: String,
}

type ImageResult = Result<Option<image_trust::Approved>, ImageError>;
pub(crate) type ImagePull = oneshot::Receiver<ImageResult>;

struct ImageWaiter {
    result: oneshot::Sender<ImageResult>,
    wake: mpsc::UnboundedSender<pod::PodMsg>,
}

enum ImageState {
    Pulling(Vec<ImageWaiter>),
    Failed(ImageError, tokio::time::Instant),
}

#[tokio::test]
async fn image_requests_share_only_matching_in_flight_pulls() {
    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(
        podcert_e2e::FakeRuntime::default(),
        AgentConfig {
            node_name: "test".into(),
            root_dir: root.path().to_owned(),
            node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: ServiceDataplane::Builtin,
        },
    );
    let (wake, _messages) = mpsc::unbounded_channel();
    let request = |image, policy| agent.request_image(image, policy, None, &wake);
    let first = request("app:test", ImagePullPolicy::Always);
    let shared = request("app:test", ImagePullPolicy::Always);
    let other_policy = request("app:test", ImagePullPolicy::IfNotPresent);
    let missing = request("app:test", ImagePullPolicy::Never);
    assert!(first.await.unwrap().is_ok());
    assert!(shared.await.unwrap().is_ok());
    assert!(other_policy.await.unwrap().is_ok());
    assert_eq!(missing.await.unwrap().err().unwrap().reason, "ErrImageNeverPull");
    assert!(request("cached:test", ImagePullPolicy::Never).await.unwrap().is_ok());
    assert!(request("app:test", ImagePullPolicy::Always).await.unwrap().is_ok());
    let pulls = agent.runtime().image_pulls.lock().unwrap();
    assert_eq!(pulls.len(), 3);
    assert_eq!(pulls.iter().filter(|&&always| always).count(), 2);
    assert_eq!(pulls.last(), Some(&true));
}

/// CSI publishes under `/var/lib/kubelet/pods`. That is the directory this
/// sweep deletes when `--node-dir` is the kubelet root.
fn pod_dir_overlaps_kubelet(root: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let kubelet = canonical(Path::new("/var/lib/kubelet"));
    let pods = canonical(&canonical(root).join("pods"));
    pods.starts_with(&kubelet) || kubelet.starts_with(&pods)
}

fn remove_pod_dir(path: &Path, check_mounts: bool, removal_confirmed: bool) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    let session_guard = if path.join(iscsi::MARKERS).try_exists()? {
        anyhow::ensure!(removal_confirmed, "iSCSI still in use");
        Some(iscsi::reserve(path)?)
    } else { None };
    #[cfg(target_os = "linux")]
    if path.join("local-volumes").try_exists()? {
        anyhow::ensure!(removal_confirmed, "local volume still in use");
        selinux::unpublish_local(path)?;
    }
    #[cfg(target_os = "linux")]
    if path.join("nfs-volumes").try_exists()? {
        anyhow::ensure!(removal_confirmed, "NFS export still in use");
        nfs::unpublish(path)?;
    }
    #[cfg(target_os = "linux")]
    if path.join("volumeDevices").try_exists()? {
        anyhow::ensure!(removal_confirmed, "local block device still in use");
        local_media::block::unpublish(path)?;
    }
    #[cfg(target_os = "linux")]
    if path.join("media-volumes").try_exists()? {
        anyhow::ensure!(removal_confirmed, "local filesystem still in use");
        local_media::filesystem::unpublish(path)?;
    }
    #[cfg(target_os = "linux")]
    if path.join("device-volumes").try_exists()? {
        anyhow::ensure!(removal_confirmed, "local device still in use");
        local_device::unpublish(path)?;
    }
    // Native subPath slots can live beside the backend directories even
    // with a private node root. Check after every backend has detached.
    if check_mounts || path.join("volume-subpaths").try_exists()? {
        anyhow::ensure!(removal_confirmed, "container removal has not finished");
        csi::ensure_unmounted_tree(path)?;
    }
    #[cfg(target_os = "linux")]
    if session_guard.is_some() {
        iscsi::unpublish(path)?;
    }
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => Ok(result?),
    }
}

/// `journal` is `None` when the mount journal cannot be read. An overlapping
/// pod directory stays until a later sweep can tell a leftover from a mount.
/// `retained` includes pods whose container removal failed.
fn orphan_pod_dir_may_be_removed(
    name: &str,
    known: &HashSet<String>,
    retained: &HashSet<String>,
    overlaps_kubelet: bool,
    journal: Option<&HashSet<String>>,
) -> bool {
    if known.contains(name) {
        return false;
    }
    if overlaps_kubelet {
        let Some(journal) = journal else {
            return false;
        };
        if journal.contains(name) || retained.contains(name) {
            return false;
        }
    }
    true
}

#[test]
fn overlapping_kubelet_sweep_keeps_pending_mounts_and_failed_removals() {
    assert!(pod_dir_overlaps_kubelet(Path::new("/var/lib/kubelet")));
    assert!(!pod_dir_overlaps_kubelet(Path::new(
        "/var/lib/litek8s/node-agent"
    )));
    let known = HashSet::from(["live-pod".into()]);
    let retained = HashSet::from(["live-pod".into(), "remove-failed".into()]);
    let journal = HashSet::from(["pending-mount".into()]);
    let keep = |name, overlaps, mounts: Option<&HashSet<String>>| {
        !orphan_pod_dir_may_be_removed(name, &known, &retained, overlaps, mounts)
    };
    assert!(keep("live-pod", true, Some(&journal)));
    assert!(keep("remove-failed", true, Some(&journal)));
    assert!(keep("pending-mount", true, Some(&journal)));
    assert!(!keep("gone", true, Some(&journal)));
    assert!(keep("gone", true, None));
    // Disjoint node data does not contain the kubelet mounts. The journal
    // file is outside the pod directory and is not part of this sweep.
    assert!(!keep("pending-mount", false, Some(&journal)));
    assert!(!keep("remove-failed", false, Some(&journal)));
}

#[test]
fn overlapping_worker_dir_stays_after_failed_removal_without_mounts() {
    let root = tempfile::tempdir().unwrap();
    let pod = root.path().join("pods/worker");
    std::fs::create_dir_all(&pod).unwrap();
    let file = pod.join("runtime-data");
    std::fs::write(&file, "in use").unwrap();

    assert!(remove_pod_dir(&pod, true, false).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "in use");
    remove_pod_dir(&pod, true, true).unwrap();
    assert!(!pod.exists());
}

#[tokio::test]
async fn microvm_boot_cancellation_follows_the_worker_across_sessions() {
    use futures_util::FutureExt;
    use pod::PodMsg;
    use runtime::BootCancellation;

    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(podcert_e2e::FakeRuntime::default(), AgentConfig {
        node_name: "node".into(), root_dir: root.path().into(),
        node: json!({"metadata": {"name": "node"}}), node_ip: "10.0.0.1".into(),
        devices: Default::default(), enable_csi: false, enable_dra: false, service_dataplane: Default::default(),
    });
    for kind in ["terminating", "deleted", "evicted"] {
        let (tx, mut mailbox) = mpsc::unbounded_channel();
        let (cancel, rx) = watch::channel(false);
        let signal = BootCancellation(Some(rx));
        agent.workers.lock().unwrap().insert("uid".into(), WorkerMailbox { tx, force_delete: watch::channel(false).0, cancel_boot: Some(cancel.clone()) });
        let mut pod = json!({"metadata": {"uid": "uid"}});
        agent.upsert(pod.clone());
        let handshake = signal.wait(std::future::pending::<()>());
        tokio::pin!(handshake);
        assert!(handshake.as_mut().now_or_never().is_none());
        let _old = agent.install_test_link();
        agent.link.send_replace(None);
        let _new = agent.install_test_link();
        agent.tell("other", PodMsg::Delete { force: true });
        assert!(handshake.as_mut().now_or_never().is_none());
        match kind {
            "terminating" => {
                pod["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
                agent.upsert(pod);
            }
            "deleted" => agent.tell("uid", PodMsg::Delete { force: true }),
            _ => agent.tell("uid", PodMsg::Evict("MemoryPressure")),
        }
        assert!(handshake.now_or_never().unwrap().is_err());
        // Even a launch queued after the delete sees cancellation before
        // it can acquire a free lock and start side effects.
        let late = BootCancellation(Some(cancel.subscribe()));
        assert!(late.wait(async { panic!("unexpected launch") }).await.is_err());
        assert!(matches!(mailbox.try_recv(), Ok(PodMsg::Update(_))));
        match kind {
            "terminating" => assert!(matches!(mailbox.try_recv(), Ok(PodMsg::Update(p)) if crate::kube::controllers::util::is_deleting(&p))),
            "deleted" => assert!(matches!(mailbox.try_recv(), Ok(PodMsg::Delete { force: true }))),
            _ => assert!(matches!(mailbox.try_recv(), Ok(PodMsg::Evict("MemoryPressure")))),
        }
    }
}

#[tokio::test]
async fn csi_expansion_resync_wakes_existing_workers() {
    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(
        podcert_e2e::FakeRuntime::default(),
        AgentConfig {
            node_name: "test".into(),
            root_dir: root.path().to_owned(),
            node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: true,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
    );
    let (wake, mut messages) = mpsc::unbounded_channel();
    agent.workers.lock().unwrap().insert("mounted-pod".into(), WorkerMailbox { tx: wake, force_delete: watch::channel(false).0, cancel_boot: None });
    let (tx, _reply) = mpsc::channel(1);
    let link = Arc::new(Link::new(tx));
    agent.handle(&link, Message::SyncDone).await;
    assert!(matches!(messages.try_recv(), Ok(pod::PodMsg::Resync)));
}

impl<R: PodRuntime> Agent<R> {
    pub fn new(rt: R, config: AgentConfig) -> Arc<Self> {
        Self::with_overlay(rt, config, None, None)
    }

    fn with_overlay(
        rt: R, config: AgentConfig, overlay: Option<overlay::Overlay>, device_plugins: Option<device_plugin::Registration>,
    ) -> Arc<Self> {
        Self::with_trust(rt, config, overlay, device_plugins, std::env::var_os("LITEK8S_IMAGE_TRUST").map(PathBuf::from))
    }

    fn with_trust(
        rt: R,
        mut config: AgentConfig,
        overlay: Option<overlay::Overlay>,
        device_plugins: Option<device_plugin::Registration>,
        image_trust: Option<PathBuf>,
    ) -> Arc<Self> {
        let (link, _) = watch::channel(None);
        let (overlay_updates, peer_updates) = watch::channel(None);
        let profile = config.node.pointer("/metadata/annotations").and_then(|v| v.get(ANNOTATION_NETWORK_PROFILE)).and_then(Value::as_str);
        let builtin_policy = profile.is_none_or(|profile| profile == DEFAULT_NETWORK_PROFILE);
        let external_policy_ready = (profile == Some(kube_router::PROFILE)).then(std::sync::atomic::AtomicBool::default);
        let netpol = builtin_policy.then(|| rt.network_policy(&config.node_name)).flatten().map(|t| Arc::new(netpol::NetPol::new(t)));
        let proxy = if config.service_dataplane.is_builtin() {
            Some(Arc::new(proxy::Proxy::new(
                config.node_name.clone(), &config.node_ip, overlay.as_ref().and_then(overlay::Overlay::service_source),
            )))
        } else {
            config.node["metadata"]["annotations"][ANNOTATION_SERVICE_DATAPLANE] = json!(config.service_dataplane.name());
            None
        };
        let services = Arc::new(proxy::ServiceCache::default());
        let agent = Arc::new(Self {
            rt: Arc::new(rt),
            csi: config.enable_csi.then(|| csi::NodeVolumes::new(&config.root_dir)),
            device_plugins,
            node_servers: Default::default(),
            plugin_locks: Default::default(),
            dra: config.enable_dra.then(|| dra::NodeResources::new(&config.root_dir)),
            config,
            link,
            api: Mutex::new(None),
            workers: Mutex::new(HashMap::new()),
            views: Mutex::new(HashMap::new()),
            probe_counts: Mutex::default(),
            terminated_containers: Mutex::default(),
            view_changes: watch::Sender::new(()),
            resources: Mutex::default(),
            containers: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
            image_trust,
            images: Mutex::new(HashMap::new()),
            gateway_ip: tokio::sync::OnceCell::new(),
            services,
            proxy,
            netpol,
            external_policy_ready,
            overlay: overlay.map(Arc::new),
            overlay_updates,
            overlay_reports: Default::default(),
            pod_events: Default::default(),
            claims: Mutex::default(),
            volume_stats: Default::default(),
            #[cfg(target_os = "linux")]
            local_mounts: Default::default(),
            volume_reclaim: Default::default(),
            shared_starts: Default::default(),
            obs: Mutex::default(),
        });
        if let Some(proxy) = &agent.proxy {
            let weak = Arc::downgrade(&agent);
            let in_pod: proxy::InPodDial = Arc::new(move |ip: String, port: u16| {
                let weak = weak.clone();
                Box::pin(async move {
                    let agent = weak.upgrade()?;
                    if agent.rt.reaches_pods_directly() {
                        return None;
                    }
                    let sandbox = agent.views.lock().unwrap().values().find(|v| v.ip.as_deref() == Some(ip.as_str()))?.sandbox.clone()?;
                    agent.rt.exec(&sandbox, vec!["nc".into(), ip, port.to_string()], false, true).await.ok()
                })
            });
            let _ = proxy.in_pod.set(in_pod);
            proxy.direct.store(agent.rt.reaches_pods_directly(), Ordering::Relaxed);
            tokio::spawn(proxy::run(proxy.clone(), agent.rt.clone()));
        }
        if let Some(overlay) = &agent.overlay {
            let overlay = overlay.clone();
            tokio::spawn(apply_overlay_updates(
                async move |peers, relay| overlay.apply(peers, relay).await,
                agent.proxy.clone(),
                peer_updates,
            ));
            tokio::spawn(overlay_loop(agent.clone()));
        }
        if agent.csi.is_some() || agent.dra.is_some() {
            tokio::spawn(csi::registry::run(agent.clone()));
        }
        if let Some(np) = agent.netpol.clone() {
            tokio::spawn(np.run());
        }
        let exits = agent.clone();
        tokio::spawn(async move {
            let mut stream = exits.rt.exits();
            while let Some(id) = stream.next().await {
                let uid = exits.containers.lock().unwrap().get(&id).cloned();
                if let Some(uid) = uid {
                    exits.tell(&uid, pod::PodMsg::Died(id));
                }
            }
        });
        agent
    }

    /// Whether pods here are on the cross-node WireGuard overlay.
    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }

    pub(crate) fn link(&self) -> Option<Arc<Link>> {
        self.link.borrow().clone()
    }

    /// Tell the server about something that happened to a pod here (a probe
    /// failed, a container is killed), when it takes such events.
    pub(crate) async fn pod_event(&self, namespace: &str, name: &str, uid: &str, event_type: &str, reason: &str, message: String) {
        if !self.pod_events.load(Ordering::Relaxed) {
            return;
        }
        if let Some(link) = self.link() {
            let msg = Message::PodEvent {
                namespace: namespace.into(),
                name: name.into(),
                uid: uid.into(),
                event_type: event_type.into(),
                reason: reason.into(),
                message,
            };
            link.send(msg).await;
        }
    }

    pub(crate) fn subscribe_link(&self) -> watch::Receiver<Option<Arc<Link>>> {
        self.link.subscribe()
    }

    /// A connection that records outbound frames. Terminal-adoption tests use
    /// it to see that a finished Pod's status is not reported again.
    #[cfg(test)]
    pub(crate) fn install_test_link(&self) -> mpsc::Receiver<Frame> {
        let (tx, rx) = mpsc::channel(32);
        self.link.send_replace(Some(Arc::new(Link::new(tx))));
        rx
    }

    pub(crate) fn api_endpoint(&self) -> Option<ApiEndpoint> {
        self.api.lock().unwrap().clone()
    }

    /// An IP address for `host` as pods see it (`host-gateway` included).
    pub(crate) async fn resolve_host(&self, host: &str) -> Option<String> {
        if host == "host-gateway" {
            return self
                .gateway_ip
                .get_or_init(|| async { self.rt.host_gateway_ip().await.ok() })
                .await
                .clone();
        }
        if host.parse::<std::net::IpAddr>().is_ok() {
            return Some(host.to_string());
        }
        tokio::net::lookup_host((host, 53)).await.ok()?.find(|a| a.is_ipv4()).map(|a| a.ip().to_string())
    }

    pub(crate) fn netpol(&self) -> Option<&Arc<netpol::NetPol>> {
        self.netpol.as_ref()
    }

    pub(crate) fn external_policy_ready(&self) -> bool {
        self.external_policy_ready.as_ref().is_none_or(|ready| ready.load(Ordering::Acquire))
    }

    #[cfg(test)]
    pub(crate) fn namespace_services(&self, namespace: &str) -> Vec<Value> {
        self.services.namespace_services(namespace)
    }

    /// Container environment can be built. False only while a reconnect
    /// sync has not replaced the previous Service list.
    pub(crate) fn service_links_ready(&self) -> bool {
        self.services.ready()
    }

    /// The published Service list for one namespace, together with the
    /// generation that published it. `None` while a reconnect is staged.
    pub(crate) fn service_environment(&self, namespace: &str) -> Option<(u64, Vec<Value>)> {
        self.services.environment(namespace)
    }

    pub(crate) fn service_generation(&self) -> u64 {
        self.services.generation()
    }

    pub(crate) fn watch_service_links(&self) -> watch::Receiver<bool> {
        self.services.subscribe()
    }

    pub(crate) fn runtime(&self) -> &Arc<R> {
        &self.rt
    }

    pub(crate) fn has_worker(&self, uid: &str) -> bool {
        self.workers.lock().unwrap().contains_key(uid)
    }

    pub(crate) fn config(&self) -> &AgentConfig {
        &self.config
    }

    fn tell(&self, uid: &str, msg: pod::PodMsg) {
        if let Some(tx) = self.workers.lock().unwrap().get(uid) {
            let _ = tx.send(msg);
        }
    }

    fn reconcile_mounted_expansions(&self) {
        if self.csi.is_some() {
            for worker in self.workers.lock().unwrap().values() {
                let _ = worker.send(pod::PodMsg::Resync);
            }
        }
    }

    fn metric_claims(&self) -> Vec<crate::obs::node::ClaimRef> {
        let mut claims: Vec<_> = self.claims.lock().unwrap().values().flatten().cloned().collect();
        if let Some(csi) = &self.csi {
            csi.add_usage(&mut claims);
        }
        claims
    }

    pub(crate) fn track_claim(&self, uid: &str, claim: crate::obs::node::ClaimRef) {
        let mut claims = self.claims.lock().unwrap();
        let list = claims.entry(uid.to_string()).or_default();
        list.retain(|c| c.claim != claim.claim || c.namespace != claim.namespace);
        list.push(claim);
    }

    pub(crate) fn set_view(&self, uid: &str, view: PodView) {
        self.views.lock().unwrap().insert(uid.to_string(), view);
        self.view_changes.send_replace(());
    }

    pub(crate) fn track_container(&self, id: &str, uid: &str) {
        self.containers.lock().unwrap().insert(id.to_string(), uid.to_string());
    }

    pub(crate) fn untrack_container(&self, id: &str) {
        self.containers.lock().unwrap().remove(id);
    }

    /// Share an in-flight image request with matching policy and credentials.
    /// Each container start consumes its own result so a later start can
    /// resolve an updated tag or an image removed from the runtime's cache.
    pub(crate) fn request_image(
        self: &Arc<Self>,
        image: &str,
        policy: ImagePullPolicy,
        auth: Option<(String, String)>,
        notify: &mpsc::UnboundedSender<pod::PodMsg>,
    ) -> ImagePull {
        // Pulls with other credentials (or none) are tracked apart: one that
        // failed without them must not fail a pod that has them.
        let identity = match &auth {
            None => image.to_string(),
            Some(a) => format!("{image}\0{}", crate::kube::controllers::util::hash_of(&serde_json::json!([a.0, a.1]))),
        };
        let key = (identity, policy);
        let (result, receiver) = oneshot::channel();
        let waiter = ImageWaiter { result, wake: notify.clone() };
        let mut images = self.images.lock().unwrap();
        match images.get_mut(&key) {
            Some(ImageState::Pulling(waiters)) => {
                waiters.push(waiter);
                return receiver;
            }
            Some(ImageState::Failed(error, at)) if at.elapsed() < Duration::from_secs(10) => {
                let _ = waiter.result.send(Err(error.clone()));
                return receiver;
            }
            _ => {}
        }
        images.retain(|_, state| !matches!(state, ImageState::Failed(_, at) if at.elapsed() >= Duration::from_secs(10)));
        images.insert(key.clone(), ImageState::Pulling(vec![waiter]));
        let agent = self.clone();
        let image = image.to_string();
        tokio::spawn(async move {
            let result = if policy == ImagePullPolicy::Never {
                match agent.rt.has_image(&image).await {
                    Ok(true) => Ok(None),
                    Ok(false) => Err(ImageError {
                        reason: "ErrImageNeverPull",
                        message: format!("Container image {image:?} is not present with pull policy Never"),
                    }),
                    Err(error) => Err(ImageError { reason: "ImageInspectError", message: format!("{error:#}") }),
                }
            } else {
                agent.rt.pull_image(&image, policy == ImagePullPolicy::Always, auth).await.map(|_| None)
                    .map_err(|error| ImageError { reason: "ErrImagePull", message: format!("{error:#}") })
            };
            let previous = {
                let mut images = agent.images.lock().unwrap();
                let previous = images.remove(&key);
                if let Err(error) = &result {
                    images.insert(key, ImageState::Failed(error.clone(), tokio::time::Instant::now()));
                }
                previous
            };
            if let Some(ImageState::Pulling(waiters)) = previous {
                for waiter in waiters {
                    if waiter.result.send(result.clone()).is_ok() {
                        let _ = waiter.wake.send(pod::PodMsg::Wake);
                    }
                }
            }
        });
        receiver
    }

    fn upsert(self: &Arc<Self>, pod_obj: Value) {
        let uid = pod_obj.pointer("/metadata/uid").and_then(Value::as_str).unwrap_or_default().to_string();
        if uid.is_empty() {
            return;
        }
        let mut workers = self.workers.lock().unwrap();
        if let Some(tx) = workers.get(&uid) {
            let _ = tx.send(pod::PodMsg::Update(pod_obj));
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let vm_class = pod_obj["spec"]["runtimeClassName"].is_string()
            && matches!(self.rt.runtime_handlers(), runtime::RuntimeHandlers::CrunWithMicrovm);
        workers.insert(uid.clone(), WorkerMailbox {
            tx: tx.clone(),
            force_delete: watch::channel(false).0,
            cancel_boot: vm_class.then(|| watch::channel(false).0),
        });
        drop(workers);
        let agent = self.clone();
        tokio::spawn(async move {
            pod::run(agent.clone(), pod_obj, tx, rx).await;
            agent.workers.lock().unwrap().remove(&uid);
            agent.views.lock().unwrap().remove(&uid);
            agent.probe_counts.lock().unwrap().remove(&uid);
            agent.view_changes.send_replace(());
            agent.claims.lock().unwrap().remove(&uid);
        });
    }

    /// Remove containers and volumes of pods the server no longer knows.
    async fn cleanup_orphans(self: &Arc<Self>) {
        // List first: a pod worker started after the listing is known below,
        // so its new containers are never taken for orphans.
        let device_owners = self.config.devices.owners();
        let Ok(containers) = self.rt.list().await else { return };
        let known: HashSet<String> = self.workers.lock().unwrap().keys().cloned().collect();
        let node = self.config.node_name.clone();
        let mut live = known.clone();
        for c in &containers {
            // Another agent's container on a shared runtime is not ours.
            if c.labels.get(runtime::LABEL_NODE).is_some_and(|n| *n != node) {
                continue;
            }
            let uid = c.labels.get(runtime::LABEL_POD_UID).cloned().unwrap_or_default();
            if !known.contains(&uid) && self.rt.remove(&c.id).await.is_err() {
                live.insert(uid);
            }
        }
        // A remove that returned success can still leave a workload whose
        // state the runtime cannot confirm. Keep its devices until a relist
        // shows it stopped.
        let Ok(remaining) = self.rt.list().await else { return };
        // Also recovers an interrupted removal between freeing a sandbox
        // and committing the deletion of its host firewall tables.
        let _ = netpol::prune_egress(&*self.rt).await;
        for c in &remaining {
            if c.labels.get(runtime::LABEL_NODE).is_some_and(|n| *n != node) {
                continue;
            }
            if c.state.is_active() {
                let uid = c.labels.get(runtime::LABEL_POD_UID).cloned().unwrap_or_default();
                if !known.contains(&uid) {
                    live.insert(uid);
                }
            }
        }
        {
            let workers = self.workers.lock().unwrap();
            for uid in device_owners {
                if !live.contains(&uid) && !workers.contains_key(&uid)
                    && !remaining.iter().any(|c| {
                        c.labels.get(runtime::LABEL_POD_UID) == Some(&uid)
                            && c.labels.get(runtime::LABEL_NODE).is_none_or(|n| *n == node)
                    })
                {
                    self.config.devices.release(&uid);
                }
            }
        }
        if let Some(plugins) = &self.device_plugins {
            let workers = self.workers.lock().unwrap();
            plugins.manager.prune(|uid| live.contains(uid) || workers.contains_key(uid));
        }
        tokio::join!(
            async {
                if let Some(csi) = &self.csi {
                    csi.orphans(&live, |uid| self.has_worker(uid), self.link().as_deref()).await;
                }
            },
            async {
                if let Some(dra) = &self.dra {
                    let mut retained = live.clone();
                    for c in &remaining {
                        if c.labels.get(runtime::LABEL_NODE).is_none_or(|n| *n == node)
                            && let Some(uid) = c.labels.get(runtime::LABEL_POD_UID)
                        {
                            retained.insert(uid.clone());
                        }
                    }
                    dra.orphans(&retained, |uid| {
                        self.has_worker(uid) || self.device_plugins.as_ref()
                            .is_some_and(|plugins| plugins.manager.has_allocations(uid))
                    }).await;
                }
            },
        );
        {
            let workers = self.workers.lock().unwrap();
            self.rt.prune_pod_files(|uid| live.contains(uid) || workers.contains_key(uid));
        }
        if let Ok(volumes) = self.rt.list_volumes(&format!("{}={node}", runtime::LABEL_NODE)).await {
            for v in volumes {
                // Workers may have started since the container listing.
                // Only collect our own scratch names, including the legacy
                // short-UID form still used by process Pods.
                let retained = {
                    let workers = self.workers.lock().unwrap();
                    volumes::retain_scratch(&v, live.iter().chain(workers.keys()))
                };
                if !retained {
                    let _ = self.rt.remove_volume(&v).await;
                }
            }
        }
        let pods_dir = self.config.root_dir.join("pods");
        // `--node-dir /var/lib/kubelet` puts this directory on the CSI publish
        // and subpath mounts. remove_dir_all would follow a bind that is still
        // journaled or still held by a container remove that has to be retried.
        // The journal file itself stays at the node root either way.
        // MCS and local volume reservations must also outlive every
        // retained runtime object and every pending CSI cleanup.
        let overlaps = pod_dir_overlaps_kubelet(&self.config.root_dir) || selinux::enabled();
        let journal = if overlaps {
            self.csi.as_ref().map_or_else(|| Some(HashSet::new()), |csi| csi.journal_pods())
        } else {
            None
        };
        if let Ok(entries) = std::fs::read_dir(&pods_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let workers = self.workers.lock().unwrap();
                if !workers.contains_key(&name)
                    && orphan_pod_dir_may_be_removed(&name, &known, &live, overlaps, journal.as_ref())
                {
                    #[cfg(target_os = "linux")]
                    if entry.path().join(iscsi::MARKERS).exists() && !live.contains(&name) {
                        // Never run iscsiadm under the worker map lock.
                        let path = entry.path();
                        tokio::task::spawn_blocking(move || {
                            if let Err(e) = remove_pod_dir(&path, overlaps, true) {
                                eprintln!("node-agent: orphan iSCSI teardown: {e:#}");
                            }
                        });
                        continue;
                    }
                    // Native NFS targets live below the Pod directory even
                    // when the node directory is disjoint from the kubelet.
                    let _ = remove_pod_dir(&entry.path(), overlaps, !live.contains(&name));
                }
            }
        }
    }

    /// Run one session over an established connection, until it ends.
    pub async fn session<IO>(self: &Arc<Self>, io: IO) -> Result<()>
    where
        IO: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (reader, writer) = tokio::io::split(io);
        let mut reader = BufReader::new(reader);
        let (tx, mut rx) = mpsc::channel::<Frame>(1024);
        let mut features: Vec<String> = crate::obs::AGENT_FEATURES.iter().map(|f| f.to_string()).collect();
        features.push(protocol::ROLLOUT_SAMPLE_FEATURE.into());
        if self.runtime().runtime_handlers().supports_supplemental_groups_policy() {
            features.push(protocol::SUPPLEMENTAL_GROUPS_POLICY_FEATURE.into());
        }
        let mut node = self.config.node.clone();
        if let Some(report) = self.resources.lock().unwrap().as_ref() {
            features.push(pressure::FEATURE.into());
            report.apply(&mut node["status"]);
        }
        if self.overlay.is_some() {
            features.push(OVERLAY_STATUS_FEATURE.into());
            features.push(WIREGUARD_PSK_FEATURE.into());
        }
        let host_source_session = (self.overlay.is_some() && self.proxy.is_some())
            .then(|| rand_core::RngCore::next_u64(&mut rand_core::OsRng));
        if let Some(session) = host_source_session {
            self.clear_overlay_update();
            node["metadata"]["annotations"][overlay::ANNOTATION_HOST_SOURCE_SESSION] = json!(session.to_string());
        }
        features.extend([
            protocol::MACHINE_FEATURE,
            protocol::KUBELET_PODS_FEATURE,
            protocol::KUBELET_METRICS_FEATURE,
            protocol::KUBELET_READ_FEATURE,
            protocol::POD_EVENTS_FEATURE,
            protocol::LOAD_BALANCER_OWNER_FEATURE,
            protocol::VOLUME_RECLAIM_FEATURE,
            protocol::LOCAL_BACKING_FEATURE,
            protocol::SERVICE_SNAPSHOT_FEATURE,
            protocol::SERVICE_SNAPSHOT_BATCHES_FEATURE,
        ].map(str::to_string));
        if self.csi.is_some() {
            features.push(csi::FEATURE.into());
        }
        if self.device_plugins.is_some() {
            features.push(device_plugin::FEATURE.into());
        }
        if self.dra.is_some() {
            features.push(dra::FEATURE.into());
        }
        if self.netpol.is_some() {
            features.extend([netpol::FEATURE, netpol::GUARD_FEATURE].map(str::to_string));
            if self.runtime().scheme() == "crun" && self.config().node.pointer("/spec/podCIDRs")
                .and_then(Value::as_array).is_none_or(|cidrs| cidrs.len() <= 1)
            {
                features.push(netpol::REQUIRED_GUARD_FEATURE.into());
                features.push(netpol::ISOLATION_FEATURE.into());
                if std::env::var_os("LITEK8S_EGRESS_CONFIG").is_some()
                    && netpol::egress_capable().await && netpol::prune_egress(&*self.rt).await.is_ok()
                {
                    features.push(crate::kube::egress::FEATURE.into());
                }
            }
        }
        if self.rt.microvm_health().is_some() {
            features.push(MICROVM_HEALTH_FEATURE.into());
        }
        tx.send(Frame::Control(Message::Hello { node, features }))
            .await
            .ok()
            .context("connection closed")?;
        let writer_task = tokio::spawn(async move {
            let mut writer = BufWriter::new(writer);
            while let Some(frame) = rx.recv().await {
                if write_frame(&mut writer, &frame).await.is_err() {
                    break;
                }
                if rx.is_empty() && writer.flush().await.is_err() {
                    break;
                }
            }
        });
        let (publish_groups, mut publications) = mpsc::channel::<oneshot::Sender<()>>(32);
        let link = Arc::new(Link { host_source_session, publish_groups: Some(publish_groups), ..Link::new(tx.clone()) });
        let heartbeat_tx = tx.clone();
        let agent = self.clone();
        let heartbeat = tokio::spawn(async move {
            let mut tick = tokio::time::interval(HEARTBEAT_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let monitor_runtime = agent.rt.reports_runtime_health();
            let external_policy = agent.external_policy_ready.as_ref();
            let dual_stack = agent.config.node.pointer("/spec/podCIDRs/1").is_some();
            let mut was_ready = true;
            let mut vm_was_ready = true;
            loop {
                let publication = tokio::select! {
                    _ = tick.tick() => None,
                    Some(request) = publications.recv() => Some(request),
                };
                let microvm_ready = agent.rt.microvm_health().map(|health| {
                    let ready = health.is_ok();
                    if vm_was_ready != ready {
                        if let Err(error) = health {
                            eprintln!("node-agent: microVM eligibility withdrawn: {error:#}");
                        } else {
                            eprintln!("node-agent: microVM preflight recovered");
                        }
                        vm_was_ready = ready;
                    }
                    ready
                });
                let message = if monitor_runtime || external_policy.is_some() || microvm_ready.is_some() {
                    let health = async {
                        if let Some(policy_ready) = external_policy {
                            let health = kube_router::health(dual_stack).await;
                            policy_ready.store(health.is_ok(), Ordering::Release);
                            health?;
                        }
                        agent.rt.runtime_health().await
                    }.await;
                    let ready = health.is_ok();
                    if was_ready != ready {
                        if let Err(error) = health {
                            eprintln!("node-agent: runtime dependency unavailable: {error:#}");
                        } else {
                            eprintln!("node-agent: runtime dependency recovered");
                        }
                        was_ready = ready;
                    }
                    let shared_reservations = microvm_ready.and_then(|_| match agent.shared_starts.snapshot(|| agent.rt.shared_reservations()) {
                        Ok(groups) => Some(groups),
                        Err(error) => {
                            eprintln!("node-agent: cannot report shared microVM reservations: {error:#}");
                            None
                        }
                    });
                    Message::RuntimeHeartbeat { ready, microvm_ready, shared_reservations }
                } else {
                    Message::Heartbeat
                };
                let reported = matches!(&message, Message::RuntimeHeartbeat {
                    ready: true, microvm_ready: Some(true), shared_reservations: Some(_),
                });
                if heartbeat_tx.send(Frame::Control(message)).await.is_err() {
                    return;
                }
                // The worker queues its authoritative grant lookup behind
                // this report on the same ordered connection.
                if reported && let Some(sent) = publication {
                    let _ = sent.send(());
                }
            }
        });
        // Containers can outlive their pod when the runtime fails mid-way
        // (a create that succeeded behind a timed-out start): sweep them.
        let (synced, mut ready) = watch::channel(false);
        let sweeper = {
            let agent = self.clone();
            let link = link.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
                tick.tick().await;
                loop {
                    tokio::select! {
                        _ = tick.tick() => {}
                        changed = ready.changed() => if changed.is_err() { break },
                    }
                    if *ready.borrow_and_update() && agent.link().is_some_and(|current| Arc::ptr_eq(&current, &link)) {
                        agent.cleanup_orphans().await;
                    }
                }
            })
        };

        let _session = SessionGuard { agent: self, tasks: [heartbeat, sweeper, writer_task] };
        let mut device_reports = tokio::task::JoinSet::new();
        // Only this connection's completed inventory can retire a worker.
        // Dropping a partial feed discards its candidates, not the workers.
        let mut unseen = None;
        loop {
            let frame = match tokio::time::timeout(SERVER_SILENCE, read_frame(&mut reader)).await {
                Ok(frame) => frame?,
                Err(_) => bail!("no word from the server for {}s", SERVER_SILENCE.as_secs()),
            };
            let Some(frame) = frame else { break };
            match frame {
                Frame::Control(msg) => {
                    if let Message::Welcome { service_dataplane, .. } = &msg {
                        anyhow::ensure!(*service_dataplane == self.config.service_dataplane, "server Service dataplane does not match the agent's {}", self.config.service_dataplane.name());
                    }
                    match &msg {
                        // Welcome also covers older hubs without the Peers marker.
                        // Resync requests a status replay, not a fresh inventory.
                        Message::Welcome { .. } | Message::Peers { service_sync: true, .. } => {
                            synced.send_replace(false);
                            unseen = Some(self.workers.lock().unwrap().keys().cloned().collect::<HashSet<_>>());
                        }
                        Message::ServiceSnapshot { more: true, .. } => { synced.send_replace(false); }
                        Message::PodUpsert { pod } => {
                            if let Some(unseen) = &mut unseen {
                                unseen.remove(crate::kube::controllers::util::s(pod, "/metadata/uid"));
                            }
                        }
                        Message::PodDelete { uid, .. } => {
                            // Honor an explicit deletion's own grace period.
                            if let Some(unseen) = &mut unseen {
                                unseen.remove(uid);
                            }
                        }
                        Message::SyncDone => {
                            if let Some(unseen) = unseen.take()
                                && self.link.borrow().as_ref().is_some_and(|current| Arc::ptr_eq(current, &link))
                            {
                                // Keep the worker registered until normal teardown
                                // has released its containers, mounts and devices.
                                for uid in unseen {
                                    self.tell(&uid, pod::PodMsg::Delete { force: true });
                                }
                                synced.send_replace(true);
                            }
                        }
                        _ => {}
                    }
                    if let Message::Welcome { device_plugin_reports: true, .. } = &msg
                        && let Some(plugins) = &self.device_plugins
                        && device_reports.is_empty()
                    {
                        let resources = plugins.manager.subscribe();
                        device_reports.spawn(report_device_resources(tx.clone(), resources));
                    }
                    self.handle(&link, msg).await;
                }
                Frame::Data { stream, channel, bytes } => self.stream_input(stream, StreamInput::Data(channel, bytes)),
                Frame::CloseInput { stream } => self.stream_input(stream, StreamInput::Close),
            }
        }
        Ok(())
    }

    fn clear_overlay_update(&self) {
        self.overlay_updates.send_modify(|update| {
            *update = None;
            if let Some(proxy) = &self.proxy {
                proxy.clear_confirmed_peers();
            }
        });
    }

    fn stream_input(&self, stream: u32, input: StreamInput) {
        if let Some((tx, _)) = self.streams.lock().unwrap().get(&stream) {
            let _ = tx.send(input);
        }
    }

    async fn reclaim_volume(&self, link: &Arc<Link>, name: &str, uid: &str) -> Result<()> {
        use crate::kube::controllers::local_volume;
        let Ok(_guard) = self.volume_reclaim.try_lock() else { return Ok(()) };
        let Some(pv) = link.get("local-volume-reclaim", "", name).await? else { return Ok(()) };
        if !self.link().is_some_and(|current| Arc::ptr_eq(&current, link))
            || pv.pointer("/metadata/uid").and_then(Value::as_str) != Some(uid)
            || !local_volume::reclaim_requested(&pv, &self.config.node_name)
        {
            return Ok(());
        }
        self.rt.remove_volume(&volumes::pv_volume_name(name)).await?;
        link.send(Message::VolumeReclaimed { name: name.into(), uid: uid.into() }).await;
        Ok(())
    }

    async fn handle(self: &Arc<Self>, link: &Arc<Link>, msg: Message) {
        match msg {
            Message::Welcome { api_host, api_port, resource_reports, cluster_dns, cluster_dns_ip, obs, overlay_status, host_source_ack, network_policy, pod_events, csi_enabled, csi_empty_repair, dra_enabled, dra_driver_reports, service_snapshot, loadbalancer_owner, .. } => {
                if let Some(proxy) = &self.proxy {
                    proxy.welcome(loadbalancer_owner);
                    if loadbalancer_owner.is_some() {
                        self.services.hold_for_legacy();
                    } else {
                        self.services.resume_legacy_updates();
                    }
                } else {
                    // Keep the previous complete list visible. A snapshot
                    // server publishes when its last batch arrives. An older
                    // server publishes the incremental updates at SyncDone.
                    if service_snapshot {
                        self.services.hold_for_snapshot();
                    } else {
                        self.services.hold_for_legacy();
                    }
                }
                let dns_host = cluster_dns.then(|| cluster_dns_ip.map(|ip| ip.to_string()).unwrap_or_else(|| api_host.clone()));
                if let Some(np) = self.netpol.clone() {
                    if !network_policy {
                        np.unsupported();
                    }
                    let agent = self.clone();
                    let host = dns_host.clone().unwrap_or_else(|| api_host.clone());
                    tokio::spawn(async move {
                        let dns = agent.resolve_host(&host).await.and_then(|ip| ip.parse().ok());
                        np.set_dns(dns.into_iter().collect());
                    });
                }
                *self.api.lock().unwrap() = Some(ApiEndpoint { host: api_host, port: api_port, dns_host });
                self.overlay_reports.store(overlay_status, Ordering::Relaxed);
                link.host_source_ack.store(host_source_ack, Ordering::Relaxed);
                link.resource_reports.store(resource_reports, Ordering::Release);
                link.csi_empty_repair.store(csi_empty_repair, Ordering::Release);
                link.dra_driver_reports.store(dra_driver_reports, Ordering::Release);
                self.pod_events.store(pod_events, Ordering::Relaxed);
                if let Some(csi) = &self.csi {
                    csi.welcomed(csi_enabled);
                }
                if let Some(dra) = &self.dra {
                    dra.welcomed(dra_enabled);
                }
                self.link.send_replace(Some(link.clone()));
                obs::configure(self, obs);
            }
            Message::HeartbeatAck => {}
            Message::Resync => {
                self.link.send_replace(Some(link.clone()));
                self.reconcile_mounted_expansions();
            }
            Message::Peers { peers, relay, node_port_ips, service_sync } => {
                if service_sync && let Some(proxy) = &self.proxy {
                    proxy.begin_sync();
                    self.services.hold_for_legacy();
                }
                if self.overlay.is_some() {
                    self.overlay_updates.send_modify(|update| {
                        if let Some(proxy) = &self.proxy {
                            proxy.replace_peers(&peers, &[], None);
                        }
                        *update = Some(Arc::new(OverlayUpdate { peers, relay, link: link.clone() }));
                    });
                } else if let Some(proxy) = &self.proxy {
                    proxy.replace_peers(&peers, &node_port_ips, None);
                }
            }
            Message::NetPolicy { pods, full } => {
                if let Some(np) = &self.netpol {
                    np.update(pods, full);
                }
            }
            Message::PodUpsert { pod } => self.upsert(pod),
            Message::PodDelete { uid, force } => self.tell(&uid, pod::PodMsg::Delete { force }),
            Message::SyncDone => {
                self.services.finish_legacy();
                if let Some(proxy) = &self.proxy {
                    proxy.sync_done();
                }
                // Lag restarts the feed with a pod list and no claim replay.
                self.reconcile_mounted_expansions();
            }
            Message::VolumeReclaim { name, uid } => {
                let agent = self.clone();
                let link = link.clone();
                tokio::spawn(async move {
                    if let Err(error) = agent.reclaim_volume(&link, &name, &uid).await {
                        eprintln!("node-agent: local volume reclaim of {name}: {error:#}");
                    }
                });
            }
            Message::VolumeDelete { name } => {
                eprintln!("node-agent: ignoring legacy volume delete for {name} without a PV UID");
            }
            Message::ServiceSnapshot { services, more } => {
                self.services.push_snapshot(services, more);
            }
            Message::ServiceUpdate { namespace, name, service, endpoints } => {
                if let Some(proxy) = &self.proxy {
                    self.services.update(namespace.clone(), name.clone(), service.clone());
                    proxy.update(namespace, name, service, endpoints);
                } else {
                    self.services.update(namespace, name, service);
                }
            }
            Message::ObjectChanged { resource, namespace, name } => {
                for tx in self.workers.lock().unwrap().values() {
                    let _ = tx.send(pod::PodMsg::ObjectChanged { resource: resource.clone(), namespace: namespace.clone(), name: name.clone() });
                }
            }
            Message::GetResult { id, object } => {
                if let Some(tx) = link.pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(object);
                }
            }
            Message::Exec { stream, pod_uid, container, command, stdin, tty } => {
                let target = self.stream_container_id(&pod_uid, &container, false, true);
                self.spawn_stream(link, stream, move |agent, link, input| {
                    exec_stream(agent, link, stream, target, command, stdin, tty, input)
                });
            }
            Message::Logs { stream, pod_uid, container, follow, previous, timestamps, tail_lines, since_seconds, limit_bytes } => {
                let target = self.container_id(&pod_uid, &container, previous);
                let options = LogOptions { follow, tail_lines, timestamps, since_seconds };
                self.spawn_stream(link, stream, move |agent, link, _input| {
                    logs_stream(agent, link, stream, target, options, limit_bytes)
                });
            }
            Message::LogQuery { stream, query } => {
                self.spawn_stream(link, stream, move |agent, link, _input| obs::log_query_stream(agent, link, stream, query));
            }
            Message::MachineReport { stream, what } => {
                self.spawn_stream(link, stream, move |agent, link, _input| obs::machine_report(agent, link, stream, what));
            }
            Message::KubeletPods { stream } => {
                self.spawn_stream(link, stream, move |agent, link, _| kubelet::pods_stream(agent, link, stream));
            }
            Message::KubeletRead { stream, endpoint, query } => {
                self.spawn_stream(link, stream, move |agent, link, _| kubelet::read_stream(agent, link, stream, endpoint, query));
            }
            Message::KubeletMetrics { stream, resource } => {
                self.spawn_stream(link, stream, move |agent, link, _| kubelet::metrics_stream(agent, link, stream, resource));
            }
            Message::RolloutSample { stream, pod_uid, port, signal } => {
                self.spawn_stream(link, stream, move |agent, link, _| obs::rollout_sample(agent, link, stream, pod_uid, port, signal));
            }
            Message::PortForward { stream, pod_uid, port } => {
                let target = self.views.lock().unwrap().get(&pod_uid).and_then(|v| Some((v.sandbox.clone()?, v.ip.clone())));
                self.spawn_stream(link, stream, move |agent, link, input| port_forward_stream(agent, link, stream, pod_uid, target, port, input));
            }
            Message::Resize { stream, width, height } => self.stream_input(stream, StreamInput::Resize(width, height)),
            Message::Cancel { stream } => {
                if let Some((_, task)) = self.streams.lock().unwrap().remove(&stream) {
                    task.abort();
                }
            }
            other => eprintln!("node-agent: unexpected message {other:?}"),
        }
    }

    /// Resolve a pod container to a runtime container id, or the reason
    /// there is none (as the API server words it).
    fn container_id(&self, uid: &str, container: &str, previous: bool) -> Result<String, String> {
        self.stream_container_id(uid, container, previous, false)
    }

    fn stream_container_id(&self, uid: &str, container: &str, previous: bool, exec: bool) -> Result<String, String> {
        let views = self.views.lock().unwrap();
        let view = views.get(uid).ok_or_else(|| "pod is not running on this node".to_string())?;
        if exec && view.terminal {
            return Err("pod is not running on this node".to_string());
        }
        let name = if container.is_empty() {
            view.containers.keys().next().cloned().unwrap_or_default()
        } else {
            container.to_string()
        };
        let (current, prev) = view
            .containers
            .get(&name)
            .ok_or_else(|| format!("container {name} is not valid for pod"))?;
        let id = if previous { prev } else { current };
        id.clone().ok_or_else(|| {
            if previous {
                format!("previous terminated container \"{name}\" not found")
            } else {
                format!("container \"{name}\" is waiting to start: ContainerCreating")
            }
        })
    }

    fn spawn_stream<F, Fut>(self: &Arc<Self>, link: &Arc<Link>, stream: u32, body: F)
    where
        F: FnOnce(Arc<Self>, Arc<Link>, mpsc::UnboundedReceiver<StreamInput>) -> Fut,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let fut = body(self.clone(), link.clone(), rx);
        let agent = self.clone();
        // Hold the lock while spawning: a stream that ends at once must not
        // remove its entry before it is inserted (it would never go away).
        let mut streams = self.streams.lock().unwrap();
        let task = tokio::spawn(async move {
            fut.await;
            agent.streams.lock().unwrap().remove(&stream);
        });
        streams.insert(stream, (tx, task));
    }
}

#[tokio::test]
async fn external_service_dataplane_keeps_service_links_without_a_proxy() {
    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(
        podcert_e2e::FakeRuntime::default(),
        AgentConfig {
            node_name: "test".into(),
            root_dir: root.path().to_owned(),
            node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: ServiceDataplane::External,
        },
    );
    let (tx, _) = mpsc::channel(1);
    let link = Arc::new(Link::new(tx));
    let service = json!({"metadata": {"name": "web"}, "spec": {"clusterIP": "10.43.0.2"}});
    agent.handle(&link, Message::ServiceUpdate {
        namespace: "test".into(),
        name: "web".into(),
        service: Some(service.clone()),
        endpoints: None,
    }).await;
    assert!(agent.proxy.is_none());
    assert_eq!(agent.namespace_services("test"), vec![service]);
}

#[test]
fn takeover_failure_is_distinct_from_other_node_errors() {
    let wrapped = anyhow::Error::from(ExternalTakeover { message: "bundled Service chain LITEK8S-SERVICES remains".into() }).context("starting the node");
    assert!(is_external_takeover(&wrapped));
    assert!(!is_external_takeover(&anyhow::anyhow!("crun is not installed")));
}

#[cfg(test)]
fn service_link(name: &str, ip: &str) -> protocol::ServiceLink {
    protocol::ServiceLink {
        namespace: "app".into(),
        name: name.into(),
        service: json!({"metadata": {"name": name, "namespace": "app"}, "spec": {"clusterIP": ip, "ports": [{"name": "http", "port": 80, "protocol": "TCP"}]}}),
    }
}

#[cfg(test)]
fn service_welcome(
    service_dataplane: ServiceDataplane,
    service_snapshot: bool,
    loadbalancer_owner: Option<crate::integrations::LoadBalancerOwner>,
) -> Message {
    Message::Welcome {
        node: "test".into(),
        api_host: "10.0.0.1".into(),
        api_port: 6443,
        service_dataplane,
        cluster_dns: false,
        cluster_dns_ip: None,
        obs: None,
        overlay_status: false,
        host_source_ack: false,
        loadbalancer_owner,
        network_policy: false,
        pod_events: false,
        csi_enabled: false,
        csi_empty_repair: false,
        dra_enabled: false,
        dra_driver_reports: false,
        service_snapshot,
        device_plugin_reports: false,
        resource_reports: false,
    }
}

#[tokio::test]
async fn marked_bundled_service_sync_replaces_pod_links_at_sync_done() {
    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(podcert_e2e::FakeRuntime::default(), AgentConfig {
        node_name: "test".into(),
        root_dir: root.path().to_owned(),
        node: json!({"metadata": {"name": "test"}}),
        node_ip: "10.0.0.1".into(),
        devices: Default::default(),
        enable_csi: false,
        enable_dra: false,
        service_dataplane: ServiceDataplane::Builtin,
    });
    let (tx, _rx) = mpsc::channel(4);
    let link = Arc::new(Link::new(tx));
    let update = |name, ip| {
        let service = service_link(name, ip);
        Message::ServiceUpdate {
            namespace: service.namespace, name: service.name, service: Some(service.service), endpoints: None,
        }
    };
    agent.handle(&link, update("old", "10.43.1.2")).await;
    agent.handle(&link, Message::Peers { peers: Vec::new(), relay: false, node_port_ips: Vec::new(), service_sync: true }).await;
    agent.handle(&link, update("new", "10.43.1.3")).await;
    assert_eq!(agent.namespace_services("app"), [service_link("old", "10.43.1.2").service]);
    assert!(!agent.service_links_ready());
    agent.handle(&link, Message::SyncDone).await;
    assert_eq!(agent.namespace_services("app"), [service_link("new", "10.43.1.3").service]);
    assert!(agent.service_links_ready());

    agent.handle(&link, Message::Peers { peers: Vec::new(), relay: false, node_port_ips: Vec::new(), service_sync: true }).await;
    assert!(!agent.service_links_ready());
    agent.handle(&link, Message::SyncDone).await;
    assert!(agent.service_environment("app").unwrap().1.is_empty());
}

#[tokio::test]
async fn legacy_welcome_discards_an_interrupted_marked_service_sync() {
    use crate::integrations::LoadBalancerOwner;

    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(podcert_e2e::FakeRuntime::default(), AgentConfig {
        node_name: "test".into(),
        root_dir: root.path().to_owned(),
        node: json!({"metadata": {"name": "test"}}),
        node_ip: "10.0.0.1".into(),
        devices: Default::default(),
        enable_csi: false,
        enable_dra: false,
        service_dataplane: ServiceDataplane::Builtin,
    });
    let (tx, _rx) = mpsc::channel(4);
    let current = Arc::new(Link::new(tx));
    let welcome = service_welcome(ServiceDataplane::Builtin, false, Some(LoadBalancerOwner::Bundled));
    let marker = Message::Peers { peers: Vec::new(), relay: false, node_port_ips: Vec::new(), service_sync: true };
    let update = |name, ip| {
        let service = service_link(name, ip);
        Message::ServiceUpdate {
            namespace: service.namespace, name: service.name, service: Some(service.service), endpoints: None,
        }
    };
    agent.handle(&current, welcome).await;
    agent.handle(&current, marker.clone()).await;
    agent.handle(&current, update("db", "10.43.1.3")).await;
    agent.handle(&current, update("web", "10.43.1.2")).await;
    agent.handle(&current, Message::SyncDone).await;
    let (_, published) = agent.service_environment("app").unwrap();

    agent.handle(&current, marker).await;
    agent.handle(&current, update("abandoned", "10.43.2.2")).await;
    assert!(agent.service_environment("app").is_none());

    let (tx, _rx) = mpsc::channel(4);
    let legacy = Arc::new(Link::new(tx));
    agent.handle(&legacy, service_welcome(ServiceDataplane::Builtin, false, None)).await;
    assert_eq!(agent.namespace_services("app"), published);
    agent.handle(&legacy, Message::SyncDone).await;
    assert_eq!(agent.service_environment("app").unwrap().1, published);

    agent.handle(&legacy, update("web", "10.43.3.2")).await;
    let merged = [service_link("db", "10.43.1.3").service, service_link("web", "10.43.3.2").service];
    assert_eq!(agent.service_environment("app").unwrap().1, merged);
    assert_eq!(agent.proxy.as_ref().unwrap().namespace_services("app"), merged);
}

#[tokio::test]
async fn reconnect_reaps_missing_pods_only_after_a_complete_inventory() -> Result<()> {
    let root = tempfile::tempdir()?;
    let agent = Agent::new(podcert_e2e::FakeRuntime::default(), AgentConfig {
        node_name: "test".into(),
        root_dir: root.path().to_owned(),
        node: json!({"metadata": {"name": "test"}}),
        node_ip: "10.0.0.1".into(),
        devices: Default::default(),
        enable_csi: false,
        enable_dra: false,
        service_dataplane: ServiceDataplane::External,
    });
    let pod = |uid: &str| Message::PodUpsert { pod: json!({
        "metadata": {"uid": uid, "name": uid, "namespace": "demo"},
        "spec": {"containers": [{"name": "app", "image": "cached:test"}]}
    }) };
    let feed = |messages: Vec<Message>| {
        let agent = agent.clone();
        async move {
            let (client, mut server) = tokio::io::duplex(64 * 1024);
            let welcome = service_welcome(ServiceDataplane::External, false, None);
            write_frame(&mut server, &Frame::Control(welcome)).await?;
            for msg in messages {
                write_frame(&mut server, &Frame::Control(msg)).await?;
            }
            let task = tokio::spawn(async move { agent.session(client).await });
            Ok::<_, anyhow::Error>((server, task))
        }
    };
    let (mut server, session) = feed(vec![pod("gone"), pod("keep"), Message::SyncDone]).await?;
    tokio::time::timeout(Duration::from_secs(3), async {
        while agent.runtime().started.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
    }).await.context("starting both pods")?;
    server.shutdown().await?;
    session.await??;
    let marker = Message::Peers { peers: vec![], relay: false, node_port_ips: vec![], service_sync: true };
    // The hub can request status during a partial snapshot, then disconnect.
    let (mut server, session) = feed(vec![marker.clone(), pod("gone"), Message::Resync]).await?;
    server.shutdown().await?;
    session.await??;
    assert!(agent.link().is_none());
    agent.cleanup_orphans().await;
    assert!(agent.workers.lock().unwrap().values().all(|w| !*w.force_delete.borrow()));
    assert!(agent.runtime().stops.lock().unwrap().is_empty());
    assert_eq!(agent.runtime().containers.lock().unwrap().len(), 2);

    // The interrupted feed's "gone" must not count towards this one.
    let (mut server, session) = feed(vec![marker, Message::Resync, pod("keep"), Message::SyncDone]).await?;
    tokio::time::timeout(Duration::from_secs(3), async {
        while agent.has_worker("gone") {
            tokio::task::yield_now().await;
        }
    }).await.context("reaping the missing pod")?;
    assert!(!*agent.workers.lock().unwrap()["keep"].force_delete.borrow());
    let remaining = agent.runtime().list().await?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].labels[runtime::LABEL_POD_UID], "keep");
    let stops = agent.runtime().stops.lock().unwrap().clone();
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0].1, Duration::from_secs(2), "force delete must use minimum stop grace");
    agent.tell("keep", pod::PodMsg::Delete { force: true });
    server.shutdown().await?;
    session.await??;
    Ok(())
}

#[tokio::test]
async fn reconnect_restarts_with_the_complete_service_list() {
    for snapshots in [true, false] {
        reconnect_with_service_updates(snapshots).await;
    }
}

#[cfg(test)]
async fn reconnect_with_service_updates(snapshots: bool) {
    fn update(link: protocol::ServiceLink) -> Message {
        Message::ServiceUpdate {
            namespace: link.namespace, name: link.name, service: Some(link.service), endpoints: None,
        }
    }

    let (exit_tx, exit_rx) = mpsc::unbounded_channel();
    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(
        podcert_e2e::FakeRuntime::with_exits(exit_rx),
        AgentConfig {
            node_name: "test".into(),
            root_dir: root.path().to_owned(),
            node: json!({"metadata": {"name": "test"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: ServiceDataplane::External,
        },
    );
    let runtime = agent.runtime().clone();
    let (tx, mut rx) = mpsc::channel(32);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let link = Arc::new(Link::new(tx));
    let welcome = service_welcome(ServiceDataplane::External, snapshots, None);
    agent.handle(&link, welcome.clone()).await;
    let initial = vec![service_link("web", "10.43.1.2"), service_link("db", "10.43.1.3")];
    if snapshots {
        agent.handle(&link, Message::ServiceSnapshot { services: initial, more: false }).await;
    } else {
        for service in initial {
            agent.handle(&link, update(service)).await;
        }
    }
    agent.handle(&link, Message::PodUpsert {
        pod: json!({
            "metadata": {"name": "web", "namespace": "app", "uid": "pod-1"},
            "spec": {"restartPolicy": "Always", "containers": [{"name": "app", "image": "cached:test"}]}
        }),
    }).await;
    if !snapshots {
        agent.handle(&link, Message::SyncDone).await;
    }
    let started = |n: usize| {
        let runtime = runtime.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if runtime.started.lock().unwrap().len() >= n {
                        return runtime.started.lock().unwrap().clone();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("container start")
        }
    };
    let first = started(1).await;
    assert!(first[0].1.iter().any(|v| v == "WEB_SERVICE_HOST=10.43.1.2"), "{first:?}");
    assert!(first[0].1.iter().any(|v| v == "DB_SERVICE_HOST=10.43.1.3"), "{first:?}");

    agent.handle(&link, welcome).await;
    assert!(!agent.service_links_ready());
    let held: Vec<_> = agent.namespace_services("app").iter().map(|svc| svc.pointer("/spec/clusterIP").and_then(Value::as_str).unwrap().to_string()).collect();
    assert_eq!(held, vec!["10.43.1.3".to_string(), "10.43.1.2".to_string()]);
    agent.handle(&link, update(service_link("web", "10.43.9.9"))).await;
    assert_eq!(agent.namespace_services("app").len(), 2);
    assert!(agent.namespace_services("app").iter().any(|svc| svc.pointer("/spec/clusterIP") == Some(&json!("10.43.1.2"))));
    runtime.remove(&first[0].0).await.unwrap();
    exit_tx.send(first[0].0.clone()).unwrap();
    for _ in 0..30 {
        tokio::task::yield_now().await;
        assert_eq!(runtime.started.lock().unwrap().len(), 1, "restart ran before the Service snapshot");
    }

    let web = service_link("web", "10.43.2.2");
    let db = service_link("db", "10.43.2.3");
    if snapshots {
        agent.handle(&link, Message::ServiceSnapshot { services: vec![web], more: true }).await;
    } else {
        agent.handle(&link, update(web)).await;
    }
    assert!(!agent.service_links_ready());
    assert_eq!(runtime.started.lock().unwrap().len(), 1, "a partial snapshot published the list");
    if snapshots {
        agent.handle(&link, Message::ServiceSnapshot { services: vec![db], more: false }).await;
    } else {
        agent.handle(&link, update(db)).await;
        agent.handle(&link, Message::SyncDone).await;
    }
    let restarted = started(2).await;
    let env = &restarted[1].1;
    assert!(env.iter().any(|v| v == "WEB_SERVICE_HOST=10.43.2.2"), "{env:?}");
    assert!(env.iter().any(|v| v == "DB_SERVICE_HOST=10.43.2.3"), "{env:?}");
    assert!(!env.iter().any(|v| v.contains("10.43.1.") || v.contains("10.43.9.9")), "{env:?}");
}

async fn report_device_resources(tx: mpsc::Sender<Frame>, mut resources: watch::Receiver<device_plugin::Resources>) {
    loop {
        let report = resources.borrow_and_update().clone();
        if tx.send(Frame::Control(Message::DevicePluginResources { resources: report })).await.is_err() {
            return;
        }
        if resources.changed().await.is_err() {
            return;
        }
    }
}

async fn finish(link: &Link, stream: u32, exit_code: Option<i64>, error: Option<String>) {
    let _ = link.tx.send(Frame::CloseInput { stream }).await;
    let _ = link.send(Message::StreamDone { stream, exit_code, error }).await;
}

#[allow(clippy::too_many_arguments)]
async fn exec_stream<R: PodRuntime>(
    agent: Arc<Agent<R>>,
    link: Arc<Link>,
    stream: u32,
    target: Result<String, String>,
    command: Vec<String>,
    stdin: bool,
    tty: bool,
    input: mpsc::UnboundedReceiver<StreamInput>,
) {
    let id = match target {
        Ok(id) => id,
        Err(e) => return finish(&link, stream, None, Some(e)).await,
    };
    let session = match agent.rt.exec(&id, command, tty, stdin).await {
        Ok(s) => s,
        Err(e) => return finish(&link, stream, None, Some(format!("{e:#}"))).await,
    };
    relay_runtime_stream(&agent, &link, stream, session, input).await;
}

async fn relay_runtime_stream<R: PodRuntime>(
    agent: &Agent<R>,
    link: &Link,
    stream: u32,
    session: runtime::ExecSession,
    mut input: mpsc::UnboundedReceiver<StreamInput>,
) {
    let exec_id = session.id.clone();
    let mut output = session.output;
    let mut stdin_writer = Some(session.input);
    let mut input_open = true;
    let error = loop {
        tokio::select! {
            chunk = output.next() => match chunk {
                Some(Ok((channel, bytes))) => {
                    if link.tx.send(Frame::Data { stream, channel: channel.max(1), bytes }).await.is_err() {
                        return;
                    }
                }
                Some(Err(error)) => break Some(format!("{error:#}")),
                None => break None,
            },
            msg = input.recv(), if input_open => match msg {
                Some(StreamInput::Data(_, bytes)) => {
                    if let Some(w) = stdin_writer.as_mut() {
                        if w.write_all(&bytes).await.is_err() {
                            stdin_writer = None;
                        }
                    }
                }
                Some(StreamInput::Close) => {
                    if let Some(mut w) = stdin_writer.take() {
                        let _ = w.shutdown().await;
                    }
                }
                Some(StreamInput::Resize(w, h)) => {
                    let _ = agent.rt.resize_exec(&exec_id, w, h).await;
                }
                None => input_open = false,
            },
        }
    };
    // Release the terminal before waiting for the exit code or a slow link.
    drop((output, stdin_writer));
    let code = agent.rt.exec_exit_code(&exec_id).await.ok().flatten();
    finish(link, stream, code, error).await;
}

async fn logs_stream<R: PodRuntime>(
    agent: Arc<Agent<R>>,
    link: Arc<Link>,
    stream: u32,
    target: Result<String, String>,
    options: LogOptions,
    limit_bytes: Option<i64>,
) {
    let id = match target {
        Ok(id) => id,
        Err(e) => return finish(&link, stream, None, Some(e)).await,
    };
    let mut logs = agent.rt.logs(&id, options);
    let mut left = limit_bytes.filter(|l| *l > 0).map(|l| l as usize);
    while let Some(chunk) = logs.next().await {
        let Ok((_, mut bytes)) = chunk else { break };
        if let Some(l) = left.as_mut() {
            if bytes.len() >= *l {
                bytes.truncate(*l);
                let _ = link.tx.send(Frame::Data { stream, channel: 1, bytes }).await;
                break;
            }
            *l -= bytes.len();
        }
        if link.tx.send(Frame::Data { stream, channel: 1, bytes }).await.is_err() {
            return;
        }
    }
    finish(&link, stream, None, None).await;
}

async fn check_port_forward_sandbox<R: PodRuntime>(agent: &Agent<R>, uid: &str, sandbox: &str) -> std::io::Result<()> {
    let current = || {
        agent.views.lock().unwrap().get(uid)
            .is_some_and(|view| !view.terminal && view.sandbox.as_deref() == Some(sandbox))
    };
    let unavailable = |message| std::io::Error::new(std::io::ErrorKind::NotConnected, message);
    if !current() {
        return Err(unavailable("pod sandbox is no longer active".to_string()));
    }
    let info = agent.rt.inspect(sandbox).await.map_err(|error| unavailable(format!("cannot verify pod sandbox: {error:#}")))?;
    if !current() || !info.is_some_and(|info| info.state == runtime::RuntimeContainerState::Running) {
        return Err(unavailable("pod sandbox is no longer active".to_string()));
    }
    Ok(())
}

async fn port_forward_stream<R: PodRuntime>(
    agent: Arc<Agent<R>>,
    link: Arc<Link>,
    stream: u32,
    pod_uid: String,
    target: Option<(String, Option<String>)>,
    port: u16,
    input: mpsc::UnboundedReceiver<StreamInput>,
) {
    let Some((sandbox, ip)) = target else {
        return finish(&link, stream, None, Some("pod has no active sandbox".into())).await;
    };
    let check = || check_port_forward_sandbox(&agent, &pod_uid, &sandbox);
    if let Err(error) = check().await {
        return finish(&link, stream, None, Some(error.to_string())).await;
    }
    match agent.rt.forward(&sandbox, port).await {
        Ok(Some(session)) => {
            if let Err(error) = check().await {
                return finish(&link, stream, None, Some(error.to_string())).await;
            }
            return relay_runtime_stream(&agent, &link, stream, session, input).await;
        }
        Ok(None) => {}
        Err(error) => return finish(&link, stream, None, Some(format!("{error:#}"))).await,
    }
    let Some(ip) = ip else {
        return finish(&link, stream, None, Some("pod has no IP address yet".into())).await;
    };
    // A hostNetwork pod's sandbox shares the node's (or Docker VM's) network.
    let ip = if ip == agent.config.node_ip { "127.0.0.1" } else { ip.as_str() };
    // Dial inside the pod's network namespace when the runtime can (that also
    // reaches listeners bound to the pod's loopback), else the pod's address.
    let dial = || async {
        check().await?;
        if let Some(conn) = agent.rt.connect(&sandbox, port).await? {
            return Ok(conn);
        }
        check().await?;
        tokio::net::TcpStream::connect((ip, port)).await
    };
    // A container counts as started before its process listens: retry
    // refused connections briefly instead of failing the client's stream
    // (kubectl ends the whole port-forward on an error). The node's path to
    // a pod address can also be missing (Docker in a VM: Docker Desktop has
    // none, OrbStack's sometimes stays stale for a new address); then, and
    // for a process that only listens on loopback, connect from inside the
    // pod's network namespace instead, as the kubelet does.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let conn = loop {
        let attempt = tokio::time::timeout(Duration::from_secs(1), dial()).await;
        let retry = tokio::time::Instant::now() < deadline;
        match attempt {
            Ok(Ok(c)) => break Some(c),
            Ok(Err(e)) if retry && e.kind() == std::io::ErrorKind::ConnectionRefused => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotConnected => return finish(&link, stream, None, Some(e.to_string())).await,
            _ if !agent.rt.reaches_pods_directly() => break None,
            Ok(Err(e)) => return finish(&link, stream, None, Some(format!("failed to connect to {ip}:{port}: {e}"))).await,
            Err(_) => return finish(&link, stream, None, Some(format!("timed out connecting to {ip}:{port}"))).await,
        }
    };
    if let Err(error) = check().await {
        return finish(&link, stream, None, Some(error.to_string())).await;
    }
    let Some(conn) = conn else {
        let command = vec!["nc".to_string(), "127.0.0.1".to_string(), port.to_string()];
        return exec_stream(agent, link, stream, Ok(sandbox), command, true, false, input).await;
    };
    let _ = conn.set_nodelay(true);
    relay_socket(conn, link.tx.clone(), stream, input).await;
    finish(&link, stream, None, None).await;
}

async fn relay_socket(
    mut conn: tokio::net::TcpStream,
    tx: mpsc::Sender<Frame>,
    stream: u32,
    mut input: mpsc::UnboundedReceiver<StreamInput>,
) {
    // Both directions belong to the stream. Cancelling it drops the socket
    // even when the pod is silent or either write is backpressured.
    let (mut r, mut w) = conn.split();
    let reader = async {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n) = tokio::io::AsyncReadExt::read(&mut r, &mut buf).await {
            if n == 0 || tx.send(Frame::Data { stream, channel: 1, bytes: Bytes::copy_from_slice(&buf[..n]) }).await.is_err() {
                break;
            }
        }
    };
    let writer = async {
        while let Some(msg) = input.recv().await {
            match msg {
                StreamInput::Data(_, bytes) => {
                    if w.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                StreamInput::Close => {
                    // Only half-close: the pod may reply after seeing EOF.
                    let _ = w.shutdown().await;
                }
                StreamInput::Resize(..) => {}
            }
        }
    };
    tokio::select! {
        _ = reader => {}
        _ = writer => {}
    }
}

#[tokio::test]
async fn port_forward_socket_half_close_then_cancel_quiet_reader() {
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, TcpStream};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let conn = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (mut pod, _) = listener.accept().await.unwrap();
    let (tx, mut frames) = mpsc::channel(1);
    let (input, rx) = mpsc::unbounded_channel();
    let relay = tokio::spawn(relay_socket(conn, tx, 7, rx));
    tokio::time::timeout(Duration::from_secs(2), async {
        input.send(StreamInput::Close).unwrap();
        assert_eq!(pod.read(&mut [0]).await.unwrap(), 0);
        pod.write_all(b"x").await.unwrap();
        assert!(matches!(frames.recv().await, Some(Frame::Data { stream: 7, bytes, .. }) if &bytes[..] == b"x"));
        relay.abort();
        assert!(relay.await.unwrap_err().is_cancelled());
        assert!(frames.recv().await.is_none());
    }).await.unwrap();
}

// ---------------------------------------------------------------------------
// Starting agents

/// Describe this machine as a Node object.
/// This machine's IPv4 addresses on every interface but loopback: what the
/// pods of untrusted namespaces, here and on the other nodes, never reach
/// (`crate::kube::netpol`). The public and the VPN addresses are among
/// them, which nobody has to list.
pub fn local_addresses() -> Vec<String> {
    local_ipv4_addresses().into_iter().map(|ip| ip.to_string()).collect()
}

pub(super) fn local_ipv4_addresses() -> std::collections::BTreeSet<std::net::Ipv4Addr> {
    let mut out = std::collections::BTreeSet::new();
    #[cfg(unix)]
    {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills `list` with a linked list that stays
        // valid until freeifaddrs; only AF_INET entries are read, as the
        // sockaddr_in they are.
        unsafe {
            if libc::getifaddrs(&mut list) == 0 {
                let mut cur = list;
                while !cur.is_null() {
                    let addr = (*cur).ifa_addr;
                    if !addr.is_null() && (*addr).sa_family as i32 == libc::AF_INET {
                        let ip = std::net::Ipv4Addr::from(u32::from_be((*(addr as *const libc::sockaddr_in)).sin_addr.s_addr));
                        if !ip.is_loopback() {
                            out.insert(ip);
                        }
                    }
                    cur = (*cur).ifa_next;
                }
                libc::freeifaddrs(list);
            }
        }
    }
    out
}

pub async fn describe_node<R: PodRuntime>(rt: &R, node_name: &str, network: &NodeNetwork) -> Result<Value> {
    let info = rt.machine().await?;
    let reserves = pressure::Reservations::parse(&Default::default())?;
    let mut monitor = pressure::Monitor::new(&info, &default_root_dir(), rt.scheme(), reserves);
    Ok(node_description(info, node_name, network, &monitor.sample()))
}

fn node_description(info: runtime::MachineInfo, node_name: &str, network: &NodeNetwork, report: &pressure::Report) -> Value {
    let runtime::MachineInfo { arch, kernel, os, runtime_version, .. } = info;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let condition = |t: &str, status: &str, reason: &str, message: &str| {
        json!({"type": t, "status": status, "reason": reason, "message": message, "lastHeartbeatTime": now, "lastTransitionTime": now})
    };
    let node_ips = std::iter::once(network.node_ip.clone()).chain(network.node_ip_v6.map(|ip| ip.to_string()));
    let addresses: Vec<_> = node_ips.map(|ip| json!({"type": "InternalIP", "address": ip}))
        .chain([json!({"type": "Hostname", "address": node_name})]).collect();
    let pod_cidrs: Vec<_> = std::iter::once(&network.pod_cidr).chain(network.pod_cidr_v6.as_ref()).collect();
    let mut node = json!({
        "apiVersion": "v1",
        "kind": "Node",
        "metadata": {
            "name": node_name,
            "labels": {
                "kubernetes.io/hostname": node_name,
                "kubernetes.io/os": "linux",
                "kubernetes.io/arch": arch,
                "beta.kubernetes.io/os": "linux",
                "beta.kubernetes.io/arch": arch,
                "node.kubernetes.io/instance-type": "litek8s",
            },
            "annotations": {"node.alpha.kubernetes.io/ttl": "0", crate::kube::netpol::NODE_ADDRESSES: local_addresses().join(",")},
        },
        "spec": {"podCIDR": network.pod_cidr, "podCIDRs": pod_cidrs},
        "status": {
            "capacity": {"pods": "110"},
            "allocatable": {"pods": "110"},
            "conditions": [
                condition("Ready", "True", "KubeletReady", "litek8s node agent is ready"),
            ],
            "addresses": addresses,
            "daemonEndpoints": {"kubeletEndpoint": {"Port": 10250}},
            "nodeInfo": {
                "machineID": "",
                "systemUUID": "",
                "bootID": std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim(),
                "kernelVersion": kernel,
                "osImage": os,
                "containerRuntimeVersion": runtime_version,
                "kubeletVersion": crate::kube::discovery::KUBE_GIT_VERSION,
                "kubeProxyVersion": "",
                "operatingSystem": "linux",
                "architecture": arch,
            },
        },
    });
    let annotation = crate::kube::join::provided_node_ip_annotation(network.provided_node_ip, network.node_ip_v6);
    crate::kube::join::advertise_provided_node_ip(&mut node, annotation.as_deref());
    report.apply(&mut node["status"]);
    node
}

#[tokio::test]
async fn node_hello_advertises_explicit_dual_stack_addresses() -> Result<()> {
    use crate::kube::join::PROVIDED_NODE_IP;

    let runtime = podcert_e2e::FakeRuntime::default();
    let mut network = NodeNetwork {
        pod_cidr: "10.42.1.0/24".into(),
        pod_cidr_v6: Some("fd42:42:42:1::/64".into()),
        cluster_cidr: "10.42.0.0/16".into(),
        cluster_cidr_v6: Some("fd42:42:42::/56".into()),
        service_cidr_v6: Some("fd42:43:43::/112".into()),
        node_ip: "192.0.2.4".into(),
        node_ip_v6: Some("2001:db8::4".parse()?),
        pod_routes_owner: crate::integrations::PodRoutesOwner::Bundled,
        provided_node_ip: Some("192.0.2.4".parse()?),
        wireguard_port: None,
        external_ip: None,
        loadbalancer_ports: true,
    };
    let node = describe_node(&runtime, "worker", &network).await?;
    assert_eq!(node["metadata"]["annotations"][PROVIDED_NODE_IP], "192.0.2.4,2001:db8::4");
    assert_eq!(node["spec"]["podCIDRs"], json!(["10.42.1.0/24", "fd42:42:42:1::/64"]));

    network.provided_node_ip = None;
    let node = describe_node(&runtime, "worker", &network).await?;
    assert_eq!(node["metadata"]["annotations"][PROVIDED_NODE_IP], "2001:db8::4");
    Ok(())
}

/// The address other machines reach this one at (the source address of the
/// default route), or loopback.
pub fn local_ip() -> String {
    // The dev VM pins it (its own address arrives by DHCP after startup).
    if let Ok(ip) = std::env::var("LITEK8S_NODE_IP") {
        if !ip.is_empty() {
            return ip;
        }
    }
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("10.255.255.255:9")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

/// A node name from the hostname, as Kubernetes would derive it.
pub fn default_node_name() -> String {
    let raw = std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();
    let name: String = raw
        .trim()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let name = name.trim_matches('-').to_string();
    if name.is_empty() { "litek8s-node".into() } else { name }
}

pub fn default_root_dir() -> PathBuf {
    crate::config::paths().node_agent_dir
}

/// What a node needs to know about its place in the cluster network.
#[derive(Debug, Clone)]
pub struct NodeNetwork {
    /// This node's block of the cluster CIDR (from joining).
    pub pod_cidr: String,
    pub pod_cidr_v6: Option<String>,
    pub cluster_cidr: String,
    pub cluster_cidr_v6: Option<String>,
    pub service_cidr_v6: Option<String>,
    pub node_ip_v6: Option<std::net::Ipv6Addr>,
    pub pod_routes_owner: crate::integrations::PodRoutesOwner,
    /// The node's address (`InternalIP`, the WireGuard endpoint).
    pub node_ip: String,
    /// The primary node IP, when supplied explicitly by the operator.
    pub provided_node_ip: Option<std::net::IpAddr>,
    /// UDP port of the WireGuard overlay; `None` runs without one.
    pub wireguard_port: Option<u16>,
    /// This node's public address (behind 1:1 NAT, e.g. a cloud VM): the
    /// overlay endpoint other nodes use, and the Node's ExternalIP.
    pub external_ip: Option<String>,
    /// Listen on LoadBalancer Services' own ports (see proxy.rs).
    pub loadbalancer_ports: bool,
}

/// The pod CIDR this node had at its last join (kept in `join.json`).
pub fn saved_network(node_dir: &std::path::Path) -> Option<crate::kube::join::JoinResponse> {
    serde_json::from_slice(&std::fs::read(node_dir.join("join.json")).ok()?).ok()
}

/// Build an agent for this machine on the chosen runtime.
pub async fn node_agent(
    choice: RuntimeChoice,
    node_name: Option<String>,
    root_dir: Option<PathBuf>,
    network: NodeNetwork,
) -> Result<Arc<Agent<NodeRuntime>>> {
    node_agent_with(choice, node_name, root_dir, network, None).await
}

/// [`node_agent`], with this node's own heartbeat grace period.
pub async fn node_agent_with(
    choice: RuntimeChoice,
    node_name: Option<String>,
    root_dir: Option<PathBuf>,
    network: NodeNetwork,
    grace_period: Option<Duration>,
) -> Result<Arc<Agent<NodeRuntime>>> {
    node_agent_with_integrations(choice, node_name, root_dir, network, grace_period, NodeIntegrationOptions::default()).await
}

pub async fn node_agent_with_integrations(
    choice: RuntimeChoice,
    node_name: Option<String>,
    root_dir: Option<PathBuf>,
    network: NodeNetwork,
    grace_period: Option<Duration>,
    mut options: NodeIntegrationOptions,
) -> Result<Arc<Agent<NodeRuntime>>> {
    options.validate(choice)?;
    options.check_node_host(choice)?;
    let root_dir = root_dir.unwrap_or_else(default_root_dir);
    std::fs::create_dir_all(&root_dir).with_context(|| format!("failed to create {}", root_dir.display()))?;
    let use_crun = match choice {
        RuntimeChoice::Crun => {
            crun::available().map_err(|e| anyhow::anyhow!("cannot use the crun runtime: {e}"))?;
            true
        }
        RuntimeChoice::Docker | RuntimeChoice::Cri => false,
        RuntimeChoice::Auto => crun::available().is_ok(),
    };
    let (mut locks, inactive, new_policy) = options.activate(&root_dir, use_crun || choice == RuntimeChoice::Cri)?;
    if !inactive.is_empty() { eprintln!("node-agent: plugin policy: {inactive}"); }
    anyhow::ensure!(!options.enable_microvm || use_crun && network.pod_routes_owner.is_bundled()
            && network.pod_cidr_v6.is_none(),
        "--enable-microvm requires crun with built-in IPv4 Pod routing");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let vm_ownership = if options.enable_microvm || root_dir.join("microvm").try_exists()? {
        let ownership = microvm::host::Ownership::lock(&root_dir)?;
        if !options.enable_microvm {
            anyhow::ensure!(microvm::ipam_owners(&root_dir)?.is_empty() && !microvm::has_shared_vms(&root_dir)?,
                "this node still owns microVM sandboxes; drain them before disabling --enable-microvm");
        }
        Some(ownership)
    } else {
        None
    };
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let vm_assets = if options.enable_microvm {
        Some(microvm::assets::preflight(choice, &options, options.microvm_assets.as_deref(), options.microvm_helper.as_deref()).await?)
    } else {
        None
    };
    anyhow::ensure!(!options.enable_csi || use_crun || choice == RuntimeChoice::Cri, "CSI requires the crun or CRI runtime");
    if !options.service_dataplane.is_builtin() {
        anyhow::ensure!(use_crun || choice == RuntimeChoice::Cri, "external Service forwarding requires the crun or CRI runtime");
    }
    anyhow::ensure!(!options.enable_device_plugins || use_crun || choice == RuntimeChoice::Cri, "device plugins require the crun or CRI runtime");
    if !options.enable_device_plugins {
        device_plugin::verify_disabled(&root_dir)?;
    }
    if !options.enable_csi && root_dir.join("csi-mounts.json").exists() {
        csi::NodeVolumes::verify_disabled(&root_dir)?;
    }
    anyhow::ensure!(!options.enable_dra || use_crun || choice == RuntimeChoice::Cri, "DRA requires the crun or CRI runtime");
    if !options.enable_dra && root_dir.join(dra::JOURNAL).exists() {
        dra::NodeResources::verify_disabled(&root_dir)?;
    }
    let node_name = node_name.unwrap_or_else(default_node_name);
    let node_ip = network.node_ip.clone();
    let dual_stack = network.pod_cidr_v6.is_some();
    anyhow::ensure!(dual_stack == network.node_ip_v6.is_some(), "set --node-ip-v6 exactly when the cluster uses dual stack");
    if let Some(ip) = network.node_ip_v6 {
        anyhow::ensure!(use_crun && options.pod_network == PodNetworkMode::Cni && !options.service_dataplane.is_builtin(),
            "dual stack requires crun, direct CNI and external Service forwarding");
        anyhow::ensure!(node_ip.parse::<std::net::Ipv4Addr>().is_ok() && !ip.is_unspecified() && !ip.is_loopback()
            && !ip.is_unicast_link_local() && !ip.is_multicast() && ip.to_ipv4_mapped().is_none(),
            "the profile requires a primary IPv4 node address and a routable secondary IPv6 node address");
        if options.policy_provider == PolicyProvider::External {
            anyhow::ensure!(std::fs::read_to_string("/proc/sys/net/bridge/bridge-nf-call-ip6tables").is_ok_and(|v| v.trim() == "1"),
                "dual-stack kube-router requires net.bridge.bridge-nf-call-ip6tables=1");
        }
    }
    let profile = options.network_profile();
    let runtime_name = if use_crun { "crun" } else if choice == RuntimeChoice::Cri { "cri" } else { "docker" };
    let families = if dual_stack { "/dual-stack" } else { "" };
    let runtime_profile = format!("{runtime_name}/{profile}{families}");
    let profile_path = root_dir.join("runtime-network-profile");
    match std::fs::read_to_string(&profile_path) {
        Ok(saved) => anyhow::ensure!(saved == runtime_profile, "node data directory uses {saved}; drain and replace the node data directory before changing runtime or networking"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if options.pod_network != PodNetworkMode::Builtin {
                anyhow::ensure!(!root_dir.join("crun/sandboxes").exists() && !root_dir.join("pods").exists(), "node data directory already has Pod state; drain and replace the node data directory before changing runtime or networking");
            }
        }
        Err(e) => return Err(e).context("read node runtime and network profile"),
    }
    // Only crun puts pods on a routed bridge the overlay can carry; Docker
    // pods stay on the node (single-node development, macOS).
    let wireguard = network.wireguard_port.filter(|_| {
        network.pod_routes_owner.is_bundled() && use_crun && options.pod_network == PodNetworkMode::Builtin
    });
    #[cfg(target_os = "linux")]
    if !network.pod_routes_owner.is_bundled() {
        anyhow::ensure!(
            !std::path::Path::new("/sys/class/net").join(overlay::IFACE).exists(),
            "external Pod routes require removing the existing {} interface before starting the agent",
            overlay::IFACE
        );
    }
    let rt = if choice == RuntimeChoice::Cri {
        let endpoint = cri_socket_path(options.cri_endpoint.as_deref().context("CRI endpoint is required")?)?;
        let streaming = options.cri_stream_address.unwrap_or_else(|| std::net::SocketAddr::from(([127, 0, 0, 1], 10010)));
        NodeRuntime::Cri(cri::CriPods::new(endpoint, streaming, &root_dir, node_name.clone(), &network.pod_cidr, node_ip.clone()).await?)
    } else if use_crun {
        let mtu = if wireguard.is_some() { overlay::MTU } else { 1500 };
        let cni = if options.pod_network == PodNetworkMode::Cni {
            let subnet = crun::net::Subnet::parse(&network.pod_cidr)?;
            let cni = cni::Network::load(options.cni_config.as_deref().context("CNI config is required")?, options.cni_bin_dir.as_deref().context("CNI binaries are required")?, subnet,
                network.pod_cidr_v6.as_deref().map(str::parse).transpose()?, node_ip.clone()).await?;
            if options.policy_provider == PolicyProvider::External {
                cni.validate_kube_router()?;
            }
            Some(cni)
        } else {
            None
        };
        let overlay_services = wireguard.is_some() && options.service_dataplane.is_builtin();
        NodeRuntime::Crun(crun::CrunPods::new(&root_dir, &network.pod_cidr, &network.cluster_cidr, mtu, cni, overlay_services).await?)
    } else {
        let docker = runtime::connect_docker()?;
        docker.ping().await.context("failed to ping the Docker daemon")?;
        NodeRuntime::Docker(DockerPods::new(docker))
    };
    let overlay = match wireguard {
        Some(port) => match overlay::Overlay::start(&root_dir, port, &network.pod_cidr, &network.cluster_cidr).await {
            Ok(o) => Some(o),
            Err(e) => {
                eprintln!("node-agent: running without the pod overlay: {e:#}");
                None
            }
        },
        None => None,
    };
    let info = rt.machine().await?;
    let mut monitor = pressure::Monitor::new(&info, &root_dir, rt.scheme(), pressure::Reservations::parse(&options)?);
    monitor.discover_storage(&rt).await;
    let report = monitor.sample();
    let mut node = node_description(info, &node_name, &network, &report);
    node["metadata"]["annotations"]["litek8s.dev/plugin-policy"] = json!(if inactive.is_empty() { "configured" } else { &inactive });
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let rt = match (rt, vm_assets) {
        (NodeRuntime::Crun(crun), Some(assets)) => {
            let allocatable = &node["status"]["allocatable"];
            let cpu_milli = crate::kube::quantity::milli_of(&allocatable["cpu"]).and_then(|value| u64::try_from(value).ok())
                .context("microVM runtime needs allocatable node CPU")?;
            let memory_bytes = crate::kube::quantity::milli_of(&allocatable["memory"]).and_then(|value| u64::try_from(value / 1000).ok())
                .context("microVM runtime needs allocatable node memory")?;
            let ownership = vm_ownership.context("microVM journal lock is unavailable")?;
            let host = microvm::host::Host::open(&root_dir, crun.clone(), assets, ownership, memory_bytes, cpu_milli).await?;
            NodeRuntime::Crun(crun.with_microvm(host).await?)
        }
        (runtime, None) => runtime,
        (_, Some(_)) => bail!("microVM runtime requires crun"),
    };
    if profile != DEFAULT_NETWORK_PROFILE {
        node["metadata"]["annotations"][ANNOTATION_NETWORK_PROFILE] = json!(profile);
    }
    // CDI devices need crun, which applies their edits to the OCI spec.
    let devices = Arc::new(if use_crun {
        let dirs = cdi::spec_dirs();
        let mut devices = cdi::Devices::new(&cdi::Registry::load(&dirs), root_dir.join("cdi-allocations.json"));
        devices.exclude(&options.device_plugin_resources)?;
        for (kind, n) in devices.capacity() {
            eprintln!("node-agent: {n} {kind} device(s) from CDI specs");
            node["status"]["capacity"][&kind] = json!(n.to_string());
            node["status"]["allocatable"][&kind] = json!(n.to_string());
        }
        devices
    } else {
        cdi::Devices::none()
    });
    if let Some(o) = &overlay {
        node["metadata"]["annotations"][overlay::ANNOTATION_PUBLIC_KEY] = json!(o.public_key());
        let host = network.external_ip.as_deref().unwrap_or(&node_ip);
        node["metadata"]["annotations"][overlay::ANNOTATION_ENDPOINT] = json!(format!("{host}:{}", o.port()));
        if o.service_source().is_some() && node_ip.parse().is_ok_and(overlay::usable_node_ip) {
            node["metadata"]["annotations"][overlay::ANNOTATION_HOST_SOURCE] = json!(node_ip);
        }
    }
    if let Some(ip) = &network.external_ip {
        if let Some(addresses) = node.pointer_mut("/status/addresses").and_then(Value::as_array_mut) {
            addresses.insert(1, json!({"type": "ExternalIP", "address": ip}));
        }
    }
    if let Some(grace) = grace_period {
        node["metadata"]["annotations"][ANNOTATION_GRACE_PERIOD] = json!(grace.as_secs().to_string());
    }
    let saved = crate::kube::join::JoinResponse {
        compatibility: crate::compatibility::Reader::local(),
        pod_cidr: network.pod_cidr.clone(),
        pod_cidr_v6: network.pod_cidr_v6.clone(),
        cluster_cidr: network.cluster_cidr.clone(),
        cluster_cidr_v6: network.cluster_cidr_v6.clone(),
        service_cidr: crate::kube::join::SERVICE_CIDR.into(),
        service_cidr_v6: network.service_cidr_v6.clone(),
        servers: Vec::new(),
        network_profile: (profile != DEFAULT_NETWORK_PROFILE).then_some(profile),
        service_dataplane: options.service_dataplane,
        pod_routes_owner: network.pod_routes_owner,
        worker_password_auth: false,
        worker_password_renewal: false,
    };
    let _ = std::fs::write(root_dir.join("join.json"), serde_json::to_vec(&saved)?);
    policy::record_node(&root_dir, new_policy)?;
    if !profile_path.exists() {
        std::fs::write(profile_path, runtime_profile).context("save node runtime and network profile")?;
    }
    eprintln!("node-agent: running pods with {}", node.pointer("/status/nodeInfo/containerRuntimeVersion").and_then(Value::as_str).unwrap_or("?"));
    let device_plugins = if options.enable_device_plugins {
        let dir = options.device_plugin_dir.unwrap_or_else(|| PathBuf::from(device_plugin::SOCKET_DIR));
        let lock = locks.pop().context("device directory lock missing")?;
        Some(device_plugin::Registration::start_locked(dir, &root_dir, devices.clone(), lock).await?)
    } else {
        None
    };
    let agent = Agent::with_overlay(rt, AgentConfig { node_name, root_dir, node, node_ip, devices, enable_csi: options.enable_csi, enable_dra: options.enable_dra, service_dataplane: options.service_dataplane }, overlay, device_plugins);
    let _ = agent.plugin_locks.set(locks);
    let _ = agent.node_servers.set(node_rpc::start(&agent).await?);
    if let Some(proxy) = &agent.proxy {
        proxy.recognize_pod_networks([&network.pod_cidr, &network.cluster_cidr]);
        proxy.publish_lb.store(network.loadbalancer_ports, Ordering::Relaxed);
    }
    if !matches!(&*agent.rt, NodeRuntime::Docker(_)) {
        agent.resources.lock().unwrap().replace(report);
        tokio::spawn(pressure::run(agent.clone(), monitor));
    }
    tokio::spawn(kubelet::serve(agent.clone(), kubelet::PORT));
    Ok(agent)
}

/// Apply peer snapshots in wire order. Coalesce updates while an apply is in
/// flight and let it finish, since dropping its future does not stop kernel
/// writes already dispatched. Only the latest snapshot can become dialable.
async fn apply_overlay_updates(
    apply: impl AsyncFn(&[overlay::NodePeer], bool) -> Result<BTreeMap<String, overlay::HostSourceMapping>>,
    proxy: Option<Arc<proxy::Proxy>>,
    mut updates: watch::Receiver<Option<Arc<OverlayUpdate>>>,
) {
    let mut retry = false;
    loop {
        if retry {
            tokio::select! {
                changed = updates.changed() => if changed.is_err() { return },
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        } else if updates.changed().await.is_err() {
            return;
        }
        let update = updates.borrow_and_update().clone();
        let Some(update) = update else {
            retry = false;
            continue;
        };
        let sources = match apply(&update.peers, update.relay).await {
            Ok(sources) => {
                retry = false;
                sources
            }
            Err(e) => {
                if !retry {
                    eprintln!("node-agent: WireGuard peers not applied: {e:#}");
                }
                retry = true;
                Default::default()
            }
        };
        let report = if update.link.host_source_ack.load(Ordering::Relaxed) {
            let mut superseded = updates.clone();
            tokio::select! {
                permit = update.link.tx.reserve() => permit.ok(),
                _ = superseded.changed() => None,
            }
        } else {
            None
        };
        let current = updates.borrow();
        if !current.as_ref().is_some_and(|latest| Arc::ptr_eq(latest, &update)) {
            retry = false;
            continue;
        }
        if !retry && let Some(proxy) = &proxy {
            proxy.replace_peers(&update.peers, &[], update.link.host_source_session);
        }
        if let Some(report) = report {
            report.send(Frame::Control(Message::HostSourcesApplied { sources }));
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn a_superseded_peer_apply_finishes_before_the_latest_and_cannot_confirm() {
    let (tx, mut reports) = mpsc::channel(4);
    let link = Arc::new(Link {
        tx,
        publish_groups: None,
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
        host_source_session: None,
        host_source_ack: true.into(),
        resource_reports: false.into(),
        csi_empty_repair: false.into(),
        dra_driver_reports: false.into(),
    });
    let update = |session: u64| Arc::new(OverlayUpdate {
        peers: vec![serde_json::from_value(json!({
            "name": "origin", "publicKey": "", "endpoint": "", "podCidr": "10.42.1.0/24",
            "hostSource": "192.0.2.1", "hostSourceSession": session,
        })).unwrap()],
        relay: false,
        link: link.clone(),
    });
    let (updates, receiver) = watch::channel(None);
    let started = tokio::sync::Notify::new();
    let resume = tokio::sync::Notify::new();
    let legacy_applied = tokio::sync::Notify::new();
    let applied = Mutex::new(Vec::new());

    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            apply_overlay_updates(async |peers, _| {
                let origin = &peers[0];
                let mapping = origin.host_source_mapping().unwrap();
                if mapping.session == 1 {
                    started.notify_one();
                    resume.notified().await;
                }
                applied.lock().unwrap().push(mapping.session);
                if mapping.session == 4 {
                    legacy_applied.notify_one();
                }
                Ok(BTreeMap::from([(origin.name.clone(), mapping)]))
            }, Some(Arc::new(proxy::Proxy::default())), receiver),
            async {
                updates.send_replace(Some(update(1)));
                started.notified().await;
                updates.send_replace(Some(update(2)));
                updates.send_replace(Some(update(3)));
                resume.notify_one();
                let Some(Frame::Control(Message::HostSourcesApplied { sources })) = reports.recv().await else {
                    panic!("expected a source confirmation");
                };
                assert_eq!(sources["origin"].session, 3);
                assert_eq!(*applied.lock().unwrap(), [1, 3]);
                link.host_source_ack.store(false, Ordering::Relaxed);
                updates.send_replace(Some(update(4)));
                legacy_applied.notified().await;
                assert!(matches!(reports.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
                drop(updates);
            }
        );
    }).await.unwrap();
}

/// The `Hello` feature of agents that report their overlay peers.
pub(crate) const OVERLAY_STATUS_FEATURE: &str = "overlay-status";
/// The `Hello` feature of agents that set the preshared keys of
/// [`overlay::NodePeer`]s.
pub(crate) const WIREGUARD_PSK_FEATURE: &str = "wireguard-psk";

/// Watch the overlay's peers and report changes to the server (each new
/// connection gets the whole report again, and it is repeated now and then
/// so the server recomputes routes after changes no report shows, such as
/// a relay label).
async fn overlay_loop<R: PodRuntime>(agent: Arc<Agent<R>>) {
    const RESEND: Duration = Duration::from_secs(300);
    let Some(overlay) = agent.overlay.clone() else { return };
    let mut sent: Option<(usize, relay::Reports, tokio::time::Instant)> = None;
    let mut failing = false;
    loop {
        tokio::time::sleep(overlay::TICK).await;
        let reports = match overlay.tick().await {
            Ok(r) => {
                failing = false;
                r
            }
            Err(e) => {
                if !failing {
                    eprintln!("node-agent: cannot read the WireGuard peers: {e:#}");
                }
                failing = true;
                continue;
            }
        };
        if !agent.overlay_reports.load(Ordering::Relaxed) {
            continue;
        }
        let Some(link) = agent.link() else { continue };
        let id = Arc::as_ptr(&link) as usize;
        if sent.as_ref().is_some_and(|(l, r, at)| *l == id && *r == reports && at.elapsed() < RESEND) {
            continue;
        }
        if link.send(Message::OverlayStatus { peers: reports.clone() }).await {
            sent = Some((id, reports, tokio::time::Instant::now()));
        }
    }
}

/// Run an agent inside the API server process, connected by a pipe.
pub async fn run_local<R: PodRuntime>(api: Arc<crate::kube::ApiState>, agent: Arc<Agent<R>>, api_port: u16) {
    loop {
        let (server_end, agent_end) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "host-gateway".into(), api_port, None));
        if let Err(e) = agent.session(agent_end).await {
            eprintln!("node-agent: local session ended: {e:#}");
        }
        server.abort();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Run an agent against a remote API server, reconnecting as needed. With
/// several servers (HA) it moves to another one when the one in use is
/// unreachable or reports it lost the cluster.
pub async fn run_remote<R: PodRuntime>(agent: Arc<Agent<R>>, mut client: crate::kube::join::Client) -> Result<()> {
    let mut backoff = Duration::from_millis(500);
    let mut failures = 0usize;
    loop {
        match client.connect().await {
            Ok(io) => {
                backoff = Duration::from_millis(500);
                failures = 0;
                eprintln!("node-agent: connected to {}", client.server_host());
                if let Some(overlay) = &agent.overlay {
                    overlay.set_server_host(client.server_host()).await;
                }
                let session = agent.session(io);
                tokio::pin!(session);
                let mut probe = tokio::time::interval(Duration::from_secs(2));
                let mut renewal = tokio::time::interval(Duration::from_secs(60));
                renewal.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut unready = 0;
                loop {
                    tokio::select! {
                        r = &mut session => {
                            if let Err(e) = r {
                                eprintln!("node-agent: session ended: {e:#}");
                            }
                            break;
                        }
                        _ = renewal.tick(), if client.worker_password_renewal() => {
                            match client.renew_worker_password_if_due().await {
                                Ok(true) => {
                                    eprintln!("node-agent: renewed its worker credential; reconnecting");
                                    break;
                                }
                                Ok(false) => {}
                                Err(error) => eprintln!("node-agent: unable to renew worker credential: {error:#}"),
                            }
                        }
                        _ = probe.tick(), if client.server_count() > 1 => {
                            unready = if client.ready().await { 0 } else { unready + 1 };
                            if unready >= 3 {
                                eprintln!("node-agent: {} is not ready (cut off from the other servers?); switching", client.server_host());
                                client.next_server();
                                break;
                            }
                        }
                    }
                }
                continue;
            }
            Err(e) => {
                eprintln!("node-agent: failed to connect to {}: {e:#}", client.server_host());
                failures += 1;
                client.next_server();
            }
        }
        // Back off once every known server has been tried.
        if failures % client.server_count().max(1) == 0 {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(15));
        }
    }
}
