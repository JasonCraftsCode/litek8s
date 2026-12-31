//! CRI v1 runtime with containerd-owned Pod sandboxes and CNI.

mod exits;
mod logs;
mod streaming;
mod volumes;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures_util::stream::{self, BoxStream, StreamExt};
use hyper::body::Bytes;
use prost::Message;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::crun::{image, net::Subnet, sys};
use super::runtime::{
    self, ByteStream, ContainerInfo, ContainerSpec, ExecSession, LABEL_ATTEMPT, LABEL_CONTAINER,
    LABEL_HASH, LABEL_NODE, LABEL_POD_NAME, LABEL_POD_NAMESPACE, LABEL_POD_UID, LABEL_ROLE,
    LABEL_SERVICE_ENV_HASH, LABEL_VOLUME_SOURCES_HASH, LogOptions, MachineInfo, MountSource,
    MountSpec, PodRuntime, Propagation, RuntimeContainer, RuntimeContainerState, SandboxInfo, SandboxSpec,
};
use crate::kube::grpc::{GrpcClient, GrpcStatus};

#[allow(dead_code)]
// The generated names and comments come from Kubernetes' versioned CRI
// schema. Keep its prose and enum spellings intact.
#[allow(
    clippy::doc_lazy_continuation,
    clippy::doc_overindented_list_items,
    clippy::enum_variant_names
)]
pub(super) mod api {
    include!(concat!(env!("OUT_DIR"), "/runtime.v1.rs"));
}

const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const EXEC_SYNC_CLEANUP_TIMEOUT: Duration = Duration::from_secs(120);
const START_TIMEOUT: Duration = Duration::from_secs(60);
const PULL_TIMEOUT: Duration = Duration::from_secs(180);
const OWNER: &str = "litek8s.cri.owner";
const LOG_PATH: &str = "litek8s.cri.log-path";

fn block_device(device: &runtime::BlockDeviceSpec) -> Result<api::Device> {
    Ok(api::Device {
        host_path: device
            .source
            .to_str()
            .context("CSI block path must be UTF-8")?
            .into(),
        container_path: device.target.clone(),
        permissions: device.permissions().into(),
    })
}

fn container_devices(spec: &ContainerSpec) -> Result<Vec<api::Device>> {
    // The kubelet passes plugin mappings first, then appends volumeDevices.
    spec.devices
        .iter()
        .map(|device| Ok(api::Device {
            container_path: device.container_path.clone(),
            host_path: device.host_path.clone(),
            permissions: device.permissions.clone(),
        }))
        .chain(spec.block_devices.iter().map(block_device))
        .collect()
}

#[derive(Clone)]
pub struct CriPods {
    inner: Arc<Inner>,
}

struct Inner {
    client: GrpcClient,
    root: PathBuf,
    log_archive: PathBuf,
    node: String,
    owner: String,
    subnet: Subnet,
    node_ip: String,
    cgroup_parent: &'static str,
    version: String,
    streams: streaming::Streams,
    known: Mutex<HashMap<String, KnownContainer>>,
    reconcile_exits: tokio::sync::Notify,
}

struct KnownContainer {
    labels: HashMap<String, String>,
    awaiting_exit: bool,
    // Allocated on the first log follow. Closing the sender wakes all
    // current readers, including ones that are still draining the file.
    log_exit: Option<tokio::sync::watch::Sender<()>>,
}

impl KnownContainer {
    fn confirm_exit(&mut self) -> bool {
        self.log_exit = None;
        std::mem::take(&mut self.awaiting_exit)
    }
}

fn selinux_options(labels: &super::selinux::Labels) -> api::SeLinuxOption {
    // Keep the MLS range (including its colon and commas) intact.
    let mut parts = labels.process.splitn(4, ':');
    api::SeLinuxOption {
        user: parts.next().unwrap_or_default().into(),
        role: parts.next().unwrap_or_default().into(),
        r#type: parts.next().unwrap_or_default().into(),
        level: parts.next().unwrap_or_default().into(),
    }
}

fn require_selinux(info: &HashMap<String, String>) -> Result<()> {
    let config: Value = serde_json::from_str(info.get("config").context("containerd did not report its SELinux configuration")?)?;
    ensure!(config["enableSelinux"] == true, "containerd requires enable_selinux=true on this node");
    Ok(())
}

impl CriPods {
    async fn check_selinux(&self) -> Result<()> {
        let status: api::StatusResponse = self.runtime("Status", api::StatusRequest { verbose: true }, RPC_TIMEOUT).await?;
        require_selinux(&status.info)
    }

    pub async fn new(
        endpoint: PathBuf,
        stream_address: std::net::SocketAddr,
        root: &Path,
        node: String,
        pod_cidr: &str,
        node_ip: String,
    ) -> Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};

        ensure!(
            cfg!(target_os = "linux") && unsafe { libc::geteuid() } == 0,
            "CRI requires privileged Linux"
        );
        ensure!(
            Path::new("/sys/fs/cgroup/cgroup.controllers").is_file(),
            "CRI requires cgroup v2"
        );
        ensure!(
            std::fs::metadata(&endpoint)
                .with_context(|| format!("open CRI socket {}", endpoint.display()))?
                .file_type()
                .is_socket(),
            "CRI endpoint is not a Unix socket"
        );
        let client = GrpcClient::unix(endpoint);
        let version: api::VersionResponse = runtime_rpc(
            &client,
            "Version",
            api::VersionRequest {
                version: "0.1.0".into(),
            },
            RPC_TIMEOUT,
        )
        .await?;
        ensure!(
            version.runtime_api_version == "v1",
            "CRI endpoint must support runtime API v1"
        );
        ensure!(
            version.runtime_name == "containerd"
                && version
                    .runtime_version
                    .trim_start_matches('v')
                    .starts_with("2."),
            "CRI currently requires containerd 2.x"
        );
        let config: api::RuntimeConfigResponse = runtime_rpc(
            &client,
            "RuntimeConfig",
            api::RuntimeConfigRequest {},
            RPC_TIMEOUT,
        )
        .await?;
        let driver = config
            .linux
            .context("CRI did not report a Linux cgroup driver")?
            .cgroup_driver;
        let cgroup_parent = match api::CgroupDriver::try_from(driver)? {
            api::CgroupDriver::Systemd => "/litek8s.slice",
            api::CgroupDriver::Cgroupfs => "/litek8s-cri",
        };
        let log_archive = root.join("logs");
        let root = root.join("cri");
        for name in ["sandboxes", "volumes", "logs"] {
            std::fs::create_dir_all(root.join(name))?;
        }
        let root = root.canonicalize()?;
        let owner_path = root.join("owner");
        let owner = match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&owner_path)
        {
            Ok(mut file) => {
                let owner = image::random_hex(16);
                file.write_all(owner.as_bytes())?;
                file.sync_all()?;
                owner
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                std::fs::read_to_string(owner_path)?
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            owner.len() == 32 && owner.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid CRI node identity file"
        );
        let pods = Self {
            inner: Arc::new(Inner {
                client,
                root,
                log_archive,
                node,
                owner,
                subnet: Subnet::parse(pod_cidr)?,
                node_ip,
                cgroup_parent,
                version: version.runtime_version,
                streams: streaming::Streams::new(stream_address),
                known: Default::default(),
                reconcile_exits: Default::default(),
            }),
        };
        pods.runtime_health().await?;
        Ok(pods)
    }

    async fn runtime<Req: Message, Resp: Message + Default>(
        &self,
        method: &str,
        request: Req,
        timeout: Duration,
    ) -> Result<Resp> {
        runtime_rpc(&self.inner.client, method, request, timeout).await
    }

    async fn image<Req: Message, Resp: Message + Default>(
        &self,
        method: &str,
        request: Req,
        timeout: Duration,
    ) -> Result<Resp> {
        rpc(&self.inner.client, "ImageService", method, request, timeout).await
    }

    /// Containerd may keep writable layers and images on separate filesystems.
    pub(super) async fn storage_paths(&self) -> Result<Vec<PathBuf>> {
        let info: api::ImageFsInfoResponse = self.image("ImageFsInfo", api::ImageFsInfoRequest {}, RPC_TIMEOUT).await?;
        ensure!(!info.image_filesystems.is_empty(), "CRI omitted image filesystems");
        info.image_filesystems.into_iter().chain(info.container_filesystems).map(|usage| {
            let path = PathBuf::from(usage.fs_id.context("CRI omitted filesystem ID")?.mountpoint);
            ensure!(path.is_absolute(), "CRI filesystem mountpoint must be absolute");
            Ok(path)
        }).collect()
    }

    fn selector(&self) -> HashMap<String, String> {
        HashMap::from([
            (LABEL_NODE.into(), self.inner.node.clone()),
            (OWNER.into(), self.inner.owner.clone()),
        ])
    }

    fn workload_labels(&self, spec: &HashMap<String, String>) -> HashMap<String, String> {
        let mut labels = spec.clone();
        labels.extend(self.selector());
        // CRI clients such as crictl use Kubernetes identity labels. Keep
        // the agent's ownership and recovery selectors private and unchanged.
        for (key, standard) in [
            (LABEL_POD_UID, "io.kubernetes.pod.uid"),
            (LABEL_POD_NAME, "io.kubernetes.pod.name"),
            (LABEL_POD_NAMESPACE, "io.kubernetes.pod.namespace"),
            (LABEL_CONTAINER, "io.kubernetes.container.name"),
        ] {
            if let Some(value) = spec.get(key) {
                labels.insert(standard.into(), value.clone());
            }
        }
        labels
    }

    fn owns(&self, labels: &HashMap<String, String>) -> bool {
        labels.get(OWNER) == Some(&self.inner.owner)
            && labels.get(LABEL_NODE) == Some(&self.inner.node)
            && labels.contains_key(LABEL_POD_UID)
    }

    async fn sandboxes(
        &self,
        label_selector: HashMap<String, String>,
    ) -> Result<Vec<api::PodSandbox>> {
        let response: api::ListPodSandboxResponse = self
            .runtime(
                "ListPodSandbox",
                api::ListPodSandboxRequest {
                    filter: Some(api::PodSandboxFilter {
                        label_selector,
                        ..Default::default()
                    }),
                },
                RPC_TIMEOUT,
            )
            .await?;
        Ok(response
            .items
            .into_iter()
            .filter(|item| self.owns(&item.labels))
            .collect())
    }

    async fn containers(&self, filter: api::ContainerFilter) -> Result<Vec<api::Container>> {
        let response: api::ListContainersResponse = self
            .runtime(
                "ListContainers",
                api::ListContainersRequest {
                    filter: Some(filter),
                },
                RPC_TIMEOUT,
            )
            .await?;
        Ok(response
            .containers
            .into_iter()
            .filter(|item| self.owns(&item.labels))
            .collect())
    }

    async fn sandbox_status(&self, id: &str) -> Result<Option<api::PodSandboxStatus>> {
        let response: Option<api::PodSandboxStatusResponse> = not_found(
            self.runtime(
                "PodSandboxStatus",
                api::PodSandboxStatusRequest {
                    pod_sandbox_id: id.into(),
                    verbose: false,
                },
                RPC_TIMEOUT,
            )
            .await,
        )?;
        Ok(response
            .map(|response| response.status.context("CRI PodSandboxStatus returned no status"))
            .transpose()?
            .filter(|status| self.owns(&status.labels)))
    }

    async fn container_status(&self, id: &str) -> Result<Option<api::ContainerStatus>> {
        let response: Option<api::ContainerStatusResponse> = not_found(
            self.runtime(
                "ContainerStatus",
                api::ContainerStatusRequest {
                    container_id: id.into(),
                    verbose: false,
                },
                RPC_TIMEOUT,
            )
            .await,
        )?;
        let status = response
            .map(|response| response.status.context("CRI omitted container status"))
            .transpose()?;
        Ok(status.filter(|status| self.owns(&status.labels)))
    }

    fn remember(&self, item: RuntimeContainer) {
        remember_container(&mut self.inner.known.lock().unwrap(), item);
        self.inner.reconcile_exits.notify_one();
    }

    fn volume_dir(&self, name: &str) -> Result<PathBuf> {
        Ok(self.inner.root.join("volumes").join(component(name)?))
    }

    fn sandbox_dir(&self, uid: &str) -> Result<PathBuf> {
        Ok(self.inner.root.join("sandboxes").join(component(uid)?))
    }

    async fn remove_workload(&self, id: &str, status: Option<api::ContainerStatus>) -> Result<()> {
        let _: api::RemoveContainerResponse = self
            .runtime(
                "RemoveContainer",
                api::RemoveContainerRequest {
                    container_id: id.into(),
                },
                START_TIMEOUT,
            )
            .await?;
        if let Some(status) = status
            && let Some(log) = status.labels.get(LOG_PATH)
            && Path::new(log).starts_with(self.inner.root.join("logs"))
            && Path::new(log).is_file()
            && self.last_log_owner(id, log).await
        {
            let path = PathBuf::from(log);
            if let Err(error) = crate::obs::logs::archive(
                &self.inner.log_archive,
                &status.labels,
                std::slice::from_ref(&path),
            ) {
                eprintln!("node-agent: archiving CRI log for {id}: {error:#}");
            }
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }

    fn start_marker(&self, uid: &str, id: &str) -> Result<PathBuf> {
        let key = hex::encode(Sha256::digest(id.as_bytes()));
        Ok(self.sandbox_dir(uid)?.join(format!("start-{key}")))
    }

    fn unstarted_service_env_hash<'a>(&self, id: &str, status: &'a api::ContainerStatus) -> Option<&'a str> {
        if container_state(status.state) != RuntimeContainerState::Created || status.started_at != 0 {
            return None;
        }
        let hash = status.labels.get(LABEL_SERVICE_ENV_HASH)?;
        let path = self.start_marker(status.labels.get(LABEL_POD_UID)?, id).ok()?;
        let missing = matches!(path.symlink_metadata(), Err(error) if error.kind() == std::io::ErrorKind::NotFound);
        (missing && path.parent().is_some_and(Path::is_dir)).then_some(hash.as_str())
    }

    fn sandbox_ip_status(&self, status: &api::PodSandboxStatus) -> Result<Option<String>> {
        if status
            .linux
            .as_ref()
            .and_then(|l| l.namespaces.as_ref())
            .and_then(|n| n.options.as_ref())
            .is_some_and(|o| o.network() == api::NamespaceMode::Node)
        {
            return Ok(None);
        }
        let Some(network) = &status.network else {
            return Ok(None);
        };
        if network.ip.is_empty() {
            return Ok(None);
        }
        let address = network
            .ip
            .parse::<std::net::Ipv4Addr>()
            .context("CRI sandbox has a non-IPv4 Pod IP")?;
        ensure!(
            self.inner.subnet.contains(address),
            "CRI assigned Pod IP {address} outside the node Pod CIDR"
        );
        ensure!(
            network.additional_ips.is_empty(),
            "dual stack is unsupported by the CRI network profile"
        );
        Ok(Some(network.ip.clone()))
    }

    async fn image_status(&self, image: &str) -> Result<Option<api::Image>> {
        let response: api::ImageStatusResponse = self
            .image(
                "ImageStatus",
                api::ImageStatusRequest {
                    image: Some(image_spec(image)),
                    verbose: false,
                },
                RPC_TIMEOUT,
            )
            .await?;
        Ok(response.image)
    }

    async fn load_sandbox_config(
        &self,
        sandbox: &str,
    ) -> Result<(api::PodSandboxConfig, api::PodSandboxStatus)> {
        let status = self
            .sandbox_status(sandbox)
            .await?
            .context("CRI sandbox does not exist")?;
        ensure!(
            status.state() == api::PodSandboxState::SandboxReady,
            "CRI sandbox is not ready"
        );
        let uid = status
            .labels
            .get(LABEL_POD_UID)
            .context("CRI sandbox has no pod UID")?;
        let config = std::fs::read(self.sandbox_dir(uid)?.join("config.pb"))
            .context("read saved CRI sandbox config")?;
        Ok((api::PodSandboxConfig::decode(config.as_slice())?, status))
    }

    async fn stop_sandbox(&self, id: &str) -> Result<()> {
        let _: api::StopPodSandboxResponse = self
            .runtime(
                "StopPodSandbox",
                api::StopPodSandboxRequest {
                    pod_sandbox_id: id.into(),
                },
                START_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    async fn remove_sandbox(&self, id: &str) -> Result<()> {
        // RemovePodSandbox also removes containers retained for logs.
        // Terminal retirement only calls StopPodSandbox.
        self.stop_sandbox(id).await?;
        let _: api::RemovePodSandboxResponse = self
            .runtime(
                "RemovePodSandbox",
                api::RemovePodSandboxRequest {
                    pod_sandbox_id: id.into(),
                },
                START_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    fn mount(&self, mount: &MountSpec) -> Result<api::Mount> {
        let host_path = match &mount.source {
            MountSource::Bind(path)
            | MountSource::Nfs { path, noexec: false }
            | MountSource::ExistingBind(path)
            | MountSource::HostPath {
                path,
                subpath: None,
                ..
            } => {
                ensure!(
                    Path::new(path).is_absolute(),
                    "CRI mounts need an absolute host path"
                );
                if matches!(&mount.source, MountSource::ExistingBind(_)) {
                    std::fs::metadata(path)
                        .with_context(|| format!("missing CRI bind source {path}"))?;
                }
                path.clone()
            }
            MountSource::HostPath {
                subpath: Some(_), ..
            } => bail!(runtime::DAEMON_HOST_SUBPATH_LIMIT),
            MountSource::LocalMedia { .. } => bail!("local media require crun"),
            MountSource::Nfs { noexec: true, .. } => bail!("CRI cannot request a noexec bind"),
            MountSource::Image { .. } => bail!("image volumes require the crun runtime"),
            MountSource::GuestMemory { .. } => bail!("guest memory volumes require the microVM runtime"),
            MountSource::Volume { name, subpath } => {
                let path = self.volume_dir(name)?;
                let root = volumes::open_root(&path)?;
                let path = if let Some(subpath) = subpath {
                    // The container's validated volume can differ from the
                    // PVC backing mounted by earlier attempts in this sandbox.
                    volumes::prepare_subpath(&root, Path::new(subpath))?;
                    path.join(subpath)
                } else {
                    path
                };
                path.to_string_lossy().into_owned()
            }
            MountSource::Tmpfs => {
                bail!("inline CRI tmpfs mounts are unsupported; use memory-backed emptyDir")
            }
        };
        let propagation = match mount.propagation {
            Propagation::Private => api::MountPropagation::PropagationPrivate,
            Propagation::HostToContainer => api::MountPropagation::PropagationHostToContainer,
            Propagation::Bidirectional => api::MountPropagation::PropagationBidirectional,
        };
        Ok(api::Mount {
            container_path: mount.target.clone(),
            host_path,
            readonly: mount.read_only,
            propagation: propagation as i32,
            ..Default::default()
        })
    }

    fn known_role(&self, id: &str) -> Option<bool> {
        self.inner.known.lock().unwrap().get(id).map(|item| {
            item.labels
                .get(LABEL_ROLE)
                .is_some_and(|role| role == "sandbox")
        })
    }

    async fn owned_sandbox(&self, id: &str) -> Result<Option<bool>> {
        if let Some(sandbox) = self.known_role(id) {
            return Ok(Some(sandbox));
        }
        if self.container_status(id).await?.is_some() {
            return Ok(Some(false));
        }
        Ok(self.sandbox_status(id).await?.map(|_| true))
    }

    async fn exec_sync(&self, request: api::ExecSyncRequest, deadline: Duration) -> Result<bool> {
        let result: Result<api::ExecSyncResponse> = self.runtime("ExecSync", request, deadline).await;
        match result {
            Ok(response) => Ok(response.exit_code == 0),
            // The CRI client treats DEADLINE_EXCEEDED from the runtime as a command timeout.
            Err(error) if error.downcast_ref::<GrpcStatus>().is_some_and(|status| status.code == 4) => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

async fn runtime_rpc<Req: Message, Resp: Message + Default>(
    client: &GrpcClient,
    method: &str,
    request: Req,
    timeout: Duration,
) -> Result<Resp> {
    rpc(client, "RuntimeService", method, request, timeout).await
}

async fn rpc<Req: Message, Resp: Message + Default>(
    client: &GrpcClient,
    service: &str,
    method: &str,
    request: Req,
    timeout: Duration,
) -> Result<Resp> {
    let payload = client
        .unary(
            &format!("/runtime.v1.{service}/{method}"),
            request.encode_to_vec(),
            timeout,
        )
        .await
        .with_context(|| format!("CRI {method}"))?;
    Resp::decode(payload).with_context(|| format!("decode CRI {method} response"))
}

fn not_found<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e)
            if e.downcast_ref::<GrpcStatus>()
                .is_some_and(|status| status.code == 5) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn image_spec(image: &str) -> api::ImageSpec {
    api::ImageSpec {
        image: image.into(),
        user_specified_image: image.into(),
        ..Default::default()
    }
}

fn component(name: &str) -> Result<&str> {
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !matches!(name, "." | ".."),
        "invalid CRI state path component"
    );
    Ok(name)
}

fn timestamp(nanos: i64) -> Option<String> {
    (nanos > 0).then(|| {
        chrono::DateTime::from_timestamp_nanos(nanos)
            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
    })
}

fn namespace_options(spec: &SandboxSpec) -> api::NamespaceOption {
    use api::NamespaceMode::{Container, Node, Pod};
    api::NamespaceOption {
        network: if spec.host_network { Node } else { Pod } as i32,
        ipc: if spec.host_ipc { Node } else { Pod } as i32,
        pid: if spec.host_pid {
            Node
        } else if spec.share_process_namespace {
            Pod
        } else {
            Container
        } as i32,
        ..Default::default()
    }
}

fn profile(
    kind: api::security_profile::ProfileType,
    localhost_ref: String,
) -> api::SecurityProfile {
    api::SecurityProfile {
        profile_type: kind as i32,
        localhost_ref,
    }
}

impl PodRuntime for CriPods {
    fn runtime_handlers(&self) -> runtime::RuntimeHandlers {
        runtime::RuntimeHandlers::External
    }

    fn scheme(&self) -> &'static str {
        "containerd"
    }

    async fn machine(&self) -> Result<MachineInfo> {
        Ok(runtime::linux_machine_info(format!(
            "containerd://{}",
            self.inner.version
        )))
    }

    fn reports_runtime_health(&self) -> bool {
        true
    }

    async fn runtime_health(&self) -> Result<()> {
        let response: api::StatusResponse = self
            .runtime("Status", api::StatusRequest { verbose: false }, RPC_TIMEOUT)
            .await?;
        let status = response
            .status
            .context("CRI did not report runtime conditions")?;
        for required in ["RuntimeReady", "NetworkReady"] {
            ensure!(
                status
                    .conditions
                    .iter()
                    .any(|condition| condition.r#type == required && condition.status),
                "CRI {required} is false"
            );
        }
        Ok(())
    }

    fn validate_pod(&self, pod: &Value) -> Result<()> {
        ensure!(
            pod.pointer("/spec/hostUsers").and_then(Value::as_bool) != Some(false),
            "CRI user namespace mappings are unsupported"
        );
        let untrusted = pod
            .pointer("/metadata/annotations")
            .and_then(|a| a.get(crate::kube::podsecurity::ISOLATION))
            .and_then(Value::as_str);
        ensure!(
            untrusted != Some(crate::kube::podsecurity::UNTRUSTED),
            "CRI cannot enforce litek8s' untrusted namespace seccomp profile"
        );
        super::selinux::validate(pod, true)?;
        let mut contexts = vec![pod.pointer("/spec/securityContext").unwrap_or(&Value::Null)];
        for field in ["containers", "initContainers", "ephemeralContainers"] {
            if let Some(containers) = pod["spec"][field].as_array() {
                for container in containers {
                    contexts.push(&container["securityContext"]);
                    ensure!(
                        container.get("targetContainerName").is_none(),
                        "CRI ephemeral containers with a target PID namespace are unsupported"
                    );
                }
            }
        }
        for security in contexts {
            ensure!(
                security
                    .get("procMount")
                    .and_then(Value::as_str)
                    .is_none_or(|mode| mode == "Default"),
                "CRI custom procMount is unsupported"
            );
            ensure!(
                security
                    .pointer("/seccompProfile/type")
                    .and_then(Value::as_str)
                    != Some("Localhost"),
                "CRI Localhost seccomp profiles are unsupported"
            );
            ensure!(
                security
                    .get("supplementalGroupsPolicy")
                    .and_then(Value::as_str)
                    != Some("Strict"),
                "CRI Strict supplementalGroupsPolicy is unsupported"
            );
            ensure!(
                security.get("windowsOptions").is_none(),
                "Windows Pods are unsupported"
            );
        }
        if let Some(annotations) = pod
            .pointer("/metadata/annotations")
            .and_then(Value::as_object)
        {
            ensure!(
                !annotations.contains_key(crate::kube::podsecurity::PIDS_LIMIT),
                "CRI does not enforce litek8s' PIDs limit annotation"
            );
            ensure!(
                !annotations
                    .keys()
                    .any(|key| key.starts_with("container.apparmor.security.beta.kubernetes.io/")),
                "CRI requires the securityContext.appArmorProfile field"
            );
        }
        Ok(())
    }

    async fn has_image(&self, image: &str) -> Result<bool> {
        Ok(self.image_status(image).await?.is_some())
    }

    async fn pull_image(
        &self,
        image: &str,
        always: bool,
        auth: Option<(String, String)>,
    ) -> Result<()> {
        if !always && self.has_image(image).await? {
            return Ok(());
        }
        let has_auth = auth.is_some();
        let response: Result<api::PullImageResponse> = self
            .image(
                "PullImage",
                api::PullImageRequest {
                    image: Some(image_spec(image)),
                    auth: auth.map(|(username, password)| api::AuthConfig {
                        username,
                        password,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                PULL_TIMEOUT,
            )
            .await;
        // Runtime errors may include URLs or registry-supplied messages that
        // need not be safe to report through Pod status or Events.
        if has_auth && response.is_err() {
            bail!("authenticated CRI image pull failed");
        }
        response.map(|_| ())
    }

    async fn ensure_volume(&self, name: &str, labels: HashMap<String, String>) -> Result<bool> {
        let dir = self.volume_dir(name)?;
        let fresh = match std::fs::create_dir(&dir) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => false,
            Err(e) => return Err(e.into()),
        };
        let metadata = self
            .inner
            .root
            .join("volumes")
            .join(format!("{name}.labels"));
        if !fresh && let Some(uid) = labels.get(LABEL_POD_UID) {
            let previous: HashMap<String, String> = serde_json::from_slice(&std::fs::read(&metadata)?)?;
            ensure!(dir.symlink_metadata()?.is_dir() && previous.get(LABEL_POD_UID) == Some(uid),
                "cannot verify ownership of CRI scratch volume");
            if labels.contains_key(runtime::LABEL_EMPTY_DIR_PUBLISH) && !previous.contains_key(runtime::LABEL_EMPTY_DIR_PUBLISH) {
                write_atomic(&metadata, &serde_json::to_vec(&labels)?)?;
            }
        }
        if fresh || !metadata.exists() {
            write_atomic(&metadata, &serde_json::to_vec(&labels)?)?;
        }
        runtime::prepare_native_volume(&dir, &labels)?;
        Ok(fresh)
    }

    async fn remove_volume(&self, name: &str) -> Result<()> {
        let dir = self.volume_dir(name)?;
        #[cfg(target_os = "linux")]
        runtime::unpublish_empty_dir(&dir, name)?;
        if sys::is_mount_point(&dir) {
            sys::unmount(&dir);
        }
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        let _ = std::fs::remove_file(
            self.inner
                .root
                .join("volumes")
                .join(format!("{name}.labels")),
        );
        Ok(())
    }

    async fn list_volumes(&self, label: &str) -> Result<Vec<String>> {
        let (key, value) = label
            .split_once('=')
            .map_or((label, None), |(k, v)| (k, Some(v)));
        let mut names = Vec::new();
        for entry in std::fs::read_dir(self.inner.root.join("volumes"))?.flatten() {
            let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix(".labels"))
                .map(str::to_owned)
            else {
                continue;
            };
            let labels: HashMap<String, String> = match std::fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            {
                Some(labels) => labels,
                None => continue,
            };
            if labels
                .get(key)
                .is_some_and(|actual| value.is_none_or(|v| v == actual))
                && self.volume_dir(&name)?.is_dir()
            {
                names.push(name);
            }
        }
        Ok(names)
    }

    async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        if spec.selinux.is_some() {
            self.check_selinux().await?;
        }
        let labels = self.workload_labels(&spec.labels);
        let uid = labels
            .get(LABEL_POD_UID)
            .context("CRI sandbox requires a Pod UID")?
            .clone();
        let dir = self.sandbox_dir(&uid)?;
        std::fs::create_dir_all(&dir)?;
        let config_path = dir.join("config.pb");
        let mut selector = self.selector();
        selector.insert(LABEL_POD_UID.into(), uid.clone());
        let mut attempt = 0;
        for existing in self.sandboxes(selector).await? {
            attempt = attempt.max(
                existing
                    .metadata
                    .as_ref()
                    .map_or(0, |metadata| metadata.attempt.saturating_add(1)),
            );
            if existing.state() == api::PodSandboxState::SandboxReady && config_path.exists() {
                let ip = self.sandbox_ip(&existing.id).await?;
                if spec.host_network || ip.is_some() {
                    self.remember(RuntimeContainer {
                        id: existing.id.clone(),
                        labels: existing.labels,
                        state: RuntimeContainerState::Running,
                    });
                    return Ok(SandboxInfo {
                        id: existing.id,
                        ip,
                        ip_v6: None,
                    });
                }
            }
            // RemovePodSandbox cascades to workloads. Keep a stopped
            // sandbox while its exited attempts still serve container logs.
            let children = self.containers(api::ContainerFilter {
                pod_sandbox_id: existing.id.clone(),
                ..Default::default()
            }).await?;
            if children.iter().any(|c| c.pod_sandbox_id == existing.id && c.state() == api::ContainerState::ContainerExited) {
                self.stop_sandbox(&existing.id).await?;
            } else {
                self.remove_sandbox(&existing.id).await?;
            }
        }
        let log_directory = self.inner.root.join("logs").join(component(&uid)?);
        std::fs::create_dir_all(&log_directory)?;
        let port_mappings = spec
            .host_ports
            .iter()
            .enumerate()
            .map(|(index, (container, host, protocol))| {
                let protocol = match protocol.to_ascii_lowercase().as_str() {
                    "tcp" => api::Protocol::Tcp,
                    "udp" => api::Protocol::Udp,
                    "sctp" => api::Protocol::Sctp,
                    _ => bail!("unsupported CRI host port protocol"),
                };
                Ok(api::PortMapping {
                    protocol: protocol as i32,
                    container_port: i32::from(*container),
                    host_port: i32::from(*host),
                    host_ip: spec.host_port_ips.get(index).cloned().unwrap_or_default(),
                })
            })
            .collect::<Result<_>>()?;
        let config = api::PodSandboxConfig {
            metadata: Some(api::PodSandboxMetadata {
                name: labels.get(LABEL_POD_NAME).cloned().unwrap_or_default(),
                namespace: labels.get(LABEL_POD_NAMESPACE).cloned().unwrap_or_default(),
                uid: uid.clone(),
                attempt,
            }),
            hostname: if spec.host_network {
                String::new()
            } else {
                spec.hostname.clone()
            },
            log_directory: log_directory.to_string_lossy().into_owned(),
            dns_config: Some(api::DnsConfig {
                servers: spec.dns_servers.clone(),
                searches: spec.dns_search.clone(),
                options: spec.dns_options.clone(),
            }),
            port_mappings,
            labels: labels.clone(),
            linux: Some(api::LinuxPodSandboxConfig {
                cgroup_parent: self.inner.cgroup_parent.into(),
                security_context: Some(api::LinuxSandboxSecurityContext {
                    selinux_options: spec.selinux.as_ref().filter(|_| !spec.privileged).map(selinux_options),
                    namespace_options: Some(namespace_options(spec)),
                    privileged: spec.privileged,
                    ..Default::default()
                }),
                sysctls: spec.sysctls.iter().cloned().collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        write_atomic(&config_path, &config.encode_to_vec())?;
        let response: api::RunPodSandboxResponse = self
            .runtime(
                "RunPodSandbox",
                api::RunPodSandboxRequest {
                    config: Some(config),
                    runtime_handler: spec.runtime_handler.clone(),
                },
                START_TIMEOUT,
            )
            .await?;
        let id = response.pod_sandbox_id;
        ensure!(!id.is_empty(), "CRI returned an empty sandbox ID");
        let ip = match self.sandbox_ip(&id).await {
            Ok(ip) if spec.host_network || ip.is_some() => ip,
            Ok(_) => {
                let _ = self.remove_sandbox(&id).await;
                bail!("CRI sandbox has no CNI Pod IP");
            }
            Err(e) => {
                let _ = self.remove_sandbox(&id).await;
                return Err(e);
            }
        };
        self.remember(RuntimeContainer {
            id: id.clone(),
            labels,
            state: RuntimeContainerState::Running,
        });
        Ok(SandboxInfo { id, ip, ip_v6: None })
    }

    async fn sandbox_ip(&self, id: &str) -> Result<Option<String>> {
        match self.sandbox_status(id).await? {
            Some(status) => self.sandbox_ip_status(&status),
            None => Ok(None),
        }
    }

    async fn prepare_sandbox_dirs(
        &self,
        _sandbox: &str,
        world_writable: Vec<(String, String)>,
        _subdirs: Vec<String>,
    ) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        for (_, name) in world_writable {
            let root = volumes::open_root(&self.volume_dir(&name)?)?;
            root.set_permissions(std::fs::Permissions::from_mode(0o777))?;
        }
        Ok(())
    }

    async fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> Result<String> {
        if spec.mounts.iter().any(|mount| matches!(
            mount.source,
            MountSource::HostPath { subpath: Some(_), .. }
        )) {
            bail!(runtime::DAEMON_HOST_SUBPATH_LIMIT);
        }
        let (sandbox_config, _) = self.load_sandbox_config(sandbox).await?;
        let name = component(
            spec.labels
                .get(LABEL_CONTAINER)
                .context("CRI container has no name")?,
        )?;
        let attempt: u32 = spec
            .labels
            .get(LABEL_ATTEMPT)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut labels = self.workload_labels(&spec.labels);
        let log_path = format!("{name}/{attempt}.log");
        labels.insert(
            LOG_PATH.into(),
            format!("{}/{log_path}", sandbox_config.log_directory),
        );
        let mut selector = self.selector();
        selector.insert(LABEL_CONTAINER.into(), name.into());
        selector.insert(LABEL_ATTEMPT.into(), attempt.to_string());
        let filter = api::ContainerFilter {
            pod_sandbox_id: sandbox.into(),
            label_selector: selector,
            ..Default::default()
        };
        let mut existing = self.containers(filter.clone()).await?;
        existing.sort_by_key(|container| container_state(container.state) == RuntimeContainerState::Created);
        let mut matching = None;
        let mut removed = HashSet::new();
        for container in existing {
            if matching.is_none()
                && container.labels.get(LABEL_HASH) == labels.get(LABEL_HASH)
                && container_state(container.state).is_active()
            {
                matching = Some(container);
            } else {
                self.remove(&container.id).await?;
                removed.insert(container.id);
            }
        }
        if !removed.is_empty() {
            let current = self.containers(filter).await?;
            ensure!(
                !current.iter().any(|container| removed.contains(&container.id)),
                "CRI still lists the replaced container attempt"
            );
        }
        if let Some(container) = matching {
            self.remember(RuntimeContainer {
                id: container.id.clone(),
                labels: container.labels,
                state: container_state(container.state),
            });
            return Ok(container.id);
        }
        if spec.selinux.is_some() {
            self.check_selinux().await?;
        }
        let security = self.container_security(spec, &sandbox_config).await?;
        for device in &spec.block_devices {
            runtime::block_device_metadata(&device.source)?;
        }
        let config = api::ContainerConfig {
            metadata: Some(api::ContainerMetadata {
                name: name.into(),
                attempt,
            }),
            image: Some(image_spec(&spec.image)),
            command: spec.entrypoint.clone().unwrap_or_default(),
            args: spec.cmd.clone().unwrap_or_default(),
            working_dir: spec.working_dir.clone().unwrap_or_default(),
            envs: spec
                .env
                .iter()
                .filter_map(|pair| {
                    pair.split_once('=').map(|(key, value)| api::KeyValue {
                        key: key.into(),
                        value: value.into(),
                    })
                })
                .collect(),
            mounts: spec
                .mounts
                .iter()
                .map(|mount| self.mount(mount))
                .collect::<Result<_>>()?,
            devices: container_devices(spec)?,
            labels: labels.clone(),
            annotations: spec.annotations.clone(),
            log_path,
            stdin: spec.stdin,
            stdin_once: spec.stdin_once,
            tty: spec.tty,
            linux: Some(api::LinuxContainerConfig {
                resources: Some(limits(spec)),
                security_context: Some(security),
            }),
            cdi_devices: spec
                .cdi_devices
                .iter()
                .map(|name| api::CdiDevice { name: name.clone() })
                .collect(),
            ..Default::default()
        };
        let response: api::CreateContainerResponse = self
            .runtime(
                "CreateContainer",
                api::CreateContainerRequest {
                    pod_sandbox_id: sandbox.into(),
                    config: Some(config),
                    sandbox_config: Some(sandbox_config),
                },
                START_TIMEOUT,
            )
            .await?;
        let id = response.container_id;
        ensure!(!id.is_empty(), "CRI returned an empty container ID");
        self.remember(RuntimeContainer {
            id: id.clone(),
            labels,
            state: RuntimeContainerState::Created,
        });
        Ok(id)
    }

    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        if self.known_role(id) == Some(true) {
            return Ok(self.sandbox_status(id).await?.map(|status| ContainerInfo {
                state: sandbox_state(status.state()),
                started_at: timestamp(status.created_at),
                ..Default::default()
            }));
        }
        let Some(mut status) = self.container_status(id).await? else { return Ok(None) };
        let state = container_state(status.state);
        let unstarted_service_env_hash = self.unstarted_service_env_hash(id, &status).map(str::to_owned);
        if state == RuntimeContainerState::Created {
            self.remember(RuntimeContainer { id: id.into(), state, labels: status.labels.clone() });
        }
        let mut info = ContainerInfo { unstarted_service_env_hash, ..Default::default() };
        if state == RuntimeContainerState::Created {
            info.configured_mounts = std::mem::take(&mut status.mounts).into_iter()
                .map(|m| (m.container_path, m.host_path)).collect();
            info.volume_sources_hash = status.labels.remove(LABEL_VOLUME_SOURCES_HASH);
        }
        Ok(Some(container_info(status, info)))
    }

    async fn start_created(&self, id: &str) -> Result<()> {
        let uid = {
            let known = self.inner.known.lock().unwrap();
            let item = known.get(id).context("CRI container is no longer tracked")?;
            item.labels.contains_key(LABEL_SERVICE_ENV_HASH).then(|| item.labels[LABEL_POD_UID].clone())
        };
        if let Some(uid) = uid {
            // Once a start can reach the runtime, a delayed reply or a stale
            // Created observation must not make the attempt replaceable.
            let path = self.start_marker(&uid, id)?;
            write_atomic(&path, b"").context("record CRI start attempt")?;
            std::fs::File::open(self.sandbox_dir(&uid)?)?.sync_all()?;
        }
        let _: api::StartContainerResponse = self
            .runtime(
                "StartContainer",
                api::StartContainerRequest { container_id: id.into() },
                START_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        match self.owned_sandbox(id).await? {
            Some(true) => self.stop_sandbox(id).await,
            Some(false) => {
                let timeout = i64::try_from(grace.as_secs()).context("container shutdown grace is out of range")?;
                let _: api::StopContainerResponse = self
                    .runtime(
                        "StopContainer",
                        api::StopContainerRequest {
                            container_id: id.into(),
                            timeout,
                        },
                        grace.saturating_add(RPC_TIMEOUT),
                    )
                    .await?;
                Ok(())
            }
            None => Ok(()),
        }
    }

    async fn remove(&self, id: &str) -> Result<()> {
        match self.owned_sandbox(id).await? {
            Some(true) => self.remove_sandbox(id).await?,
            Some(false) => {
                let status = self.container_status(id).await?;
                self.remove_workload(id, status).await?;
            }
            None => {}
        }
        self.inner.known.lock().unwrap().remove(id);
        Ok(())
    }

    async fn remove_unstarted(&self, id: &str) -> Result<()> {
        let Some(status) = self.container_status(id).await? else { return Ok(()) };
        ensure!(
            self.unstarted_service_env_hash(id, &status).is_some(),
            "CRI container is no longer confirmed unstarted"
        );
        self.remove_workload(id, Some(status)).await?;
        self.inner.known.lock().unwrap().remove(id);
        Ok(())
    }

    fn prune_pod_files(&self, keep: impl Fn(&str) -> bool) {
        for name in ["sandboxes", "logs"] {
            let Ok(entries) = std::fs::read_dir(self.inner.root.join(name)) else {
                continue;
            };
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                if let Some(uid) = file_name.to_str().filter(|uid| component(uid).is_ok())
                    && !keep(uid)
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }

    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        let (containers, sandboxes) = tokio::try_join!(
            self.containers(api::ContainerFilter {
                label_selector: self.selector(),
                ..Default::default()
            }),
            self.sandboxes(self.selector())
        )?;
        let items: Vec<_> = containers
            .into_iter()
            .map(|c| RuntimeContainer {
                id: c.id,
                labels: c.labels,
                state: container_state(c.state),
            })
            .chain(sandboxes.into_iter().map(|s| {
                let state = sandbox_state(s.state());
                RuntimeContainer { id: s.id, labels: s.labels, state }
            }))
            .collect();
        let mut known = self.inner.known.lock().unwrap();
        let newly_active = items.iter().any(|item| item.state.is_active() && !known.get(&item.id).is_some_and(|old| old.awaiting_exit));
        record_listed_containers(&mut known, &items);
        if newly_active { self.inner.reconcile_exits.notify_one(); }
        Ok(items)
    }

    async fn exec(
        &self,
        id: &str,
        command: Vec<String>,
        tty: bool,
        stdin: bool,
    ) -> Result<ExecSession> {
        ensure!(
            self.owned_sandbox(id).await? == Some(false),
            "CRI container does not exist"
        );
        let url = if command.is_empty() {
            let response: api::AttachResponse = self
                .runtime(
                    "Attach",
                    api::AttachRequest {
                        container_id: id.into(),
                        tty,
                        stdin,
                        stdout: true,
                        stderr: !tty,
                    },
                    RPC_TIMEOUT,
                )
                .await?;
            response.url
        } else {
            let response: api::ExecResponse = self
                .runtime(
                    "Exec",
                    api::ExecRequest {
                        container_id: id.into(),
                        cmd: command,
                        tty,
                        stdin,
                        stdout: true,
                        stderr: !tty,
                    },
                    RPC_TIMEOUT,
                )
                .await?;
            response.url
        };
        self.inner.streams.exec(&url, stdin).await
    }

    async fn exec_exit_code(&self, exec_id: &str) -> Result<Option<i64>> {
        Ok(self.inner.streams.exit_code(exec_id))
    }

    async fn exec_check(&self, id: &str, command: Vec<String>, timeout: Duration) -> Result<bool> {
        ensure!(
            self.owned_sandbox(id).await? == Some(false),
            "CRI exec check requires an owned container"
        );
        let command_timeout = timeout
            .as_secs()
            .saturating_add(u64::from(timeout.subsec_nanos() != 0))
            .min(i32::MAX as u64);
        // Match kubelet's default runtime request timeout for setup and cleanup.
        // Containerd can wait for output to drain before reporting a command timeout.
        self.exec_sync(
            api::ExecSyncRequest {
                container_id: id.into(),
                cmd: command,
                timeout: command_timeout as i64,
            },
            Duration::from_secs(command_timeout) + EXEC_SYNC_CLEANUP_TIMEOUT,
        )
        .await
    }

    async fn resize_exec(&self, exec_id: &str, width: u16, height: u16) -> Result<()> {
        self.inner.streams.resize(exec_id, width, height);
        Ok(())
    }

    async fn forward(&self, sandbox: &str, port: u16) -> Result<Option<ExecSession>> {
        ensure!(
            self.owned_sandbox(sandbox).await? == Some(true),
            "CRI sandbox does not exist"
        );
        let response: api::PortForwardResponse = self
            .runtime(
                "PortForward",
                api::PortForwardRequest {
                    pod_sandbox_id: sandbox.into(),
                    port: vec![i32::from(port)],
                },
                RPC_TIMEOUT,
            )
            .await?;
        Ok(Some(self.inner.streams.forward(&response.url, port).await?))
    }

    fn logs(&self, id: &str, options: LogOptions) -> ByteStream {
        logs::read(self.clone(), id.into(), options)
    }

    async fn stats(&self, id: &str) -> Result<Option<(u64, u64)>> {
        let response: Option<api::ContainerStatsResponse> = not_found(
            self.runtime(
                "ContainerStats",
                api::ContainerStatsRequest {
                    container_id: id.into(),
                },
                RPC_TIMEOUT,
            )
            .await,
        )?;
        Ok(response.and_then(|r| r.stats).and_then(|stats| {
            let cpu = stats.cpu?.usage_core_nano_seconds?.value;
            let memory = stats.memory?.working_set_bytes?.value;
            Some((cpu, memory))
        }))
    }

    async fn apply_service_rules(&self, update: runtime::RuleUpdate<'_>) -> Result<()> {
        runtime::apply_rules_on_host(update, Some(self.inner.subnet)).await
    }

    async fn host_gateway_ip(&self) -> Result<String> {
        Ok(self.inner.node_ip.clone())
    }

    fn exits(&self) -> BoxStream<'static, String> {
        self.exit_stream()
    }

    fn reaches_pods_directly(&self) -> bool {
        true
    }

    fn volume_path(&self, name: &str) -> Option<PathBuf> {
        self.volume_dir(name).ok()
    }

    fn log_files(&self, id: &str) -> Vec<PathBuf> {
        self.inner
            .known
            .lock()
            .unwrap()
            .get(id)
            .and_then(|item| item.labels.get(LOG_PATH))
            .map_or_else(Vec::new, |path| {
                let path = PathBuf::from(path);
                if path.starts_with(self.inner.root.join("logs")) {
                    vec![path]
                } else {
                    Vec::new()
                }
            })
    }
}

impl CriPods {
    async fn last_log_owner(&self, removed: &str, log: &str) -> bool {
        let mut selector = self.selector();
        selector.insert(LOG_PATH.into(), log.into());
        let listed = self.containers(api::ContainerFilter {
            label_selector: selector,
            ..Default::default()
        }).await;
        can_remove_log(listed, removed, log)
    }

    async fn watch_exits(&self, tx: mpsc::Sender<String>, online: tokio::sync::watch::Sender<bool>) {
        const PATH: &str = "/runtime.v1.RuntimeService/GetContainerEvents";
        let mut delay = Duration::from_secs(1);
        loop {
            let stream = tokio::select! {
                _ = tx.closed() => return,
                stream = self.inner.client.server_stream(PATH, Bytes::new(), Some(Duration::from_secs(30)), Some(Duration::from_secs(86_400))) => stream,
            };
            match stream {
                Ok(mut stream) => {
                    online.send_replace(true);
                    self.inner.reconcile_exits.notify_one();
                    loop {
                    let message = tokio::select! {
                        _ = tx.closed() => return,
                        message = stream.recv() => message,
                    };
                    let Ok(Some(message)) = message else { break };
                    let Ok(event) = api::ContainerEventResponse::decode(message) else {
                        break;
                    };
                    delay = Duration::from_secs(1);
                    if matches!(
                        event.container_event_type(),
                        api::ContainerEventType::ContainerStoppedEvent
                            | api::ContainerEventType::ContainerDeletedEvent
                    ) {
                        if tx.try_send(event.container_id).is_err() {
                            self.inner.reconcile_exits.notify_one();
                        }
                    }
                }
                },
                Err(error)
                    if error
                        .downcast_ref::<GrpcStatus>()
                        .is_some_and(|status| status.code == 12) =>
                {
                    return;
                }
                Err(_) => {}
            }
            if online.send_replace(false) {
                self.inner.reconcile_exits.notify_one();
            }
            tokio::select! {
                _ = tx.closed() => return,
                _ = tokio::time::sleep(delay) => {}
            }
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }

    async fn container_security(
        &self,
        spec: &ContainerSpec,
        sandbox: &api::PodSandboxConfig,
    ) -> Result<api::LinuxContainerSecurityContext> {
        use api::security_profile::ProfileType;
        let mut run_as_user = None;
        let mut run_as_username = String::new();
        let run_as_group = spec.run_as_group.map(|value| api::Int64Value { value });
        if let Some(user) = &spec.user {
            run_as_user = Some(api::Int64Value {
                value: user
                    .split(':')
                    .next()
                    .unwrap_or_default()
                    .parse()
                    .context("CRI requires a numeric runAsUser")?,
            });
        }
        let image = if run_as_user.is_none() && (spec.run_as_non_root || run_as_group.is_some()) {
            Some(
                self.image_status(&spec.image)
                    .await?
                    .context("CRI image is unavailable to resolve its user")?,
            )
        } else {
            None
        };
        if spec.run_as_non_root {
            let uid = run_as_user
                .as_ref()
                .map(|u| u.value)
                .or_else(|| image.as_ref().and_then(|image| image.uid.map(|u| u.value)));
            let user = uid
                .map(|v| v.to_string())
                .or_else(|| image.as_ref().map(|image| image.username.clone()))
                .unwrap_or_default();
            if let Some(error) = runtime::non_root_violation(&user) {
                bail!("{error}");
            }
        }
        if run_as_group.is_some()
            && let Some(image) = image
        {
            // CRI requires a UID or username when overriding the GID.
            match (image.uid, image.username) {
                (Some(uid), _) => run_as_user = Some(uid),
                (None, name) if !name.is_empty() => run_as_username = name,
                (None, _) => run_as_user = Some(api::Int64Value { value: 0 }),
            }
        }
        let namespace_options = sandbox
            .linux
            .as_ref()
            .and_then(|linux| linux.security_context.as_ref())
            .and_then(|security| security.namespace_options.clone());
        let apparmor = spec.apparmor_profile.as_deref().map(|name| {
            if name == runtime::APPARMOR_DEFAULT {
                profile(ProfileType::RuntimeDefault, String::new())
            } else {
                profile(ProfileType::Localhost, name.into())
            }
        });
        let (masked_paths, readonly_paths) = if spec.privileged {
            (Vec::new(), Vec::new())
        } else {
            (
                [
                    "/proc/acpi",
                    "/proc/asound",
                    "/proc/kcore",
                    "/proc/keys",
                    "/proc/latency_stats",
                    "/proc/timer_list",
                    "/proc/timer_stats",
                    "/proc/sched_debug",
                    "/proc/scsi",
                    "/sys/firmware",
                    "/sys/devices/virtual/powercap",
                ]
                .map(str::to_owned)
                .to_vec(),
                [
                    "/proc/bus",
                    "/proc/fs",
                    "/proc/irq",
                    "/proc/sys",
                    "/proc/sysrq-trigger",
                ]
                .map(str::to_owned)
                .to_vec(),
            )
        };
        Ok(api::LinuxContainerSecurityContext {
            selinux_options: spec.selinux.as_ref().map(selinux_options),
            capabilities: Some(api::Capability {
                add_capabilities: spec.cap_add.clone(),
                drop_capabilities: spec.cap_drop.clone(),
                ..Default::default()
            }),
            privileged: spec.privileged,
            namespace_options,
            run_as_user,
            run_as_username,
            run_as_group,
            readonly_rootfs: spec.read_only_rootfs,
            supplemental_groups: spec
                .supplemental_groups
                .iter()
                .map(|&group| i64::from(group))
                .collect(),
            no_new_privs: spec.no_new_privileges,
            masked_paths,
            readonly_paths,
            seccomp: Some(profile(
                if spec.seccomp_unconfined {
                    ProfileType::Unconfined
                } else {
                    ProfileType::RuntimeDefault
                },
                String::new(),
            )),
            apparmor,
            ..Default::default()
        })
    }
}

fn limits(spec: &ContainerSpec) -> api::LinuxContainerResources {
    let cpu_period = 100_000;
    let cpu_quota = spec.nano_cpus.filter(|n| *n > 0).map_or(0, |n| {
        ((i128::from(n) * i128::from(cpu_period) / 1_000_000_000) as i64).max(1000)
    });
    let cpu_shares = spec
        .cpu_request_milli
        .map_or(2, |m| (m.saturating_mul(1024) / 1000).clamp(2, 262_144));
    api::LinuxContainerResources {
        cpu_period,
        cpu_quota,
        cpu_shares,
        memory_limit_in_bytes: spec.memory_limit.unwrap_or(0),
        ..Default::default()
    }
}

/// A same-attempt CRI duplicate can use the same file, even during cold
/// adoption. Archive and remove it only after a successful list proves
/// there is no other owner.
fn can_remove_log(listed: Result<Vec<api::Container>>, removed: &str, log: &str) -> bool {
    listed.is_ok_and(|containers| {
        !containers.iter().any(|container| {
            container.id != removed && container.labels.get(LOG_PATH).is_some_and(|path| path == log)
        })
    })
}

/// `(running, state_unknown)` for a CRI container state. `CONTAINER_UNKNOWN`
/// is not an exit: stop and removal can fail while a relist still returns it.
fn container_state(state: i32) -> RuntimeContainerState {
    match api::ContainerState::try_from(state) {
        Ok(api::ContainerState::ContainerCreated) => RuntimeContainerState::Created,
        Ok(api::ContainerState::ContainerRunning) => RuntimeContainerState::Running,
        Ok(api::ContainerState::ContainerExited) => RuntimeContainerState::Exited,
        Ok(api::ContainerState::ContainerUnknown) | Err(_) => RuntimeContainerState::Unknown,
    }
}

fn sandbox_state(state: api::PodSandboxState) -> RuntimeContainerState {
    if state == api::PodSandboxState::SandboxReady {
        RuntimeContainerState::Running
    } else {
        RuntimeContainerState::Exited
    }
}

fn container_info(status: api::ContainerStatus, info: ContainerInfo) -> ContainerInfo {
    ContainerInfo {
        state: container_state(status.state),
        exit_code: (status.state == api::ContainerState::ContainerExited as i32)
            .then_some(i64::from(status.exit_code)),
        oom_killed: status.reason == "OOMKilled",
        started_at: timestamp(status.started_at),
        finished_at: timestamp(status.finished_at),
        image_id: if !status.image_id.is_empty() {
            status.image_id
        } else {
            status.image_ref
        },
        error: (!status.message.is_empty()).then_some(status.message),
        ..info
    }
}

fn remember_container(known: &mut HashMap<String, KnownContainer>, item: RuntimeContainer) {
    // Created and Unknown may reach Exited between polls without ever being
    // seen Running. Keep the pending notification until that exit is delivered.
    let attempt = known.entry(item.id).or_insert_with(|| KnownContainer {
        labels: HashMap::new(),
        awaiting_exit: false,
        log_exit: None,
    });
    attempt.awaiting_exit |= item.state.is_active();
    attempt.labels = item.labels;
}

fn record_listed_containers(known: &mut HashMap<String, KnownContainer>, items: &[RuntimeContainer]) {
    for item in items.iter().cloned() {
        remember_container(known, item);
    }
}

fn reconcile_polled_exits(
    known: &mut HashMap<String, KnownContainer>,
    before: &HashSet<String>,
    items: &[RuntimeContainer],
) -> Vec<String> {
    let observed = items
        .iter()
        .map(|item| (item.id.as_str(), item.state))
        .collect::<HashMap<_, _>>();
    let exited = known
        .iter_mut()
        .filter_map(|(id, item)| {
            let confirmed_stopped = observed.get(id.as_str()).is_none_or(|state| !state.is_active());
            if before.contains(id) && confirmed_stopped && item.confirm_exit() {
                Some(id.clone())
            } else {
                None
            }
        })
        .collect();
    // An object started after the List request might be absent
    // from this response. Leave it to the next relist.
    known.retain(|id, _| !before.contains(id) || observed.contains_key(id.as_str()));
    exited
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let tmp = path.with_extension(format!("tmp-{}", image::random_hex(8)));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    Ok(result?)
}

#[test]
fn cri_selinux_requires_explicit_runtime_support_and_preserves_categories() {
    assert!(require_selinux(&HashMap::new()).is_err());
    for config in ["{}", "invalid", r#"{"enableSelinux":false}"#] {
        assert!(require_selinux(&HashMap::from([("config".into(), config.to_owned())])).is_err());
    }
    require_selinux(&HashMap::from([("config".into(), r#"{"enableSelinux":true}"#.into())])).unwrap();
    let opts = selinux_options(&super::selinux::Labels {
        process: "system_u:system_r:container_t:s0:c0,c1".into(),
        file: "system_u:object_r:container_file_t:s0:c0,c1".into(),
    });
    assert_eq!([opts.user, opts.role, opts.r#type, opts.level], ["system_u", "system_r", "container_t", "s0:c0,c1"]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, StreamBody};
    use hyper::body::{Frame, Incoming};
    use hyper::server::conn::http2;
    use hyper::service::service_fn;
    use hyper::{HeaderMap, Request, Response};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use std::convert::Infallible;

    #[tokio::test]
    async fn cri_exec_probes_distinguish_results_from_runtime_errors() {
        use crate::kube::agent::pod::PodMsg;
        use crate::kube::agent::probe::{self, ProbeKind, ProbeTarget};

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("cri.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let attempts = Arc::new(std::sync::Mutex::new(HashMap::<String, usize>::new()));
        let mock_attempts = attempts.clone();
        let (pending_tx, mut pending_rx) = mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let (io, _) = listener.accept().await.unwrap();
            let service = service_fn(move |request: Request<Incoming>| {
                let attempts = mock_attempts.clone();
                let pending_tx = pending_tx.clone();
                async move {
                    assert_eq!(request.uri().path(), "/runtime.v1.RuntimeService/ExecSync");
                    let rpc_timeout = request.headers()["grpc-timeout"].clone();
                    let body = request.into_body().collect().await.unwrap().to_bytes();
                    let exec = api::ExecSyncRequest::decode(&body[5..]).unwrap();
                    assert_eq!(exec.container_id, "container");
                    assert_eq!(exec.timeout, 1);
                    assert_eq!(&exec.cmd[..2], ["sh", "-c"]);
                    let command = exec.cmd[2].as_str();
                    assert_eq!(
                        rpc_timeout,
                        if command == "rpc-deadline" { "250m" } else { "121000m" }
                    );
                    let count = {
                        let mut attempts = attempts.lock().unwrap();
                        let count = attempts.entry(command.to_string()).or_default();
                        *count += 1;
                        *count
                    };
                    if matches!(command, "cancelled" | "rpc-deadline") {
                        let (request_active, request_cancelled) = tokio::sync::oneshot::channel::<()>();
                        pending_tx.send(request_cancelled).unwrap();
                        std::future::pending::<()>().await;
                        drop(request_active);
                    }
                    if matches!(command, "slow-success" | "slow-hook") {
                        // Command completed, but process setup and output
                        // delivery together exceed the command's one second.
                        tokio::time::sleep(Duration::from_millis(1250)).await;
                    }
                    if command == "delayed-timeout" {
                        // Descendants can keep output pipes open after the
                        // command times out. The old command + 5s deadline
                        // expired before containerd reported that timeout.
                        tokio::time::sleep(Duration::from_millis(6250)).await;
                    }
                    let code = match command {
                        "unavailable" | "hook-error" => "14",
                        "transient" if count < 3 => "14",
                        "command-timeout" | "delayed-timeout" => "4",
                        _ => "0",
                    };
                    let mut frames = Vec::new();
                    if code == "0" {
                        let output = api::ExecSyncResponse {
                            exit_code: if command == "exit 17" { 17 } else { 0 },
                            ..Default::default()
                        }
                        .encode_to_vec();
                        let mut message = vec![0];
                        message.extend_from_slice(&(output.len() as u32).to_be_bytes());
                        message.extend_from_slice(&output);
                        frames.push(Ok::<_, Infallible>(Frame::data(Bytes::from(message))));
                    }
                    let mut trailers = HeaderMap::new();
                    trailers.insert("grpc-status", code.parse().unwrap());
                    if code == "4" {
                        trailers.insert(
                            "grpc-message",
                            "failed to exec in container: timeout 1s exceeded: context deadline exceeded".parse().unwrap(),
                        );
                    }
                    frames.push(Ok(Frame::trailers(trailers)));
                    Ok::<_, Infallible>(
                        Response::builder()
                            .header("content-type", "application/grpc")
                            .body(StreamBody::new(stream::iter(frames)))
                            .unwrap(),
                    )
                }
            });
            http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(io), service)
                .await
                .unwrap();
        });
        let cri = CriPods {
            inner: Arc::new(Inner {
                client: GrpcClient::unix(socket),
                root: dir.path().into(),
                log_archive: dir.path().into(),
                node: "node".into(),
                owner: "test-owner".into(),
                subnet: Subnet::parse("10.42.0.0/24").unwrap(),
                node_ip: "127.0.0.1".into(),
                cgroup_parent: "/litek8s-cri",
                version: "2.1.6".into(),
                streams: streaming::Streams::new(([127, 0, 0, 1], 1).into()),
                known: Default::default(),
                reconcile_exits: Default::default(),
            }),
        };
        cri.remember(RuntimeContainer {
            id: "container".into(),
            labels: HashMap::from([(LABEL_ROLE.into(), "container".into())]),
            state: RuntimeContainerState::Running,
        });

        let runtime = Arc::new(super::runtime::NodeRuntime::Cri(cri.clone()));
        let worker = |command: &str| {
            let (_, started) = tokio::sync::watch::channel(true);
            let (tx, rx) = mpsc::unbounded_channel();
            let probe = serde_json::json!({
                "exec": {"command": ["sh", "-c", command]},
                "timeoutSeconds": 1,
                "periodSeconds": 30,
            });
            let target = ProbeTarget {
                container: "app".into(),
                container_id: "container".into(),
                sandbox_id: None,
                host_network: false,
                host: "127.0.0.1".into(),
                ports: Vec::new(),
            };
            let task = tokio::spawn(probe::run(
                runtime.clone(),
                ProbeKind::Liveness,
                probe,
                target,
                started,
                tx,
            ));
            (task, rx)
        };
        for (command, expected, calls) in [
            ("slow-success", true, 1),
            ("transient", true, 3),
            ("exit 17", false, 1),
            ("command-timeout", false, 1),
            ("delayed-timeout", false, 1),
        ] {
            let (task, mut results) = worker(command);
            let Some(PodMsg::Probe(result)) =
                tokio::time::timeout(Duration::from_secs(10), results.recv())
                    .await
                    .unwrap()
            else {
                panic!("missing probe result for {command}");
            };
            assert_eq!(result.outcome.ok(), expected, "{command}");
            assert_eq!(attempts.lock().unwrap()[command], calls);
            task.abort();
        }
        let (task, mut results) = worker("unavailable");
        tokio::time::timeout(Duration::from_secs(5), async {
            while attempts.lock().unwrap().get("unavailable") != Some(&3) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), results.recv())
                .await
                .is_err()
        );
        task.abort();

        let error = cri
            .exec_sync(
                api::ExecSyncRequest {
                    container_id: "container".into(),
                    cmd: vec!["sh".into(), "-c".into(), "rpc-deadline".into()],
                    timeout: 1,
                },
                Duration::from_millis(250),
            )
            .await
            .unwrap_err();
        assert!(error.downcast_ref::<tokio::time::error::Elapsed>().is_some());
        let deadline_reset = pending_rx.try_recv().unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(3), deadline_reset)
            .await
            .unwrap()
            .is_err());

        let (task, mut results) = worker("cancelled");
        let worker_reset = tokio::time::timeout(Duration::from_secs(3), pending_rx.recv())
            .await
            .unwrap()
            .unwrap();
        task.abort();
        assert!(tokio::time::timeout(Duration::from_secs(3), worker_reset)
            .await
            .unwrap()
            .is_err());
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(results.recv().await.is_none());
        assert_eq!(attempts.lock().unwrap()["cancelled"], 1);

        let target = ProbeTarget {
            container: "app".into(),
            container_id: "container".into(),
            sandbox_id: None,
            host_network: false,
            host: "127.0.0.1".into(),
            ports: Vec::new(),
        };
        for (command, expected) in [("slow-hook", true), ("hook-error", false)] {
            let hook = serde_json::json!({"exec": {"command": ["sh", "-c", command]}});
            assert_eq!(
                probe::run_handler(&*runtime, &hook, &target, Duration::from_millis(999)).await,
                expected,
                "{command}"
            );
            assert_eq!(attempts.lock().unwrap()[command], 1);
        }
        server.abort();
    }
}

#[cfg(test)]
mod observed_state_tests {
    mod quiet;
    use super::*;

    #[test]
    fn device_plugin_cri_lists_plugin_devices_before_csi_devices_at_the_same_path() {
        let target = "/dev/shared".to_string();
        let spec = ContainerSpec {
            devices: vec![super::super::runtime::DeviceMapping {
                host_path: "/dev/plugin".into(),
                container_path: target.clone(),
                permissions: "rw".into(),
            }],
            block_devices: vec![runtime::BlockDeviceSpec {
                #[cfg(target_os = "linux")]
                pinned: None,
                source: "/csi/block".into(),
                target: target.clone(),
                read_only: true,
            }],
            ..Default::default()
        };
        let devices = container_devices(&spec).unwrap();
        assert_eq!(devices.len(), 2);
        assert!(devices.iter().all(|device| device.container_path == target));
        assert_eq!(devices[0].host_path, "/dev/plugin");
        assert_eq!(devices[1].host_path, "/csi/block");
        assert_eq!(devices[1].permissions, "r");
    }

    #[test]
    fn device_plugin_cri_keeps_a_shared_attempt_log_in_either_listing_order() {
        let log = "/node/logs/uid/app/4.log";
        let container = |id: &str, path: &str| api::Container {
            id: id.into(), labels: HashMap::from([(LOG_PATH.into(), path.into())]), ..Default::default()
        };
        let duplicate = container("removed", log);
        let surviving = container("adopted", log);
        assert!(!can_remove_log(Ok(vec![duplicate.clone(), surviving.clone()]), "removed", log));
        assert!(!can_remove_log(Ok(vec![surviving, duplicate.clone()]), "removed", log));
        assert!(!can_remove_log(Err(anyhow::anyhow!("runtime listing unavailable")), "removed", log));
        assert!(can_remove_log(Ok(vec![duplicate, container("other-attempt", "/node/logs/uid/app/5.log")]), "removed", log));
        assert!(can_remove_log(Ok(vec![]), "removed", log));
    }


    fn runtime_item(state: RuntimeContainerState) -> RuntimeContainer {
        RuntimeContainer { id: "attempt".into(), labels: HashMap::new(), state }
    }

    fn test_pods(root: &Path, socket: PathBuf) -> CriPods {
        CriPods {
            inner: Arc::new(Inner {
                client: GrpcClient::unix(socket),
                root: root.to_path_buf(),
                log_archive: root.join("archive"),
                node: "test-node".into(),
                owner: "test-owner".into(),
                subnet: Subnet::parse("10.42.0.0/24").unwrap(),
                node_ip: "10.0.0.5".into(),
                cgroup_parent: "/litek8s",
                version: "2.1.6".into(),
                streams: streaming::Streams::new(([127, 0, 0, 1], 1).into()),
                known: Default::default(),
                reconcile_exits: Default::default(),
            }),
        }
    }

    #[tokio::test]
    async fn cri_subpaths_prepare_the_rebound_local_volume() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir()?;
        let pods = test_pods(&dir.path().canonicalize()?, dir.path().join("unused.sock"));
        let old = pods.volume_dir("local-pv-old")?;
        let current = pods.volume_dir("local-pv-current")?;
        std::fs::create_dir_all(old.join("nested/expanded"))?;
        std::fs::set_permissions(old.join("nested/expanded"), std::fs::Permissions::from_mode(0o700))?;
        std::fs::create_dir_all(&current)?;
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o750))?;
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o700))?;
        let sandbox = pods.sandbox_dir("test-pod")?;
        std::fs::create_dir_all(&sandbox)?;
        let snapshot = sandbox.join("volumes.json");
        let original = br#"{"/.litek8s/volumes/data":"local-pv-old"}"#;
        std::fs::write(&snapshot, original)?;
        pods.prepare_sandbox_dirs(
            "ready-sandbox",
            vec![("/.litek8s/volumes/data".into(), "local-pv-current".into())],
            Vec::new(),
        ).await?;
        let mode = |path: &Path| -> Result<u32> {
            Ok(std::fs::metadata(path)?.permissions().mode() & 0o777)
        };
        assert_eq!(mode(&current)?, 0o777);
        assert_eq!(mode(&old)?, 0o750);

        // Both Pod subpath forms become a resolved named-volume mount in CRI.
        let mount = |subpath: &str| pods.mount(&MountSpec {
            source: MountSource::Volume {
                name: "local-pv-current".into(),
                subpath: Some(subpath.into()),
            },
            target: "/data".into(),
            read_only: false,
            propagation: Propagation::Private,
        });
        for subpath in ["nested/literal", "nested/expanded"] {
            assert!(!current.join(subpath).exists());
            let source = mount(subpath)?.host_path;
            assert_eq!(Path::new(&source), current.canonicalize()?.join(subpath));
            assert!(Path::new(&source).is_dir());
            #[cfg(target_os = "linux")]
            assert_eq!(mode(Path::new(&source))?, 0o777);
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o750))?;
            mount(subpath)?;
            assert_eq!(mode(Path::new(&source))?, 0o750);
        }
        assert!(!old.join("nested/literal").exists());
        assert_eq!(std::fs::metadata(old.join("nested/expanded"))?.permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::read(snapshot)?, original);

        std::fs::write(current.join("existing-file"), b"keep")?;
        assert_eq!(std::fs::read(mount("existing-file")?.host_path)?, b"keep");
        symlink(&old, current.join("escape"))?;
        assert!(mount("escape").is_err());
        assert!(mount("escape/untouched").is_err());
        assert!(!old.join("untouched").exists());
        Ok(())
    }

    #[test]
    fn cri_workload_labels_support_kubernetes_identity_filters() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pods = test_pods(dir.path(), dir.path().join("cri.sock"));
        let mut spec = HashMap::from([
            (LABEL_POD_UID.into(), "test-pod".into()),
            (LABEL_POD_NAME.into(), "demo".into()),
            (LABEL_POD_NAMESPACE.into(), "default".into()),
        ]);
        let sandbox = pods.workload_labels(&spec);
        spec.insert(LABEL_CONTAINER.into(), "app".into());
        let container = pods.workload_labels(&spec);
        for labels in [&sandbox, &container] {
            assert_eq!(labels.get("io.kubernetes.pod.uid"), Some(&labels[LABEL_POD_UID]));
            assert_eq!(labels["io.kubernetes.pod.name"], "demo");
            assert_eq!(labels["io.kubernetes.pod.namespace"], "default");
            assert!(pods.owns(labels));
        }
        assert!(!sandbox.contains_key("io.kubernetes.container.name"));
        assert_eq!(container["io.kubernetes.container.name"], "app");
        assert!(!pods.owns(&HashMap::from([("io.kubernetes.pod.uid".into(), "test-pod".into())])));
        Ok(())
    }

    #[tokio::test]
    async fn cri_created_attempt_is_returned_before_an_ambiguous_start() -> Result<()> {
        use http_body_util::{BodyExt, StreamBody};
        use hyper::body::Frame;
        use hyper::server::conn::http2;
        use hyper_util::rt::{TokioExecutor, TokioIo};

        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("cri.sock");
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let pods = test_pods(dir.path(), socket);
        let config_dir = pods.sandbox_dir("test-pod")?;
        std::fs::create_dir_all(&config_dir)?;
        std::fs::write(config_dir.join("config.pb"), api::PodSandboxConfig::default().encode_to_vec())?;
        let spec = ContainerSpec {
            labels: HashMap::from([
                (LABEL_POD_UID.into(), "test-pod".into()),
                (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_ATTEMPT.into(), "0".into()),
                (LABEL_HASH.into(), "test-spec".into()),
                (LABEL_SERVICE_ENV_HASH.into(), "old-service-environment".into()),
            ]),
            ..Default::default()
        };
        let mut labels = spec.labels.clone();
        labels.extend(pods.selector());
        let state = Arc::new(Mutex::new((api::ContainerState::ContainerCreated, 0)));
        let observed = state.clone();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let service = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                let labels = labels.clone();
                let state = state.clone();
                async move {
                    let method = req.uri().path().rsplit('/').next().unwrap().to_owned();
                    let body = req.into_body().collect().await?.to_bytes();
                    let mut state = state.lock().unwrap();
                    let payload = match method.as_str() {
                        "PodSandboxStatus" => api::PodSandboxStatusResponse {
                            status: Some(api::PodSandboxStatus { id: "sb".into(), labels, ..Default::default() }),
                            ..Default::default()
                        }.encode_to_vec(),
                        "ListPodSandbox" => api::ListPodSandboxResponse::default().encode_to_vec(),
                        "ListContainers" => api::ListContainersResponse {
                            containers: vec![api::Container { id: "attempt".into(), state: state.0 as i32, labels, ..Default::default() }],
                        }.encode_to_vec(),
                        "ContainerStatus" => api::ContainerStatusResponse {
                            status: Some(api::ContainerStatus {
                                id: "attempt".into(), state: state.0 as i32, labels,
                                mounts: vec![api::Mount {
                                    container_path: "/data".into(), host_path: "/volume-a".into(), ..Default::default()
                                }],
                                ..Default::default()
                            }),
                            ..Default::default()
                        }.encode_to_vec(),
                        "StartContainer" => {
                            assert_eq!(api::StartContainerRequest::decode(body.slice(5..)).unwrap().container_id, "attempt");
                            state.1 += 1;
                            return Ok::<_, hyper::Error>(hyper::Response::builder()
                                .header("content-type", "application/grpc")
                                .header("grpc-status", "4")
                                .body(http_body_util::Empty::<Bytes>::new().map_err(|never| match never {}).boxed())
                                .unwrap());
                        }
                        _ => panic!("unexpected CRI call: {method}"),
                    };
                    let mut data = vec![0];
                    data.extend((payload.len() as u32).to_be_bytes());
                    data.extend(payload);
                    let mut trailers = hyper::HeaderMap::new();
                    trailers.insert("grpc-status", "0".parse().unwrap());
                    let frames = [Ok(Frame::data(Bytes::from(data))), Ok(Frame::trailers(trailers))];
                    Ok(hyper::Response::builder()
                        .header("content-type", "application/grpc")
                        .body(BodyExt::boxed(StreamBody::new(stream::iter(frames))))
                        .unwrap())
                }
            });
            http2::Builder::new(TokioExecutor::new()).serve_connection(TokioIo::new(socket), service).await
        });

        assert_eq!(pods.run_container("sb", &spec).await?, "attempt");
        assert_eq!(observed.lock().unwrap().1, 0);
        assert_eq!(pods.list().await?[0].state, RuntimeContainerState::Created);
        let created = pods.inspect("attempt").await?.unwrap();
        assert_eq!(created.state, RuntimeContainerState::Created);
        assert_eq!(created.exit_code, None);
        assert_eq!(created.started_at, None);
        assert_eq!(created.unstarted_service_env_hash.as_deref(), Some("old-service-environment"));
        assert_eq!(created.configured_mounts, [("/data".into(), "/volume-a".into())]);

        let error = pods.start_created("attempt").await.unwrap_err();
        assert_eq!(error.downcast_ref::<GrpcStatus>().unwrap().code, 4);
        // Rebuilding the runtime's in-memory cache must not clear the
        // uncertainty left by the timed-out StartContainer.
        pods.inner.known.lock().unwrap().clear();
        let created = pods.inspect("attempt").await?.unwrap();
        assert_eq!(created.state, RuntimeContainerState::Created);
        assert_eq!(created.unstarted_service_env_hash, None);
        assert_eq!(created.configured_mounts, [("/data".into(), "/volume-a".into())]);
        for state in [
            api::ContainerState::ContainerCreated,
            api::ContainerState::ContainerUnknown,
            api::ContainerState::ContainerRunning,
        ] {
            observed.lock().unwrap().0 = state;
            assert!(pods.remove_unstarted("attempt").await.is_err());
        }
        observed.lock().unwrap().0 = api::ContainerState::ContainerExited;
        let exited = pods.inspect("attempt").await?.unwrap();
        assert_eq!(exited.state, RuntimeContainerState::Exited);
        assert_eq!(exited.exit_code, Some(0));
        assert_eq!(observed.lock().unwrap().1, 1);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn cri_followers_share_confirmed_exit_and_drain_final_rotation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pods = test_pods(root.path(), root.path().join("no-status-rpcs.sock"));
        let dir = root.path().join("logs");
        std::fs::create_dir(&dir)?;
        let log = dir.join("attempt.log");
        let mut item = runtime_item(RuntimeContainerState::Running);
        item.labels.insert(LOG_PATH.into(), log.to_str().unwrap().into());
        std::fs::write(&log, b"2026-01-01T00:00:00Z stdout F first\n")?;
        pods.remember(item.clone());
        let follow = || logs::read(pods.clone(), "attempt".into(), runtime::LogOptions {
            follow: true, ..Default::default()
        });
        let mut readers = [follow(), follow(), follow()];
        for reader in &mut readers {
            assert_eq!(reader.next().await.unwrap()?, (1, Bytes::from_static(b"first\n")));
        }
        let [mut fast, mut slow, cancelled] = readers;
        drop(cancelled);
        item.state = RuntimeContainerState::Unknown;
        pods.remember(item);
        // A status RPC would fail on this socket. A quiet, tracked reader
        // must survive beyond the old per-reader status interval.
        assert!(tokio::time::timeout(Duration::from_millis(1100), fast.next()).await.is_err());
        {
            let known = pods.inner.known.lock().unwrap();
            assert_eq!(known["attempt"].log_exit.as_ref().unwrap().receiver_count(), 2);
        }
        std::fs::write(dir.join("next"), b"2026-01-01T00:00:01Z stderr F final\n")?;
        std::fs::rename(dir.join("next"), &log)?;
        let before = HashSet::from(["attempt".to_owned()]);
        let exits = reconcile_polled_exits(&mut pods.inner.known.lock().unwrap(), &before, &[]);
        assert_eq!(exits, ["attempt"]);
        for reader in [&mut fast, &mut slow] {
            assert_eq!(tokio::time::timeout(Duration::from_secs(1), reader.next()).await?.unwrap()?,
                (2, Bytes::from_static(b"final\n")));
            assert!(tokio::time::timeout(Duration::from_secs(1), reader.next()).await?.is_none());
        }
        Ok(())
    }

    #[test]
    fn polled_exits_wait_for_exit_or_absence_through_created_and_unknown() {
        use RuntimeContainerState::{Created, Exited, Running, Unknown};

        let poll = |known: &mut HashMap<String, KnownContainer>, items: &[RuntimeContainer]| {
            let before = known.keys().cloned().collect::<HashSet<_>>();
            record_listed_containers(known, items);
            reconcile_polled_exits(known, &before, items)
        };
        for path in [&[Created][..], &[Unknown, Created], &[Running, Unknown, Running], &[Running, Unknown, Created]] {
            for final_inventory in [vec![runtime_item(Exited)], vec![]] {
                let mut known = HashMap::new();
                for &state in path {
                    assert!(poll(&mut known, &[runtime_item(state)]).is_empty(), "{state:?}");
                    assert!(known["attempt"].awaiting_exit);
                }
                assert_eq!(poll(&mut known, &final_inventory), ["attempt"]);
                assert!(poll(&mut known, &final_inventory).is_empty());
                assert!(!known.get("attempt").is_some_and(|item| item.awaiting_exit));
            }
        }
    }
}
