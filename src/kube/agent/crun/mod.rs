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
pub(crate) mod image;
pub(crate) mod logs;
pub(crate) mod net;
pub(crate) mod shim;
pub(crate) mod spec;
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
    ByteStream, ContainerInfo, ContainerSpec, ExecSession, LABEL_POD_UID, LABEL_TMPFS, LogOptions, MachineInfo, MountSource, PodRuntime, RuntimeContainer,
    SandboxInfo, SandboxSpec,
};

const RUN_DIR: &str = "/run/litek8s";
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ContainerMeta {
    id: String,
    name: String,
    labels: HashMap<String, String>,
    sandbox: String,
    image_id: String,
    /// cgroup path relative to the cgroup root.
    cgroup: String,
    /// The process spec, reused for exec.
    process: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SandboxMeta {
    id: String,
    name: String,
    labels: HashMap<String, String>,
    hostname: String,
    ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ip_v6: Option<String>,
    host_network: bool,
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
    exit_code: i64,
    finished_at: String,
    #[serde(default)]
    oom_killed: bool,
}

struct Exec {
    code: watch::Receiver<Option<i64>>,
    pty: Option<Arc<tokio::io::unix::AsyncFd<OwnedFd>>>,
}

struct Inner {
    root: PathBuf,
    cgroup_root: PathBuf,
    crun: PathBuf,
    state_root: PathBuf,
    images: Arc<image::ImageStore>,
    ipam: Option<Mutex<net::Ipam>>,
    cni: Option<cni::Network>,
    subnet: net::Subnet,
    /// MTU of pod interfaces (lower on the WireGuard overlay).
    mtu: u32,
    exits_tx: mpsc::UnboundedSender<String>,
    exits_rx: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    execs: Mutex<HashMap<String, Exec>>,
    /// Serializes changes to the hostPort chain.
    hostports: tokio::sync::Mutex<()>,
    /// The default AppArmor profile is loaded on this node.
    apparmor: bool,
}

#[derive(Clone)]
pub struct CrunPods {
    inner: Arc<Inner>,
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

const STAGED_BUNDLE_PREFIX: &str = ".creating-";

fn is_staged_bundle(entry: &std::fs::DirEntry) -> Result<bool> {
    Ok(entry.file_name().as_encoded_bytes().starts_with(STAGED_BUNDLE_PREFIX.as_bytes())
        && entry.file_type()?.is_dir())
}

fn runtime_records<T: serde::de::DeserializeOwned>(root: &Path) -> Result<Vec<T>> {
    let mut records = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !is_staged_bundle(&entry)? && let Some(record) = read_runtime_meta(&entry.path())? {
            records.push(record);
        }
    }
    Ok(records)
}

fn discard_staged_bundle(directory: &Path) -> Result<()> {
    let rootfs = directory.join("rootfs");
    sys::unmount(&rootfs);
    anyhow::ensure!(!sys::is_mount_point(&rootfs), "staged rootfs is still mounted: {}", rootfs.display());
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

fn prepare_bundle<T: Serialize>(directory: &Path, prepare: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let parent = directory.parent().context("runtime bundle must have a parent directory")?;
    let staging = tempfile::Builder::new().prefix(STAGED_BUNDLE_PREFIX).tempdir_in(parent)?.keep();
    let result = (|| {
        let meta = prepare(&staging)?;
        write_json(&staging.join("meta.json"), &meta)?;
        std::fs::rename(&staging, directory)?;
        if let Err(error) = File::open(parent).and_then(|file| file.sync_all()) {
            let _ = discard_staged_bundle(directory);
            return Err(error.into());
        }
        Ok(meta)
    })();
    if result.is_err() && staging.exists() {
        let _ = discard_staged_bundle(&staging);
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

fn pid_alive(pid: i32, marker: &str) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| String::from_utf8_lossy(&c).contains(marker))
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
    pub(super) async fn new(node_dir: &Path, pod_cidr: &str, cluster_cidr: &str, mtu: u32, cni: Option<cni::Network>) -> Result<Self> {
        available().map_err(anyhow::Error::msg)?;
        let root = node_dir.join("crun");
        for d in ["containers", "sandboxes", "volumes"] {
            let directory = root.join(d);
            std::fs::create_dir_all(&directory)?;
            if d != "volumes" {
                for entry in std::fs::read_dir(directory)? {
                    let entry = entry?;
                    if is_staged_bundle(&entry)? {
                        discard_staged_bundle(&entry.path())?;
                    }
                }
            }
        }
        let run = PathBuf::from(RUN_DIR);
        for d in ["crun", "console"] {
            std::fs::create_dir_all(run.join(d))?;
        }
        sys::ensure_shared_dir(Path::new(net::NETNS_DIR))?;
        sys::ensure_shared_dir(&run.join("ipc"))?;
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
            run_quiet("iptables-restore", &["--noflush"], Some(&net::base_rules(&subnet, &cluster, legacy_netpol))).await?;
            run_quiet("sh", &["-c", crate::kube::agent::netpol::HOOKS], None).await?;
            run_quiet("sh", &["-c", net::HOOKS], None).await?;
            Some(Mutex::new(net::Ipam::open(&root.join("ipam"), subnet)?))
        };
        let _ = std::fs::write("/proc/sys/net/ipv4/ip_forward", "1");
        let apparmor = apparmor::load(&root).await;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let pods = Self {
            inner: Arc::new(Inner {
                crun: find_crun().context("crun not found")?,
                cgroup_root: PathBuf::from(CGROUP_ROOT),
                state_root: run.join("crun"),
                images: Arc::new(image::ImageStore::open(&root.join("images"))?),
                ipam,
                cni,
                subnet,
                mtu,
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::new(HashMap::new()),
                hostports: tokio::sync::Mutex::new(()),
                apparmor,
                root,
            }),
        };
        if let Some(ipam) = &pods.inner.ipam {
            let live: HashSet<String> = pods.sandboxes()?.into_iter().map(|s| s.id).collect();
            ipam.lock().unwrap().release_unless(&live);
        }
        for meta in pods.containers()? {
            if let Some(pid) = pods.shim_pid(&meta.id) {
                pods.watch_exit(meta.id.clone(), pid, pods.cgroup_dir(&meta.cgroup));
            } else if adopt_cgroup_watch(pods.container_running(&meta)) {
                // The shim is gone. A populated cgroup still holds the workload,
                // and a failed read is not proof it stopped. Install the watcher
                // either way so a later successful list can still observe the exit.
                pods.watch_cgroup(meta.id.clone(), pods.cgroup_dir(&meta.cgroup));
            }
        }
        if pods.inner.cni.is_none() {
            let _ = pods.sync_hostports().await;
        }
        let gc = pods.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(600)).await;
                gc.gc().await;
            }
        });
        Ok(pods)
    }

    /// The node's image store (shared with the Docker API, see `crate::docker`).
    pub(crate) fn image_store(&self) -> Arc<image::ImageStore> {
        self.inner.images.clone()
    }

    /// Where image archives are staged before [`Self::import_images`].
    pub fn image_staging_dir(&self) -> PathBuf {
        self.inner.images.staging_dir()
    }

    /// Import the images of a `docker save`/OCI archive into the store.
    pub async fn import_images(&self, archive: PathBuf) -> Result<Vec<String>> {
        let pods = self.clone();
        tokio::task::spawn_blocking(move || pods.inner.images.import_archive(&archive)).await?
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
        runtime_records(&self.inner.root.join("containers"))
    }

    fn sandboxes(&self) -> Result<Vec<SandboxMeta>> {
        runtime_records(&self.inner.root.join("sandboxes"))
    }

    /// The shim's pid while it (and so the container) is running.
    fn shim_pid(&self, id: &str) -> Option<i32> {
        let dir = self.container_dir(id);
        if dir.join("exit.json").exists() {
            return None;
        }
        let pid: i32 = std::fs::read_to_string(dir.join("shim.pid")).ok()?.trim().parse().ok()?;
        pid_alive(pid, id).then_some(pid)
    }

    fn sandbox_running(meta: &SandboxMeta) -> bool {
        !meta.stopped
            && meta.cni.as_ref().is_none_or(|attachment| attachment.complete && meta.ip.is_some())
            && meta.netns.as_ref().is_none_or(|n| sys::is_ns_file(Path::new(n)))
            && sys::is_ns_file(Path::new(&meta.ipc))
            && meta.pause_pid.is_none_or(|p| pid_alive(p, "crun-pause"))
    }

    /// The pod's shared PID namespace, holding it with a `crun-pause`
    /// process the first time a container asks for it.
    async fn shared_pid_namespace(&self, meta: &mut SandboxMeta) -> Result<String> {
        if let Some(pid) = meta.pause_pid.filter(|p| pid_alive(*p, "crun-pause")) {
            return Ok(format!("/proc/{pid}/ns/pid"));
        }
        let out = tokio::process::Command::new(if cfg!(target_os = "linux") { "/proc/self/exe" } else { "litek8s" })
            .arg0("litek8s")
            .arg("crun-pause")
            .arg("--shim-cgroup")
            .arg(self.cgroup_dir("/litek8s/shims"))
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
            .await
            .context("failed to start the pod's PID namespace holder")?;
        let pid: i32 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .with_context(|| format!("crun-pause failed: {}", String::from_utf8_lossy(&out.stderr).trim()))?;
        meta.pause_pid = Some(pid);
        write_json(&self.sandbox_dir(&meta.id).join("meta.json"), meta)?;
        Ok(format!("/proc/{pid}/ns/pid"))
    }

    /// Tell the agent when an adopted workload's cgroup becomes empty.
    fn watch_cgroup(&self, id: String, cgroup: PathBuf) {
        let tx = self.inner.exits_tx.clone();
        tokio::spawn(async move {
            loop {
                match cgroup_populated(&cgroup) {
                    Ok(false) => {
                        let _ = tx.send(id);
                        break;
                    }
                    Ok(true) | Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
        });
    }

    /// Tell the agent when the shim is gone and its workload cgroup is empty.
    /// A dead shim with processes still in the cgroup is not an exit.
    fn watch_exit(&self, id: String, pid: i32, cgroup: PathBuf) {
        let tx = self.inner.exits_tx.clone();
        #[cfg(target_os = "linux")]
        {
            match sys::pidfd_open(pid) {
                Ok(fd) => {
                    tokio::spawn(async move {
                        if let Ok(afd) = tokio::io::unix::AsyncFd::with_interest(fd, tokio::io::Interest::READABLE) {
                            let _ = afd.readable().await;
                        }
                        wait_until_cgroup_clear(cgroup).await;
                        let _ = tx.send(id);
                    });
                }
                Err(_) => {
                    tokio::spawn(async move {
                        wait_until_cgroup_clear(cgroup).await;
                        let _ = tx.send(id);
                    });
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            tokio::spawn(async move {
                wait_until_cgroup_clear(cgroup).await;
                let _ = tx.send(id);
            });
        }
    }

    async fn crun(&self, args: &[&str]) -> Result<()> {
        let root = self.inner.state_root.to_string_lossy().to_string();
        let mut all = vec!["--root", root.as_str()];
        all.extend_from_slice(args);
        run_quiet(&self.inner.crun.to_string_lossy(), &all, None).await
    }

    fn container_running(&self, meta: &ContainerMeta) -> Result<bool> {
        if self.shim_pid(&meta.id).is_some() {
            return Ok(true);
        }
        // A dead shim can leave the workload (or its descendants) running.
        cgroup_populated(&self.cgroup_dir(&meta.cgroup))
    }

    async fn wait_stopped(&self, meta: &ContainerMeta, timeout: Duration) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if !self.container_running(meta)? {
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Reload the hostPort chain from the running sandboxes.
    async fn sync_hostports(&self) -> Result<()> {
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
        run_quiet("iptables-restore", &["--noflush"], Some(&net::hostport_rules(&ports))).await
    }

    /// Release what a sandbox holds on the node (namespaces, address,
    /// shared memory); its directory stays until it is removed.
    async fn stop_sandbox(&self, meta: &mut SandboxMeta) -> Result<()> {
        if let Some(pid) = meta.pause_pid.take().filter(|p| pid_alive(*p, "crun-pause")) {
            // Ends the shared PID namespace (and anything left in it).
            // SAFETY: signalling a process we started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        if let Some(attachment) = &meta.cni {
            meta.stopped = true;
            write_json(&self.sandbox_dir(&meta.id).join("meta.json"), meta)?;
            attachment.delete().await?;
            meta.cni = None;
        }
        if let Some(n) = &meta.netns {
            sys::remove_ns_file(Path::new(n));
        }
        sys::remove_ns_file(Path::new(&meta.ipc));
        sys::unmount(&self.sandbox_dir(&meta.id).join("shm"));
        if let Some(ipam) = &self.inner.ipam {
            ipam.lock().unwrap().release(&meta.id);
        }
        let had_ports = !meta.host_ports.is_empty() && !meta.stopped;
        meta.stopped = true;
        let _ = write_json(&self.sandbox_dir(&meta.id).join("meta.json"), meta);
        if had_ports && self.inner.cni.is_none() {
            let _ = self.sync_hostports().await;
        }
        Ok(())
    }

    fn gateway_ip(&self) -> String {
        match &self.inner.cni {
            Some(network) => network.host_ip().to_owned(),
            None => self.inner.subnet.gateway().to_string(),
        }
    }

    fn pod_files(&self, spec: &SandboxSpec, dir: &Path, ip: Option<&str>) -> Result<()> {
        let gateway = self.gateway_ip();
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
                let addr = if addr == "host-gateway" { gateway.as_str() } else { addr };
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

    async fn gc(&self) {
        let Ok(containers) = self.containers() else { return };
        let in_use: HashSet<String> = containers
            .into_iter()
            .filter_map(|m| m.image_id.split_once('@').map(|(_, d)| d.to_string()))
            .collect();
        let pods = self.clone();
        let _ = tokio::task::spawn_blocking(move || pods.inner.images.gc(&in_use)).await;
    }

    /// The image config a container runs with.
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
                MountSource::HostPath { path, subpath, .. } => {
                    let source = match subpath {
                        Some(_) => subpath::target(bundle, index).to_string_lossy().into_owned(),
                        None => path.clone(),
                    };
                    (source, spec::MountKind::Bind)
                }
                MountSource::ExistingBind(path) => {
                    std::fs::metadata(path).with_context(|| format!("device plugin bind source {path}"))?;
                    (path.clone(), spec::MountKind::Bind)
                }
                MountSource::Volume { name, subpath } => {
                    let mut dir = self.volume_dir(name);
                    if let Some(sub) = subpath.as_deref().filter(|s| !s.is_empty()) {
                        if sub.split('/').any(|seg| seg == "..") {
                            bail!("invalid subPath {sub}");
                        }
                        dir = dir.join(sub);
                    }
                    std::fs::create_dir_all(&dir)?;
                    (dir.to_string_lossy().to_string(), spec::MountKind::Bind)
                }
                MountSource::Tmpfs => (String::new(), spec::MountKind::Tmpfs),
            };
            out.push(spec::ResolvedMount { source, target: m.target.clone(), kind, read_only: m.read_only, propagation: m.propagation });
        }
        Ok(out)
    }

    fn create_container(&self, id: &str, dir: &Path, sandbox: &SandboxMeta, spec: &ContainerSpec, pid: spec::PidNamespace) -> Result<ContainerMeta> {
        // If GC removed the image, the worker retries with the Pod's pull policy.
        let image = self.inner.images.get(&spec.image).context("image is no longer in the local store")?;
        for d in ["upper", "work", "rootfs"] {
            std::fs::create_dir_all(dir.join(d))?;
        }
        let lowers: Vec<PathBuf> = image.layers.iter().rev().cloned().collect();
        let mut options = sys::overlay_options(&lowers, &dir.join("upper"), &dir.join("work"))?;
        if sys::in_user_namespace() {
            options.push_str(",userxattr");
        }
        sys::mount_overlay(&dir.join("rootfs"), &options)?;
        // Users resolve against the image's own files (never through a
        // symlink, which would point at the node's).
        let etc = |name: &str| {
            let p = dir.join("rootfs/etc").join(name);
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_file() => std::fs::read_to_string(&p).unwrap_or_default(),
                _ => String::new(),
            }
        };
        let user_str = spec.user.clone().or_else(|| image.config.user.clone()).unwrap_or_default();
        let user = spec::resolve_user(&user_str, &etc("passwd"), &etc("group"))?;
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
            image: &image.config,
            user,
            hostname: &sandbox.hostname,
            netns: sandbox.netns.clone(),
            ipcns: Some(sandbox.ipc.clone()),
            own_uts: !sandbox.host_network,
            pid,
            etc_files,
            shm: Some(sandbox_dir.join("shm").to_string_lossy().to_string()),
            mounts: self.resolve_mounts(spec, &self.container_dir(id))?,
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
            id: id.to_string(),
            name: spec.name.clone(),
            labels: spec.labels.clone(),
            sandbox: sandbox.id.clone(),
            image_id: image.id,
            cgroup,
            process: config["process"].clone(),
        })
    }

    fn console_path(name: &str) -> PathBuf {
        Path::new(RUN_DIR).join("console").join(format!("{name}.sock"))
    }

    fn cgroup_dir(&self, rel: &str) -> PathBuf {
        self.inner.cgroup_root.join(rel.trim_start_matches('/'))
    }
}

/// A missing cgroup is empty. A read error is not proof that it stopped.
async fn wait_until_cgroup_clear(cgroup: PathBuf) {
    loop {
        match cgroup_populated(&cgroup) {
            Ok(false) => return,
            Ok(true) | Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

/// Whether a dead shim's cgroup should be watched.
///
/// `Ok(false)` is an empty cgroup. `Ok(true)` is a live workload. A read
/// error is neither: the watcher retries until the cgroup can be read, so a
/// later list that adopts the container still has an exit path.
fn adopt_cgroup_watch(read: Result<bool>) -> bool {
    match read {
        Ok(false) => false,
        Ok(true) | Err(_) => true,
    }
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
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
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

fn set_nonblocking(fd: &OwnedFd) {
    use std::os::fd::AsRawFd;
    // SAFETY: fcntl on an fd we own.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

impl PodRuntime for CrunPods {
    fn scheme(&self) -> &'static str {
        "crun"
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
        self.inner.cni.is_none().then_some(crate::kube::agent::netpol::Target::Node)
    }

    fn reports_runtime_health(&self) -> bool {
        self.inner.cni.is_some()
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

    async fn has_image(&self, image: &str) -> Result<bool> {
        Ok(self.inner.images.get(image).is_some())
    }

    async fn pull_image(&self, image: &str, always: bool, auth: Option<(String, String)>) -> Result<()> {
        // Make room first (a no-op below the GC threshold), and again after:
        // a pull that failed for lack of space must not wait 10 minutes.
        self.gc().await;
        let result = self.inner.images.pull_with(image, &image::PullOptions { always, auth, ..Default::default() }).await;
        let pods = self.clone();
        tokio::spawn(async move { pods.gc().await });
        result.map(|_| ())
    }

    async fn ensure_volume(&self, name: &str, labels: HashMap<String, String>) -> Result<bool> {
        let dir = self.volume_dir(name);
        let fresh = !dir.is_dir();
        if fresh {
            std::fs::create_dir_all(&dir).with_context(|| format!("failed to create volume {name}"))?;
            write_json(&self.inner.root.join("volumes").join(format!("{name}.labels")), &labels)?;
        }
        // `medium: Memory`: a tmpfs, mounted again if it went (a reboot).
        if labels.get(LABEL_TMPFS).is_some_and(|v| v == "true") && !sys::is_mount_point(&dir) {
            sys::mount_tmpfs_volume(&dir).with_context(|| format!("volume {name}"))?;
        }
        Ok(fresh)
    }

    async fn remove_volume(&self, name: &str) -> Result<()> {
        if name.is_empty() || name.contains('/') {
            return Ok(());
        }
        let dir = self.volume_dir(name);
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
        for old in self.sandboxes()?.into_iter().filter(|s| s.name == spec.name) {
            let removed = self.remove(&old.id).await;
            if self.inner.cni.is_some() {
                removed?;
            }
        }
        let id = image::random_hex(16);
        let short = &id[..12];
        let dir = self.sandbox_dir(&id);
        let mut meta = SandboxMeta {
            id: id.clone(),
            name: spec.name.clone(),
            labels: spec.labels.clone(),
            hostname: spec.hostname.clone(),
            ip: None,
            ip_v6: None,
            host_network: spec.host_network,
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
        let mut meta = prepare_bundle(&dir, |staging| {
            std::fs::create_dir(staging.join("shm"))?;
            Ok(meta)
        })?;
        let result = async {
            sys::mount_tmpfs(&dir.join("shm"), "mode=1777,size=65536k")?;
            let mut ip = match &self.inner.ipam {
                Some(ipam) if !spec.host_network => Some(ipam.lock().unwrap().allocate(&id)?),
                _ => None,
            };
            let host_if = format!("lk{short}");
            let batch = if meta.cni.is_some() { Some("link set lo up\n".into()) } else { ip.map(|ip| net::pod_link_commands(&host_if, ip, &self.inner.subnet, self.inner.mtu)) };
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
            self.pod_files(spec, &dir, meta.ip.as_deref())?;
            write_json(&dir.join("meta.json"), &meta)?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = result {
            let _ = self.remove(&id).await;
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
        let Some(meta) = self.sandbox_meta(id) else { return Ok((None, None)) };
        if let Some(attachment) = &meta.cni {
            attachment.check().await?;
        }
        Ok((meta.ip, meta.ip_v6))
    }

    async fn prepare_sandbox_dirs(&self, sandbox: &str, world_writable: Vec<String>, subdirs: Vec<String>) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let meta = self.sandbox_meta(sandbox).context("sandbox not found")?;
        let host_path = |target: &str| -> Option<PathBuf> {
            meta.volumes.iter().find_map(|(t, host)| {
                let rest = target.strip_prefix(t.as_str())?;
                (rest.is_empty() || rest.starts_with('/')).then(|| PathBuf::from(host).join(rest.trim_start_matches('/')))
            })
        };
        for target in world_writable.iter().chain(subdirs.iter()) {
            if target.split('/').any(|s| s == "..") {
                continue;
            }
            if let Some(path) = host_path(target) {
                std::fs::create_dir_all(&path)?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777))?;
            }
        }
        Ok(())
    }

    async fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> Result<String> {
        let mut sandbox = self.sandbox_meta(sandbox).context("pod sandbox not found")?;
        let pid = if spec.host_pid {
            spec::PidNamespace::Host
        } else if spec.share_process_namespace {
            spec::PidNamespace::Shared(self.shared_pid_namespace(&mut sandbox).await?)
        } else {
            spec::PidNamespace::New
        };
        for old in self.containers()?.into_iter().filter(|c| c.name == spec.name) {
            self.remove(&old.id).await?;
        }
        let id = image::random_hex(16);
        let dir = self.container_dir(&id);
        let meta = prepare_bundle(&dir, |staging| {
            self.create_container(&id, staging, &sandbox, spec, pid)
        })?;
        let started = async {
            subpath::prepare(&dir, &spec.mounts)?;
            let mut cmd = tokio::process::Command::new(if cfg!(target_os = "linux") { "/proc/self/exe" } else { "litek8s" });
            cmd.arg0("litek8s")
                .arg("crun-shim")
                .args(["--id", &id, "--bundle"])
                .arg(&dir)
                .arg("--crun")
                .arg(&self.inner.crun)
                .arg("--root")
                .arg(&self.inner.state_root)
                .arg("--shim-cgroup")
                .arg(self.cgroup_dir("/litek8s/shims"))
                .arg("--cgroup")
                .arg(self.cgroup_dir(&meta.cgroup));
            if spec.tty {
                cmd.arg("--tty").arg("--console").arg(Self::console_path(&id[..16]));
            }
            if spec.stdin {
                cmd.arg("--stdin");
            }
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
            let out = cmd.output().await.context("failed to start the container shim")?;
            anyhow::ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr).trim());
            Ok(())
        }.await;
        if let Err(e) = started {
            self.remove(&id).await?;
            return Err(e);
        }
        match std::fs::read_to_string(dir.join("shim.pid")).ok().and_then(|p| p.trim().parse().ok()) {
            Some(pid) => self.watch_exit(id.clone(), pid, self.cgroup_dir(&meta.cgroup)),
            None => self.watch_cgroup(id.clone(), self.cgroup_dir(&meta.cgroup)),
        }
        Ok(id)
    }

    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        if id.is_empty() || id.contains('/') {
            return Ok(None);
        }
        let dir = self.container_dir(id);
        if let Some(meta) = read_runtime_meta::<ContainerMeta>(&dir)? {
            let started_at = std::fs::read_to_string(dir.join("started")).ok();
            let running = self.container_running(&meta)?;
            let exit: Option<ExitRecord> = if running { None } else { read_json(&dir.join("exit.json")) };
            let mut info = ContainerInfo { running, started_at, image_id: meta.image_id, ..Default::default() };
            match exit {
                Some(e) => {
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
        Ok(read_runtime_meta::<SandboxMeta>(&self.sandbox_dir(id))?
            .map(|s| ContainerInfo { running: Self::sandbox_running(&s), ..Default::default() }))
    }

    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        if id.is_empty() || id.contains('/') {
            return Ok(());
        }
        if let Some(mut meta) = read_runtime_meta::<SandboxMeta>(&self.sandbox_dir(id))? {
            if !meta.stopped {
                self.stop_sandbox(&mut meta).await?;
            }
            return Ok(());
        }
        let Some(meta) = read_runtime_meta::<ContainerMeta>(&self.container_dir(id))? else { return Ok(()) };
        if !self.container_running(&meta)? {
            return Ok(());
        }
        let _ = self.crun(&["kill", id, "TERM"]).await;
        if !self.wait_stopped(&meta, grace).await? {
            let _ = self.crun(&["kill", id, "KILL"]).await;
            anyhow::ensure!(self.wait_stopped(&meta, Duration::from_secs(10)).await?, "container {id} still has live processes");
        }
        Ok(())
    }

    async fn remove(&self, id: &str) -> Result<()> {
        if id.is_empty() || id.contains('/') {
            return Ok(());
        }
        if let Some(mut meta) = read_runtime_meta::<SandboxMeta>(&self.sandbox_dir(id))? {
            self.stop_sandbox(&mut meta).await?;
            let pod_uid = meta.labels.get(LABEL_POD_UID).cloned().unwrap_or_else(|| meta.id.clone());
            let _ = std::fs::remove_dir(self.cgroup_dir(&format!("/litek8s/pod{}", pod_uid.replace('-', "_"))));
            let _ = std::fs::remove_dir_all(self.sandbox_dir(id));
            return Ok(());
        }
        let Some(meta) = read_runtime_meta::<ContainerMeta>(&self.container_dir(id))? else { return Ok(()) };
        if self.container_running(&meta)? {
            let _ = self.crun(&["kill", id, "KILL"]).await;
        }
        let dir = self.container_dir(id);
        let stopped = self.wait_stopped(&meta, Duration::from_secs(10)).await?;
        if !stopped || !dir.join("exit.json").exists() {
            // Retry forced cleanup for a failed or interrupted shim teardown.
            let _ = self.crun(&["delete", "-f", id]).await;
            anyhow::ensure!(self.wait_stopped(&meta, Duration::from_secs(1)).await?, "container {id} still has live processes");
        }
        subpath::cleanup(&dir)?;
        sys::unmount(&dir.join("rootfs"));
        let _ = std::fs::remove_dir(self.cgroup_dir(&meta.cgroup));
        // Its logs outlive it, in the node's log archive (crate::obs::logs).
        if let Err(e) = crate::obs::logs::archive(&self.log_archive(), &meta.labels, &[dir.join("log.1"), dir.join("log")]) {
            eprintln!("node-agent: cannot archive the logs of container {id}: {e:#}");
        }
        std::fs::remove_dir_all(&dir).with_context(|| format!("failed to remove container {id}"))?;
        Ok(())
    }

    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        let mut out: Vec<RuntimeContainer> = self
            .sandboxes()?
            .into_iter()
            .map(|s| RuntimeContainer { running: Self::sandbox_running(&s), state_unknown: false, id: s.id, labels: s.labels })
            .collect();
        for c in self.containers()? {
            out.push(RuntimeContainer { running: self.container_running(&c)?, state_unknown: false, id: c.id, labels: c.labels });
        }
        Ok(out)
    }

    async fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> Result<ExecSession> {
        let meta = self.container_meta(id).context("container not found")?;
        if command.is_empty() {
            // `kubectl attach` / `run -i`: the shim owns the container's
            // output (CRI log files), so attaching follows it; stdin is not
            // connected (what kubectl's own fallback to logs gives too).
            let output = self.logs(id, LogOptions { follow: true, tail_lines: None, timestamps: false, since_seconds: None });
            return Ok(ExecSession { id: format!("attach-{}", image::random_hex(8)), output, input: Box::pin(tokio::io::sink()) });
        }
        if self.shim_pid(id).is_none() {
            bail!("container {} is not running", meta.name);
        }
        let exec_id = image::random_hex(8);
        let dir = self.container_dir(id);
        let mut process = meta.process.clone();
        process["args"] = json!(command);
        process["terminal"] = json!(tty);
        let process_file = dir.join(format!("exec-{exec_id}.json"));
        std::fs::write(&process_file, serde_json::to_vec(&process)?)?;
        let mut cmd = tokio::process::Command::new(&self.inner.crun);
        cmd.arg("--root").arg(&self.inner.state_root).arg("exec").arg("--process").arg(&process_file);
        let console = Self::console_path(&format!("x{exec_id}"));
        let listener = if tty {
            let _ = std::fs::remove_file(&console);
            let l = std::os::unix::net::UnixListener::bind(&console).context("failed to create the console socket")?;
            cmd.arg("--console-socket").arg(&console);
            cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
            Some(l)
        } else {
            cmd.stdin(if stdin { std::process::Stdio::piped() } else { std::process::Stdio::null() })
                .stdout(std::process::Stdio::piped());
            None
        };
        cmd.stderr(std::process::Stdio::piped()).arg(id);
        let mut child = cmd.spawn().context("failed to run crun exec")?;
        let (code_tx, code_rx) = watch::channel(None);
        let (output, input, pty): (ByteStream, std::pin::Pin<Box<dyn AsyncWrite + Send>>, _) = match listener {
            Some(l) => {
                let fd = match tokio::task::spawn_blocking(move || sys::receive_fd(&l, 10_000)).await? {
                    Ok(fd) => fd,
                    Err(e) => {
                        let _ = child.kill().await;
                        let _ = std::fs::remove_file(&console);
                        let _ = std::fs::remove_file(&process_file);
                        bail!("exec: no terminal: {e}");
                    }
                };
                let _ = std::fs::remove_file(&console);
                set_nonblocking(&fd);
                let afd = Arc::new(tokio::io::unix::AsyncFd::new(fd)?);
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
        self.inner.execs.lock().unwrap().insert(exec_id.clone(), Exec { code: code_rx, pty });
        let pods = self.clone();
        let eid = exec_id.clone();
        tokio::spawn(async move {
            let code = child.wait().await.ok().and_then(|s| s.code()).map(i64::from);
            let _ = code_tx.send(Some(code.unwrap_or(-1)));
            let _ = std::fs::remove_file(&process_file);
            // Keep the code around for the caller, then forget it.
            tokio::time::sleep(Duration::from_secs(60)).await;
            pods.inner.execs.lock().unwrap().remove(&eid);
        });
        Ok(ExecSession { id: exec_id, output, input })
    }

    async fn exec_exit_code(&self, exec_id: &str) -> Result<Option<i64>> {
        let rx = self.inner.execs.lock().unwrap().get(exec_id).map(|e| e.code.clone());
        let Some(mut rx) = rx else { return Ok(None) };
        let _ = tokio::time::timeout(Duration::from_secs(1), rx.wait_for(|c| c.is_some())).await;
        Ok(*rx.borrow())
    }

    async fn resize_exec(&self, exec_id: &str, width: u16, height: u16) -> Result<()> {
        use std::os::fd::AsRawFd;
        let pty = self.inner.execs.lock().unwrap().get(exec_id).and_then(|e| e.pty.clone());
        if let Some(pty) = pty {
            let ws = libc::winsize { ws_row: height, ws_col: width, ws_xpixel: 0, ws_ypixel: 0 };
            // SAFETY: TIOCSWINSZ reads the winsize we pass.
            unsafe { libc::ioctl(pty.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
        }
        Ok(())
    }

    fn logs(&self, id: &str, options: LogOptions) -> ByteStream {
        struct State {
            dir: PathBuf,
            filter: logs::Filter,
            follow: bool,
            tail: Option<usize>,
            offset: Option<u64>,
            pending: VecDeque<(u8, Bytes)>,
            done: bool,
        }
        let state = State {
            dir: self.container_dir(id),
            filter: logs::Filter {
                timestamps: options.timestamps,
                since: options.since_seconds.map(|s| chrono::Utc::now() - chrono::Duration::seconds(s)),
            },
            follow: options.follow,
            tail: options.tail_lines.filter(|t| *t >= 0).map(|t| t as usize),
            offset: None,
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
                match st.offset {
                    None => {
                        if !st.dir.join("meta.json").exists() {
                            st.done = true;
                            return Some((Err(anyhow::anyhow!("container not found")), st));
                        }
                        let mut data = std::fs::read(st.dir.join("log.1")).unwrap_or_default();
                        let old = data.len();
                        data.extend(std::fs::read(st.dir.join("log")).unwrap_or_default());
                        let complete = data.iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
                        let start = st.tail.map_or(0, |n| logs::tail_offset(&data[..complete], n));
                        render(&st.filter, &data[start..complete], &mut st.pending);
                        st.offset = Some(complete.saturating_sub(old) as u64);
                        st.done = !st.follow;
                    }
                    Some(offset) => {
                        let exited = st.dir.join("exit.json").exists() || !st.dir.exists();
                        let data = std::fs::read(st.dir.join("log")).unwrap_or_default();
                        // Rotated: start over on the new file.
                        let offset = if (data.len() as u64) < offset { 0 } else { offset as usize };
                        let fresh = &data[offset..];
                        let complete = fresh.iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
                        render(&st.filter, &fresh[..complete], &mut st.pending);
                        st.offset = Some((offset + complete) as u64);
                        if st.pending.is_empty() {
                            if exited {
                                return None;
                            }
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }
                }
            }
        })
        .boxed()
    }

    async fn stats(&self, id: &str) -> Result<Option<(u64, u64)>> {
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
        super::runtime::apply_rules_on_host(update, self.inner.cni.as_ref().map(|_| self.inner.subnet)).await
    }

    fn bundled_pod_cidr(&self) -> Option<String> {
        self.inner.cni.is_none().then(|| self.inner.subnet.cidr())
    }

    async fn host_gateway_ip(&self) -> Result<String> {
        Ok(self.gateway_ip())
    }

    fn exits(&self) -> BoxStream<'static, String> {
        match self.inner.exits_rx.lock().unwrap().take() {
            Some(rx) => futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|id| (id, rx)) }).boxed(),
            None => futures_util::stream::empty().boxed(),
        }
    }

    fn container_cgroup(&self, id: &str) -> Option<PathBuf> {
        Some(self.cgroup_dir(&self.container_meta(id)?.cgroup))
    }

    fn sandbox_netdev(&self, sandbox: &str) -> Option<String> {
        let meta = self.sandbox_meta(sandbox)?;
        (!meta.host_network && !meta.stopped && meta.cni.is_none() && sandbox.len() >= 12).then(|| format!("lk{}", &sandbox[..12]))
    }

    fn log_files(&self, id: &str) -> Vec<PathBuf> {
        let dir = self.container_dir(id);
        vec![dir.join("log.1"), dir.join("log")]
    }

    fn volume_path(&self, name: &str) -> Option<PathBuf> {
        (!name.contains('/')).then(|| self.volume_dir(name))
    }

    async fn connect(&self, sandbox: &str, port: u16) -> std::io::Result<Option<tokio::net::TcpStream>> {
        let Some(meta) = self.sandbox_meta(sandbox) else { return Ok(None) };
        let Some(netns) = meta.netns.filter(|_| !meta.stopped) else { return Ok(None) };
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
    fn runtime_inventory_ignores_unpublished_bundles() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let directory = parent.path().join("container");
        let abandoned = parent.path().join(".creating-interrupted");
        std::fs::create_dir(&abandoned)?;
        std::fs::write(abandoned.join("meta.json"), b"{")?;
        prepare_bundle(&directory, |staging| {
            assert!(runtime_records::<Value>(parent.path())?.is_empty());
            std::fs::create_dir(staging.join("rootfs"))?;
            Ok(json!({"id": "container"}))
        })?;
        assert!(directory.join("rootfs").is_dir());
        assert_eq!(runtime_records::<Value>(parent.path())?, [json!({"id": "container"})]);
        discard_staged_bundle(&abandoned)?;
        assert!(!abandoned.exists());
        assert!(directory.join("meta.json").exists());
        Ok(())
    }

    #[tokio::test]
    async fn device_plugin_crun_teardown_preserves_a_live_container_without_its_shim() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(), // Rejects both kill and forced delete.
                state_root: root.path().join("state"),
                images: Arc::new(image::ImageStore::open(&root.path().join("images"))?),
                ipam: None,
                cni: None,
                subnet: net::Subnet::parse("10.42.0.0/24")?,
                mtu: 1500,
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
        };
        std::fs::create_dir_all(root.path().join("sandboxes"))?;
        let id = "live";
        let bundle = runtime.container_dir(id);
        let cgroup = runtime.cgroup_dir("/litek8s/pod/live");
        std::fs::create_dir_all(&bundle)?;
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        let file = bundle.join("meta.json");
        write_json(&file, &ContainerMeta {
            id: id.into(), name: "app".into(), labels: HashMap::from([(LABEL_POD_UID.into(), "holding".into())]),
            sandbox: "sandbox".into(), image_id: "image".into(), cgroup: "/litek8s/pod/live".into(), process: Value::Null,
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
        assert!(live[0].running);
        assert_eq!(live[0].labels[LABEL_POD_UID], "holding");

        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        runtime.remove(id).await?;
        assert!(!file.exists());
        assert!(runtime.list().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn device_plugin_crun_watches_an_adopted_workload_without_its_shim() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(),
                state_root: root.path().join("state"),
                images: Arc::new(image::ImageStore::open(&root.path().join("images"))?),
                ipam: None,
                cni: None,
                subnet: net::Subnet::parse("10.42.0.0/24")?,
                mtu: 1500,
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
        };
        let id = "adopted";
        let cgroup = runtime.cgroup_dir("/litek8s/pod/adopted");
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        let mut exits = runtime.inner.exits_rx.lock().unwrap().take().unwrap();
        runtime.watch_cgroup(id.into(), cgroup);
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
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(),
                state_root: root.path().join("state"),
                images: Arc::new(image::ImageStore::open(&root.path().join("images"))?),
                ipam: None,
                cni: None,
                subnet: net::Subnet::parse("10.42.0.0/24")?,
                mtu: 1500,
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
        };
        let id = "shim-dead";
        let bundle = runtime.container_dir(id);
        let cgroup = runtime.cgroup_dir("/litek8s/pod/shim-dead");
        std::fs::create_dir_all(&bundle)?;
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        write_json(&bundle.join("meta.json"), &ContainerMeta {
            id: id.into(), name: "app".into(), labels: HashMap::from([(LABEL_POD_UID.into(), "holding".into())]),
            sandbox: "sandbox".into(), image_id: "image".into(), cgroup: "/litek8s/pod/shim-dead".into(), process: Value::Null,
        })?;
        let mut exits = runtime.inner.exits_rx.lock().unwrap().take().unwrap();
        // The pid is already gone. The populated cgroup still owns the device.
        let metadata = std::fs::read(bundle.join("meta.json"))?;
        std::fs::remove_file(bundle.join("meta.json"))?;
        runtime.watch_exit(id.into(), i32::MAX, cgroup);
        assert!(tokio::time::timeout(Duration::from_millis(150), exits.recv()).await.is_err());
        std::fs::write(bundle.join("meta.json"), metadata)?;
        assert!(runtime.container_running(&runtime.container_meta(id).unwrap())?);
        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        let exited = tokio::time::timeout(Duration::from_secs(2), exits.recv()).await?.context("shim exit after the cgroup cleared")?;
        assert_eq!(exited, id);
        Ok(())
    }

    #[test]
    fn failed_cgroup_read_still_installs_the_liveness_watch() {
        assert!(adopt_cgroup_watch(Ok(true)));
        assert!(!adopt_cgroup_watch(Ok(false)));
        assert!(adopt_cgroup_watch(Err(anyhow::anyhow!("cannot read cgroup.events"))));
    }

    #[tokio::test]
    async fn device_plugin_crun_retries_a_failed_cgroup_read_until_the_workload_exits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (exits_tx, exits_rx) = mpsc::unbounded_channel();
        let runtime = CrunPods {
            inner: Arc::new(Inner {
                root: root.path().into(),
                cgroup_root: root.path().join("cgroups"),
                crun: "/bin/sh".into(),
                state_root: root.path().join("state"),
                images: Arc::new(image::ImageStore::open(&root.path().join("images"))?),
                ipam: None,
                cni: None,
                subnet: net::Subnet::parse("10.42.0.0/24")?,
                mtu: 1500,
                exits_tx,
                exits_rx: Mutex::new(Some(exits_rx)),
                execs: Mutex::default(),
                hostports: tokio::sync::Mutex::default(),
                apparmor: false,
            }),
        };
        let id = "unread";
        let cgroup = runtime.cgroup_dir("/litek8s/pod/unread");
        std::fs::create_dir_all(&cgroup)?;
        let events = cgroup.join("cgroup.events");
        std::fs::write(&events, "populated maybe\n")?;
        let failed = cgroup_populated(&cgroup);
        assert!(failed.is_err(), "{failed:?}");
        assert!(adopt_cgroup_watch(failed));
        let mut exits = runtime.inner.exits_rx.lock().unwrap().take().unwrap();
        runtime.watch_cgroup(id.into(), cgroup);
        assert!(tokio::time::timeout(Duration::from_millis(350), exits.recv()).await.is_err());
        std::fs::write(&events, "populated 1\nfrozen 0\n")?;
        assert!(tokio::time::timeout(Duration::from_millis(450), exits.recv()).await.is_err());
        std::fs::write(&events, "populated 0\nfrozen 0\n")?;
        let exited = tokio::time::timeout(Duration::from_secs(2), exits.recv()).await?.context("exit after the cgroup read recovered")?;
        assert_eq!(exited, id);
        Ok(())
    }
}
