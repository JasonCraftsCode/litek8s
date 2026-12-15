//! Guest-side crun execution for Linux Pod sandboxes.

pub(super) mod attachment;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::net::Ipv4Addr;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::super::microvm::pool::{GuestMode, WorkloadPool};
use super::super::microvm::wire::Network as GuestNetwork;
use super::super::runtime::{ContainerInfo, ContainerSpec, GuestMemoryVolume, LABEL_POD_UID, LABEL_ROLE, MountSource, PodRuntime, Propagation, RuntimeContainer, SandboxInfo, SandboxSpec};
use super::{CGROUP_ROOT, ContainerBundle, CrunPods, Inner, RUN_DIR, SandboxMeta, beneath, net, prepare_bundle, read_json, run_quiet, spec, subpath, sys, write_json};

const REQUEST_DIGEST: &str = "guest-request.json";
const RETIRED: &str = "retired";
const MEMORY_VOLUMES: &str = "memory-volumes";
const SHARED_IFACE: &str = "eth0";
const IPV6_DEFAULT_DISABLED: &str = "net.ipv6.conf.default.disable_ipv6";

impl GuestNetwork {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.iface.is_empty() && self.iface.len() < libc::IFNAMSIZ
                && self.iface != "lo" && self.iface.as_bytes()[0].is_ascii_alphanumeric()
                && self.iface.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')),
            "invalid guest network interface"
        );
        let subnet = net::Subnet::parse(&format!("{}/{}", self.address, self.prefix_len))?;
        for address in [self.address, self.gateway] {
            let raw = u32::from(address);
            ensure!(
                subnet.contains(address) && subnet.base < raw && raw - subnet.base < subnet.size() - 1
                    && !address.is_loopback() && !address.is_multicast() && !address.is_unspecified(),
                "invalid address {address} for the guest Pod subnet"
            );
        }
        ensure!(self.address != self.gateway, "guest Pod address equals its gateway");
        ensure!((576..=65535).contains(&self.mtu), "invalid guest network MTU {}", self.mtu);
        Ok(())
    }

    fn commands(&self) -> String {
        format!(
            "link set dev {iface} mtu {mtu}\naddr replace {address}/{prefix} dev {iface}\nlink set dev {iface} up\nroute replace default via {gateway} dev {iface}\n",
            iface = if self.shared { SHARED_IFACE } else { &self.iface },
            mtu = self.mtu,
            address = self.address,
            prefix = self.prefix_len,
            gateway = self.gateway,
        )
    }

    fn shared_link_args<'a>(&'a self, namespace: &'a str, mac: &'a str) -> [&'a str; 14] {
        ["link", "add", "link", &self.iface, "name", SHARED_IFACE, "netns", namespace,
            "address", mac, "type", "macvlan", "mode", "vepa"]
    }

    async fn configure(&self, namespace: &str) -> Result<()> {
        if self.shared {
            if !Path::new("/sys/module/macvlan").try_exists()? {
                run_quiet("/bin/busybox.static", &["insmod", "/lib/modules/litek8s/macvlan.ko"], None).await
                    .context("load the shared guest macvlan module")?;
            }
            let ipv6 = Path::new("/proc/sys/net/ipv6");
            if ipv6.try_exists()? {
                fs::write(ipv6.join("conf").join(&self.iface).join("disable_ipv6"), "1")
                    .context("disable IPv6 on the shared guest uplink")?;
            }
            run_quiet("ip", &["link", "set", "dev", &self.iface, "mtu", &self.mtu.to_string(), "promisc", "on", "up"], None).await
                .context("enable the shared guest uplink")?;
            let mac = shared_link_mac(self.address);
            // Creating directly in the destination namespace avoids leaving a link in the root namespace
            // if setup stops before a move. VEPA sends traffic between Pods through the host TAP.
            run_quiet("ip", &self.shared_link_args(namespace, &mac), None).await
                .context("create VEPA Pod interface in the shared guest")?;
        } else {
            run_quiet("ip", &["link", "set", "dev", &self.iface, "netns", namespace], None).await
                .context("move the guest NIC into the Pod network namespace")?;
        }
        run_quiet("ip", &["-n", namespace, "-batch", "-"], Some(&self.commands())).await
            .context("configure the guest Pod network")
    }
}

/// Uses the same bundles and per-container shims as a crun node. The host
/// supplies the network address and prepares the filesystem exports.
pub(crate) struct GuestCrun {
    pods: CrunPods,
    exports: PathBuf,
    operations: tokio::sync::Mutex<Option<GuestMode>>,
}

impl GuestCrun {
    pub(crate) fn open(state_dir: &Path, exports: &Path) -> Result<Self> {
        ensure!(cfg!(target_os = "linux"), "microVM guest crun requires Linux");
        // SAFETY: no preconditions.
        ensure!(unsafe { libc::geteuid() } == 0, "microVM guest crun requires root");
        ensure!(super::on_path("ip"), "microVM guest crun requires iproute2");
        ensure!(exports.is_absolute() && state_dir.is_absolute(), "guest crun directories must be absolute");
        ensure!(exports.symlink_metadata()?.is_dir(), "guest filesystem export is not a directory");
        fs::create_dir_all(state_dir)?;
        fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700))?;

        let cgroup_root = PathBuf::from(CGROUP_ROOT);
        let controllers = std::fs::read_to_string(cgroup_root.join("cgroup.controllers")).context("read guest cgroup v2 controllers")?;
        for needed in ["cpu", "memory", "pids"] {
            ensure!(controllers.split_whitespace().any(|available| available == needed),
                "guest cgroup v2 controller {needed} is unavailable");
        }
        std::fs::write(cgroup_root.join("cgroup.subtree_control"), "+cpu +memory +pids")
            .context("enable guest cgroup resource controllers")?;
        let state_root = CrunPods::prepare_execution_dirs(state_dir)?;
        std::fs::create_dir_all(state_dir.join(RETIRED))?;
        let crun = super::find_crun().context("guest crun is unavailable")?;
        Self::from_dirs(state_dir, exports, cgroup_root, state_root, crun)
    }

    fn from_dirs(state_dir: &Path, exports: &Path, cgroup_root: PathBuf, state_root: PathBuf, crun: PathBuf) -> Result<Self> {
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let pods = CrunPods {
            inner: Arc::new(Inner {
                root: state_dir.to_owned(),
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                node_dir: None,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                vm_image_lifecycle: Default::default(),
                cgroup_root,
                inventory: Mutex::new(()),
                watching: Default::default(),
                crun,
                state_root,
                images: None,
                ipam: None,
                cni: None,
                subnet: None,
                mtu: 0,
                node_oom: Default::default(),
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::new(HashMap::new()),
                hostports: tokio::sync::Mutex::new(()),
                apparmor: false,
                #[cfg(test)]
                cni_delete_failures: Mutex::new(0),
            }),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            microvm: None,
        };
        pods.watch_existing_containers()?;
        Ok(Self { pods, exports: exports.to_owned(), operations: tokio::sync::Mutex::new(None) })
    }

    pub(crate) fn runtime(&self) -> &CrunPods {
        &self.pods
    }

    // A launch publishes metadata before the shim starts. An observation in
    // that window would report a false exit and could cause a second attempt
    // during agent adoption. Wait for the whole guest operation to settle.
    pub(crate) async fn inventory(&self) -> Result<Vec<RuntimeContainer>> {
        let _guard = self.operations.lock().await;
        self.pods.list().await
    }

    pub(crate) async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        let _guard = self.operations.lock().await;
        self.pods.inspect(id).await
    }

    pub(crate) async fn run_sandbox(
        &self, id: &str, spec: &SandboxSpec, network: &GuestNetwork, pool: Option<WorkloadPool>,
    ) -> Result<SandboxInfo> {
        validate_id(id)?;
        validate_sandbox(spec)?;
        network.validate()?;
        ensure!(spec.runtime_handler == if network.shared { "microvm-shared" } else { "microvm" }, "guest network mode differs from the sandbox runtime handler");
        let digest = request_digest(json!([spec, network, pool]))?;
        let mut mode = self.operations.lock().await;
        ensure_not_retired(&self.pods.inner.root, id)?;
        GuestMode::configure(&mut mode, &self.pods.inner.cgroup_root, id, &spec.labels[LABEL_POD_UID], network.shared, pool)?;
        let dir = self.pods.sandbox_dir(id);
        let shared_guest_ip = network.shared.then_some(network.address);
        ensure!(self.pods.read_container_meta_strict(id)?.is_none(), "guest sandbox ID {id} already belongs to a container");
        if let Some(old) = self.pods.read_sandbox_meta_strict(id)? {
            check_request(&dir, &digest)?;
            ensure!(old.shared_guest_ip == shared_guest_ip, "shared guest sandbox {id} has inconsistent network metadata");
            if CrunPods::sandbox_running(&old) {
                if let Some(address) = old.shared_guest_ip {
                    ensure!(shared_interface_present(id, address).await?, "shared guest sandbox {id} lost its network interface");
                }
                for volume in &spec.guest_memory_volumes {
                    live_memory_volume(&dir.join(MEMORY_VOLUMES), &volume.name)?;
                }
                return Ok(SandboxInfo { id: id.to_owned(), ip: old.ip, ip_v6: None });
            }
            ensure!(old.ip.is_none(), "guest sandbox {id} has already stopped");
            // Clean up a partial setup before retrying. An interrupted
            // or stopped sandbox can still have container attempts.
            ensure!(self.pods.containers()?.iter().all(|attempt| attempt.sandbox != id),
                "guest sandbox {id} still has container attempts");
            self.remove_sandbox(&old).await?;
        }
        let existing = self.pods.sandboxes()?;
        if network.shared {
            for sandbox in existing {
                let address = sandbox.shared_guest_ip
                    .context("the guest already owns a dedicated Pod sandbox")?;
                ensure!(address != network.address, "a shared guest sandbox already owns address {address}");
                ensure!(sandbox.labels.get(LABEL_POD_UID) != spec.labels.get(LABEL_POD_UID),
                    "the shared guest already owns a sandbox for this Pod UID");
            }
        } else {
            ensure!(existing.is_empty(), "the guest already owns a Pod sandbox");
        }

        let namespace = format!("litek8s-{id}");
        let netns = Path::new(net::NETNS_DIR).join(&namespace);
        let ipc = Path::new(RUN_DIR).join("ipc").join(&namespace);
        let mut meta = {
            let _inventory = self.pods.inner.inventory.lock().unwrap();
            prepare_bundle(&dir, |staging| {
                fs::create_dir(staging.join("shm"))?;
                if !spec.guest_memory_volumes.is_empty() {
                    let volumes = staging.join(MEMORY_VOLUMES);
                    fs::create_dir(&volumes)?;
                    for volume in &spec.guest_memory_volumes {
                        fs::create_dir(volumes.join(&volume.name))?;
                    }
                }
                write_json(&staging.join(REQUEST_DIGEST), &digest)?;
                Ok(SandboxMeta {
                    monitor: super::Monitor::CURRENT,
                    id: id.to_owned(),
                    name: spec.name.clone(),
                    labels: spec.labels.clone(),
                    hostname: spec.hostname.clone(),
                    host_network: false,
                    netns: Some(netns.to_string_lossy().into_owned()),
                    ipc: ipc.to_string_lossy().into_owned(),
                    shared_guest_ip,
                    stopped: true,
                    ..Default::default()
                })
            })?
        };

        let result = async {
            sys::mount_tmpfs(&dir.join("shm"), "mode=1777,size=65536k")?;
            for volume in &spec.guest_memory_volumes {
                let target = dir.join(MEMORY_VOLUMES).join(&volume.name);
                sys::mount_tmpfs_volume(&target, &memory_mount_options(volume))
                    .with_context(|| format!("mount guest memory emptyDir {:?}", volume.name))?;
                // Keep the mount root private for subPath staging. Containers
                // see only the data directory, which inherits the mount's GID.
                let data = target.join("data");
                fs::create_dir(&data)?;
                let mode = if volume.fs_group.is_some() { 0o2777 } else { 0o777 };
                fs::set_permissions(data, fs::Permissions::from_mode(mode))?;
            }
            let required = if network.shared { vec![(IPV6_DEFAULT_DISABLED.to_string(), "1".into())] } else { Vec::new() };
            let defaults = net::default_pod_sysctls(&required);
            sys::create_namespaces(
                Some(netns), ipc, Some("link set lo up\n".into()),
                required, defaults,
            )?;
            network.configure(&namespace).await?;
            if let Some(address) = shared_guest_ip {
                ensure!(shared_interface_present(id, address).await?, "shared guest sandbox {id} has no network interface");
            }
            meta.ip = Some(network.address.to_string());
            CrunPods::pod_files(spec, &dir, meta.ip.as_deref(), &network.gateway.to_string())?;
            meta.stopped = false;
            write_json(&dir.join("meta.json"), &meta)
        }.await;
        if let Err(error) = result {
            self.remove_sandbox(&meta).await.with_context(|| format!("clean up guest sandbox after setup failed: {error:#}"))?;
            return Err(error.context("set up the guest sandbox"));
        }
        Ok(SandboxInfo { id: id.to_owned(), ip: meta.ip, ip_v6: None })
    }

    pub(crate) async fn run_container(
        &self, sandbox: &str, id: &str, spec: &ContainerSpec, image: &spec::ImageConfig, image_id: &str, policy: Option<[u64; 4]>,
    ) -> Result<String> {
        validate_id(sandbox)?;
        validate_id(id)?;
        validate_container(spec)?;
        ensure!(!image_id.is_empty(), "guest container image has no identity");
        let digest = request_digest(json!([sandbox, spec, image, image_id]))?;
        let _guard = self.operations.lock().await;
        ensure_not_retired(&self.pods.inner.root, sandbox)?;
        ensure_not_retired(&self.pods.inner.root, id)?;
        let mut sandbox = self.pods.read_sandbox_meta_strict(sandbox)?.context("guest sandbox not found")?;
        ensure!(CrunPods::sandbox_running(&sandbox), "guest sandbox {} is not running", sandbox.id);
        ensure!(spec.labels.get(LABEL_POD_UID) == sandbox.labels.get(LABEL_POD_UID), "guest container Pod UID differs from its sandbox");
        ensure!(self.pods.read_sandbox_meta_strict(id)?.is_none(), "guest container ID {id} already belongs to a sandbox");
        let sandbox_dir = self.pods.sandbox_dir(&sandbox.id);
        let launch_spec = if sandbox.shared_guest_ip.is_some() {
            Cow::Owned(shared_container_spec(spec)?)
        } else {
            Cow::Borrowed(spec)
        };
        let spec = launch_spec.as_ref();
        let dir = self.pods.container_dir(id);
        if let Some(meta) = self.pods.read_container_meta_strict(id)? {
            check_request(&dir, &digest)?;
            ensure!(meta.image_id == image_id && meta.labels == spec.labels, "conflicting guest container attempt {id}");
            if !meta.monitor.legacy() {
                let owner = super::monitor_lifecycle::container(&dir, &meta)?.context("missing guest monitor owner")?;
                self.pods.watch_owner(meta, Some(owner))?;
            }
            return Ok(id.to_owned());
        }

        let pid = if spec.share_process_namespace {
            spec::PidNamespace::Shared(self.pods.shared_pid_namespace(&mut sandbox).await?)
        } else {
            spec::PidNamespace::New
        };
        let attempt = format!("{}/{id}", sandbox.id);
        let memory_volumes = sandbox_dir.join(MEMORY_VOLUMES);
        self.pods.launch_container(id, spec, Some(&sandbox), policy, |dir| {
            write_json(&dir.join(REQUEST_DIGEST), &digest)?;
            attachment::prepare(dir, spec)?;
            let root = beneath::open(&self.exports, &format!("{attempt}/rootfs"), false)
                .context("open the exported guest container root filesystem")?;
            ensure!(root.is_dir, "the exported container root filesystem is not a directory");
            std::fs::create_dir(dir.join("rootfs"))?;
            sys::bind_fd(&root.fd, &dir.join("rootfs"))?;
            let retained = super::logs::RETAINED;
            let logs = beneath::open(&self.exports, &format!("{attempt}/{retained}"), false)
                .context("open the guest log export")?;
            ensure!(logs.is_dir, "the guest log export is not a directory");
            std::fs::create_dir(dir.join(retained))?;
            sys::bind_fd(&logs.fd, &dir.join(retained))?;
            self.pods.configure_container(
                ContainerBundle { id, dir, sandbox: &sandbox, spec, pid, image, image_id },
                || self.pin_mounts(dir, &attempt, &memory_volumes, spec),
            )
        }, |_| Ok(())).await
    }

    fn pin_mounts(&self, dir: &Path, attempt: &str, memory_volumes: &Path, spec: &ContainerSpec) -> Result<Vec<spec::ResolvedMount>> {
        spec.mounts.iter().enumerate().map(|(index, mount)| {
            let (opened, kind) = match &mount.source {
                MountSource::Bind(relative) => {
                    let opened = beneath::open(&self.exports, &format!("{attempt}/{relative}"), false)
                        .with_context(|| format!("open guest mount export {relative:?}"))?;
                    (Some(opened), spec::MountKind::Bind)
                }
                MountSource::GuestMemory { name, subpath } => {
                    let volume = live_memory_volume(memory_volumes, name)?;
                    let metadata = fs::metadata(&volume)?;
                    let gid = (metadata.mode() & 0o2000 != 0).then(|| metadata.gid());
                    let opened = beneath::open_scoped(&volume.join("data"), subpath.as_deref().unwrap_or_default(), Some(&volume), gid)
                        .with_context(|| format!("open guest memory emptyDir {name:?}"))?;
                    (Some(opened), spec::MountKind::GuestMemory)
                }
                MountSource::Tmpfs => (None, spec::MountKind::Tmpfs),
                _ => bail!("unsupported guest volume source"),
            };
            let source = match opened {
                Some(opened) => {
                    let target = subpath::target(dir, index);
                    fs::create_dir_all(target.parent().context("missing mount slot directory")?)?;
                    if opened.is_dir {
                        fs::create_dir(&target)?;
                    } else {
                        let file = File::from(opened.fd.try_clone()?);
                        ensure!(file.metadata()?.is_file(), "guest mount at {:?} is not a regular file", mount.target);
                        File::create_new(&target)?;
                    }
                    sys::bind_fd(&opened.fd, &target)?;
                    target.to_string_lossy().into_owned()
                }
                None => String::new(),
            };
            Ok(spec::ResolvedMount { source, target: mount.target.clone(), kind, read_only: mount.read_only, propagation: Propagation::Private })
        }).collect()
    }

    pub(crate) async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        validate_id(id)?;
        let _guard = self.operations.lock().await;
        if let Some(sandbox) = self.pods.read_sandbox_meta_strict(id)? {
            for attempt in self.pods.containers()?.into_iter().filter(|attempt| attempt.sandbox == id) {
                self.pods.stop(&attempt.id, grace).await?;
            }
            remove_shared_interface(&sandbox).await?;
            self.pods.stop(id, grace).await?;
            return self.check_sandbox_unmounted(&sandbox);
        }
        // An attempt ID names a single cgroup for the guest lifetime. A
        // retry can observe that attempt or its tombstone, never a new
        // workload. Let a forced stop supersede a long TERM wait and keep
        // other members inspectable while the first caller waits.
        drop(_guard);
        self.pods.stop(id, grace).await
    }

    pub(crate) async fn remove(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        let _guard = self.operations.lock().await;
        self.retire(id)?;
        if let Some(sandbox) = self.pods.read_sandbox_meta_strict(id)? {
            for attempt in self.pods.containers()?.into_iter().filter(|attempt| attempt.sandbox == id) {
                self.retire(&attempt.id)?;
                self.pods.remove(&attempt.id).await?;
            }
            return self.remove_sandbox(&sandbox).await;
        }
        self.pods.remove(id).await
    }

    fn retire(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        let path = self.pods.inner.root.join(RETIRED).join(id);
        if !path.try_exists()? {
            write_json(&path, &true)?;
        }
        Ok(())
    }

    fn check_sandbox_unmounted(&self, meta: &SandboxMeta) -> Result<()> {
        ensure!(
            meta.netns.as_ref().is_none_or(|path| !sys::is_ns_file(Path::new(path)))
                && !sys::is_ns_file(Path::new(&meta.ipc))
                && !sys::is_mount_point(&self.pods.sandbox_dir(&meta.id).join("shm")),
            "guest sandbox {} still has namespace or shared memory mounts",
            meta.id
        );
        Ok(())
    }

    async fn remove_sandbox(&self, meta: &SandboxMeta) -> Result<()> {
        let id = &meta.id;
        remove_shared_interface(meta).await?;
        self.pods.stop(id, Duration::ZERO).await?;
        self.check_sandbox_unmounted(meta)?;
        unmount_memory_volumes(&self.pods.sandbox_dir(id).join(MEMORY_VOLUMES))?;
        self.pods.remove(id).await?;
        ensure!(!self.pods.sandbox_dir(id).try_exists()?, "guest sandbox {id} is still present after removal");
        Ok(())
    }
}

async fn remove_shared_interface(meta: &SandboxMeta) -> Result<()> {
    let id = &meta.id;
    if let Some(address) = meta.shared_guest_ip
        && shared_interface_present(id, address).await?
    {
        run_quiet("ip", &["-n", &format!("litek8s-{id}"), "link", "delete", "dev", SHARED_IFACE], None).await
            .context("remove the shared guest Pod interface")?;
    }
    Ok(())
}

fn shared_link_mac(address: Ipv4Addr) -> String {
    let [a, b, c, d] = address.octets();
    format!("02:4c:{a:02x}:{b:02x}:{c:02x}:{d:02x}")
}

async fn shared_interface_present(id: &str, address: Ipv4Addr) -> Result<bool> {
    validate_id(id)?;
    let namespace = format!("litek8s-{id}");
    if !sys::is_ns_file(&Path::new(net::NETNS_DIR).join(&namespace)) {
        return Ok(false);
    }
    let output = tokio::process::Command::new("ip").args(["-j", "-d", "-n", &namespace, "link", "show"]).output().await?;
    ensure!(output.status.success(), "list shared guest Pod interfaces: {}", String::from_utf8_lossy(&output.stderr).trim());
    let links: Vec<Value> = serde_json::from_slice(&output.stdout).context("decode shared guest Pod interfaces")?;
    check_shared_interface(&links, id, address)
}

fn check_shared_interface(links: &[Value], id: &str, address: Ipv4Addr) -> Result<bool> {
    let Some(link) = links.iter().find(|link| link["ifname"] == SHARED_IFACE) else { return Ok(false) };
    ensure!(link["address"].as_str() == Some(shared_link_mac(address).as_str())
        && link["linkinfo"]["info_kind"] == "macvlan"
        && link["linkinfo"]["info_data"]["mode"] == "vepa",
        "guest sandbox {id} has an unexpected shared network interface");
    Ok(true)
}

fn shared_container_spec(spec: &ContainerSpec) -> Result<ContainerSpec> {
    for capability in &spec.cap_add {
        let name = capability.to_ascii_uppercase();
        let name = name.strip_prefix("CAP_").unwrap_or(&name);
        ensure!(name != "NET_RAW" && spec::DEFAULT_CAPS.iter().any(|cap| cap.strip_prefix("CAP_") == Some(name)),
            "shared microVM containers do not support adding capability {capability:?}");
    }
    let mut spec = spec.clone();
    spec.cap_drop.push("NET_RAW".into());
    Ok(spec)
}

pub(super) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.len() == 32 && id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "invalid guest object ID {id:?}"
    );
    Ok(())
}

fn ensure_not_retired(root: &Path, id: &str) -> Result<()> {
    ensure!(!root.join(RETIRED).join(id).try_exists()?, "guest operation ID {id} has already been retired");
    Ok(())
}

fn validate_sandbox(spec: &SandboxSpec) -> Result<()> {
    ensure!(!spec.host_network, "guest sandbox does not support spec.hostNetwork");
    ensure!(!spec.host_pid, "guest sandbox does not support spec.hostPID");
    ensure!(!spec.host_ipc, "guest sandbox does not support spec.hostIPC");
    ensure!(!spec.privileged, "guest sandbox does not support privileged containers");
    ensure!(spec.sysctls.is_empty(), "guest sandbox does not support custom sysctls");
    ensure!(spec.mounts.is_empty(), "guest sandbox volumes must be prepared by the host");
    validate_memory_volumes(&spec.guest_memory_volumes)?;
    let uid = spec.labels.get(LABEL_POD_UID).context("guest sandbox requires a Pod UID")?;
    ensure!(
        !uid.is_empty() && uid.len() <= 64 && uid.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "invalid Pod UID for guest sandbox"
    );
    ensure!(spec.labels.get(LABEL_ROLE).is_some_and(|role| role == "sandbox"), "guest sandbox requires a sandbox role");
    Ok(())
}

fn validate_memory_volumes(volumes: &[GuestMemoryVolume]) -> Result<()> {
    let mut names = HashSet::new();
    for volume in volumes {
        validate_memory_volume_name(&volume.name)?;
        ensure!(names.insert(volume.name.as_str()), "duplicate guest memory emptyDir {:?}", volume.name);
        ensure!(volume.size_bytes > 0, "guest memory emptyDir {:?} requires a positive size", volume.name);
    }
    Ok(())
}

fn validate_memory_volume_name(name: &str) -> Result<()> {
    ensure!(crate::kube::cel::lib::is_dns1123_label(name).is_empty(), "invalid guest memory emptyDir name {name:?}");
    Ok(())
}

fn memory_mount_options(volume: &GuestMemoryVolume) -> String {
    match volume.fs_group {
        Some(gid) => format!("size={},mode=2700,gid={gid}", volume.size_bytes),
        None => format!("size={},mode=0700", volume.size_bytes),
    }
}

fn live_memory_volume(volumes: &Path, name: &str) -> Result<PathBuf> {
    validate_memory_volume_name(name)?;
    let path = volumes.join(name);
    ensure!(path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) && sys::is_mount_point(&path),
        "guest memory emptyDir {name:?} is not mounted");
    Ok(path)
}

fn unmount_memory_volumes(volumes: &Path) -> Result<()> {
    if !volumes.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(volumes)? {
        let entry = entry?;
        let name = entry.file_name();
        validate_memory_volume_name(name.to_str().context("non-UTF-8 guest memory emptyDir name")?)?;
        ensure!(entry.file_type()?.is_dir(), "invalid guest memory emptyDir mount target {name:?}");
        sys::unmount_image_volume(&entry.path()).with_context(|| format!("unmount guest memory emptyDir {name:?}"))?;
    }
    Ok(())
}

fn valid_export_slot(source: &str) -> bool {
    let Some(slot) = source.strip_prefix("mounts/") else { return false };
    !slot.is_empty() && slot.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn validate_container(spec: &ContainerSpec) -> Result<()> {
    ensure!(!spec.host_pid, "guest container does not support spec.hostPID");
    ensure!(!spec.privileged, "guest container does not support securityContext.privileged");
    ensure!(spec.block_devices.is_empty() && spec.cdi_devices.is_empty() && spec.devices.is_empty(),
        "guest container does not support device passthrough");
    ensure!(spec.sysctls.is_empty(), "guest container does not support custom sysctls");
    ensure!(spec.apparmor_profile.is_none(), "guest container does not support AppArmor profiles");
    ensure!(spec.labels.get(LABEL_ROLE).is_some_and(|role| role == "container" || role == "init"),
        "guest attempt requires a container or init role");
    for mount in &spec.mounts {
        let path = Path::new(&mount.target);
        ensure!(path.is_absolute() && path != Path::new("/") && !path.components().any(|c| c == Component::ParentDir),
            "invalid guest volume mount target {:?}", mount.target);
        ensure!(mount.propagation == Propagation::Private, "guest volume does not support mount propagation at {:?}", mount.target);
        match &mount.source {
            MountSource::Tmpfs => {}
            MountSource::Bind(source) if valid_export_slot(source) => {}
            MountSource::GuestMemory { name, subpath } => {
                validate_memory_volume_name(name)?;
                if let Some(subpath) = subpath {
                    ensure!(!subpath.starts_with('/') && !subpath.contains('\0') && !subpath.split('/').any(|part| part == ".."),
                        "invalid guest memory emptyDir subPath {subpath:?}");
                }
            }
            _ => bail!("guest volume at {:?} requires a scoped export slot or guest memory", mount.target),
        }
    }
    Ok(())
}

fn request_digest(mut request: Value) -> Result<String> {
    request.sort_all_objects();
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&request)?)))
}

fn check_request(dir: &Path, request: &str) -> Result<()> {
    let existing: Option<String> = read_json(&dir.join(REQUEST_DIGEST));
    ensure!(existing.as_deref() == Some(request), "guest operation ID was already used for a different request");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::runtime::MountSpec;

    #[test]
    fn shared_microvm_shims_stay_outside_the_workload_pool() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("containers"))?;
        fs::create_dir(root.join("sandboxes"))?;
        let cgroups = root.join("cgroups");
        let guest = GuestCrun::from_dirs(root, root, cgroups.clone(), root.join("state"), root.join("crun"))?;
        let mut sandbox = SandboxMeta::default();
        assert_eq!(guest.pods.shim_cgroup(None), cgroups.join("litek8s/shims"));
        assert_eq!(guest.pods.shim_cgroup(Some(&sandbox)), cgroups.join("litek8s/shims"));
        sandbox.shared_guest_ip = Some(Ipv4Addr::new(10, 42, 0, 2));
        assert_eq!(guest.pods.shim_cgroup(Some(&sandbox)), cgroups.join("litek8s-shims"));
        Ok(())
    }

    #[tokio::test]
    async fn guest_inventory_and_inspection_wait_for_inflight_launch() -> Result<()> {
        use futures_util::FutureExt;

        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("containers"))?;
        fs::create_dir(root.join("sandboxes"))?;
        let guest = GuestCrun::from_dirs(root, root, root.join("cgroups"), root.join("state"), root.join("crun"))?;
        let launch = guest.operations.lock().await;
        let inventory = guest.inventory();
        let inspection = guest.inspect("0123456789abcdef0123456789abcdef");
        tokio::pin!(inventory, inspection);
        assert!(inventory.as_mut().now_or_never().is_none());
        assert!(inspection.as_mut().now_or_never().is_none());
        drop(launch);
        assert!(inventory.await?.is_empty());
        assert!(inspection.await?.is_none());
        Ok(())
    }

    #[test]
    fn guest_rejects_paths_that_escape_attempt_exports() {
        let mut spec = ContainerSpec {
            labels: HashMap::from([(LABEL_ROLE.into(), "container".into())]),
            mounts: vec![MountSpec { source: MountSource::Bind("mounts/0".into()), target: "/data".into(),
                read_only: true, propagation: Propagation::Private }],
            ..Default::default()
        };
        validate_container(&spec).unwrap();
        for source in ["/etc", "mounts/../rootfs", "mounts//a", "mounts/0/subdir", "rootfs", "mounts/."] {
            spec.mounts[0].source = MountSource::Bind(source.into());
            assert!(validate_container(&spec).is_err(), "{source}");
        }
        spec.mounts[0].source = MountSource::Tmpfs;
        validate_container(&spec).unwrap();
        spec.mounts[0].propagation = Propagation::Bidirectional;
        assert!(validate_container(&spec).is_err());
        spec.mounts[0].propagation = Propagation::Private;
        spec.mounts[0].target = "/data/../guest".into();
        assert!(validate_container(&spec).is_err());
    }

    #[test]
    fn guest_memory_empty_dir_declarations_and_references_are_scoped() -> Result<()> {
        let volume = GuestMemoryVolume { name: "scratch".into(), size_bytes: 4_194_304, fs_group: Some(123) };
        validate_memory_volumes(std::slice::from_ref(&volume))?;
        assert_eq!(memory_mount_options(&volume), "size=4194304,mode=2700,gid=123");
        assert!(validate_memory_volumes(&[volume.clone(), volume.clone()]).is_err());
        assert!(validate_memory_volumes(&[GuestMemoryVolume { size_bytes: 0, ..volume }]).is_err());
        let mut spec = ContainerSpec {
            labels: HashMap::from([(LABEL_ROLE.into(), "init".into())]),
            mounts: vec![MountSpec { source: MountSource::GuestMemory { name: "scratch".into(), subpath: Some("files/log".into()) },
                target: "/data".into(), read_only: true, propagation: Propagation::Private }],
            ..Default::default()
        };
        validate_container(&spec)?;
        for (name, subpath) in [("../scratch", "ok"), ("scratch", "../file"), ("scratch", "/absolute"), ("scratch", "a\0b")] {
            spec.mounts[0].source = MountSource::GuestMemory { name: name.into(), subpath: Some(subpath.into()) };
            assert!(validate_container(&spec).is_err(), "{name:?}, {subpath:?}");
        }
        let volumes = tempfile::tempdir()?;
        fs::create_dir(volumes.path().join("scratch"))?;
        assert!(live_memory_volume(volumes.path(), "scratch").is_err(), "stale mountpoints must fail closed");
        Ok(())
    }

    #[test]
    fn guest_network_requires_a_safe_interface_and_on_link_addresses() {
        let mut network = GuestNetwork {
            iface: "eth0".into(),
            address: "10.42.0.2".parse().unwrap(),
            prefix_len: 24,
            gateway: "10.42.0.1".parse().unwrap(),
            mtu: 1420,
            shared: false,
        };
        network.validate().unwrap();
        assert!(network.commands().contains("addr replace 10.42.0.2/24 dev eth0"));
        assert!(network.commands().contains("route replace default via 10.42.0.1 dev eth0"));
        network.iface = "eth0\nlink set lo down".into();
        assert!(network.validate().is_err());
        network.iface = "eth0".into();
        network.gateway = "10.42.1.1".parse().unwrap();
        assert!(network.validate().is_err());
    }

    #[test]
    fn shared_guest_network_is_opt_in_and_scopes_each_vepa_link() -> Result<()> {
        let input = json!({"iface": "uplink", "address": "10.42.0.2", "prefix_len": 24, "gateway": "10.42.0.1", "mtu": 1420});
        let mut network: GuestNetwork = serde_json::from_value(input.clone())?;
        assert!(!network.shared);
        assert_eq!(serde_json::to_value(&network)?, input);
        assert!(network.commands().contains("addr replace 10.42.0.2/24 dev uplink"));

        network.shared = true;
        assert_eq!(serde_json::to_value(&network)?["shared"], true);
        assert!(network.commands().contains("addr replace 10.42.0.2/24 dev eth0"));
        assert!(!network.commands().contains("uplink"));
        let id = "0123456789abcdef0123456789abcdef";
        let mac = shared_link_mac(network.address);
        assert_eq!(mac, "02:4c:0a:2a:00:02");
        let namespace = format!("litek8s-{id}");
        assert_eq!(network.shared_link_args(&namespace, &mac),
            ["link", "add", "link", "uplink", "name", "eth0", "netns", &namespace,
                "address", &mac, "type", "macvlan", "mode", "vepa"]);

        let mut link = json!({"ifname": "eth0", "address": mac,
            "linkinfo": {"info_kind": "macvlan", "info_data": {"mode": "vepa"}}});
        assert!(!check_shared_interface(&[json!({"ifname": "lo"})], id, network.address)?);
        assert!(check_shared_interface(&[link.clone()], id, network.address)?);
        assert!(check_shared_interface(&[link.clone()], id, "10.42.0.3".parse()?).is_err());
        link["linkinfo"]["info_data"]["mode"] = json!("bridge");
        assert!(check_shared_interface(&[link], id, network.address).is_err());
        Ok(())
    }

    #[test]
    fn shared_guest_drops_raw_networking_and_rejects_privileged_capabilities() -> Result<()> {
        let mut spec = ContainerSpec { cap_add: vec!["NET_BIND_SERVICE".into()], ..Default::default() };
        let shared = shared_container_spec(&spec)?;
        assert_eq!(shared.cap_add, ["NET_BIND_SERVICE"]);
        assert_eq!(shared.cap_drop, ["NET_RAW"]);
        assert!(spec.cap_drop.is_empty());

        for cap in ["NET_ADMIN", "NET_RAW", "cap_net_raw", "CAP_SYS_ADMIN", "SYS_MODULE", "ALL"] {
            spec.cap_add = vec![cap.into()];
            assert!(shared_container_spec(&spec).is_err(), "{cap}");
        }
        Ok(())
    }

    #[test]
    fn guest_attempt_retries_require_the_recorded_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let first = request_digest(json!({"a": "app", "b": "spec"}))?;
        let retry = request_digest(json!({"b": "spec", "a": "app"}))?;
        let other = request_digest(json!({"a": "app", "b": "other-spec"}))?;
        assert!(check_request(dir.path(), &first).is_err());
        write_json(&dir.path().join(REQUEST_DIGEST), &first)?;
        check_request(dir.path(), &retry)?;
        assert!(check_request(dir.path(), &other).is_err());
        let id = "0123456789abcdef0123456789abcdef";
        validate_id(id)?;
        ensure_not_retired(dir.path(), id)?;
        std::fs::create_dir(dir.path().join(RETIRED))?;
        write_json(&dir.path().join(RETIRED).join(id), &true)?;
        assert!(ensure_not_retired(dir.path(), id).is_err());
        assert!(validate_id("../rootfs").is_err());
        Ok(())
    }
}
