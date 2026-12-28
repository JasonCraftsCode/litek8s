//! Host resources owned by one journaled VM generation.

use std::ffi::CString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;

use super::assets::{Assets, HELPER_REVISION};
use super::state::valid_id;
use crate::kube::agent::crun::net::BRIDGE;

const RUN_PARENT: &str = "/run/litek8s";
const RUN_ROOT: &str = "/run/litek8s/microvm";
const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const CGROUP_PARENT: &str = "/sys/fs/cgroup/litek8s";
const CGROUP_VMS: &str = "/sys/fs/cgroup/litek8s/microvms";
const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(20);
const KILL_TIMEOUT: Duration = Duration::from_secs(5);
const TAP_FLAGS: libc::c_int = libc::IFF_TAP | libc::IFF_NO_PI | libc::IFF_VNET_HDR;

pub(super) struct Process {
    run: PathBuf,
    cgroup: PathBuf,
    tap: String,
    alias: String,
    mac: String,
}

impl Process {
    /// Construct paths only. The caller must persist the generation before
    /// allocating any host resources.
    pub(super) fn new(id: &str) -> Result<Self> {
        ensure!(valid_id(id), "invalid microVM generation ID");
        Ok(Self {
            run: Path::new(RUN_ROOT).join(id),
            cgroup: Path::new(CGROUP_VMS).join(id),
            tap: format!("lkv{}", &id[..12]),
            alias: format!("litek8s-microvm:{id}"),
            mac: format!(
                "02:{}:{}:{}:{}:{}",
                &id[..2],
                &id[2..4],
                &id[4..6],
                &id[6..8],
                &id[8..10]
            ),
        })
    }

    pub(super) fn run_dir(&self) -> &Path {
        &self.run
    }

    pub(super) fn cgroup(&self) -> &Path {
        &self.cgroup
    }

    pub(super) fn staging_dir(&self) -> PathBuf {
        self.run.join("staging")
    }

    pub(super) fn socket(&self) -> PathBuf {
        self.run.join("vsock.sock")
    }

    pub(super) fn diagnostics(&self) -> Option<String> {
        const LIMIT: u64 = 2048;
        let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.run.join("vmm.log")).ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() || metadata.uid() != 0 {
            return None;
        }
        file.seek(SeekFrom::Start(metadata.len().saturating_sub(LIMIT))).ok()?;
        let mut tail = Vec::new();
        file.take(LIMIT).read_to_end(&mut tail).ok()?;
        let tail = String::from_utf8_lossy(&tail);
        let tail = tail.trim();
        (!tail.is_empty()).then(|| tail.to_owned())
    }

    pub(super) fn prepare_export(&self) -> Result<()> {
        create_directory(Path::new(RUN_PARENT), 0o755)?;
        create_directory(Path::new(RUN_ROOT), 0o700)?;
        create_directory(self.run_dir(), 0o700)?;
        let staging = self.staging_dir();
        let export = self.run.join("export");
        create_directory(&staging, 0o755)?;
        create_directory(&export, 0o755)?;

        let mounts = mount_table()?;
        let existing_export = mount_at(&mounts, &export)?;
        let existing_staging = mount_at(&mounts, &staging)?;
        if existing_staging.is_none() {
            ensure!(
                existing_export.is_none(),
                "microVM export has no owned staging mount"
            );
            mount(Some(&staging), &staging, libc::MS_BIND)?;
        }
        if existing_staging.is_none_or(|entry| entry.shared.is_none()) {
            ensure!(
                existing_export.is_none(),
                "microVM export staging is no longer shared"
            );
            mount(None, &staging, libc::MS_PRIVATE)?;
            mount(None, &staging, libc::MS_SHARED)?;
        }
        if existing_export.is_none() {
            mount(Some(&staging), &export, libc::MS_BIND | libc::MS_REC)?;
        }
        self.check_export_pair(false)?;
        // The root is immutable from the guest. Scoped child mounts retain
        // their own flags and propagate from the writable staging peer.
        mount(
            None,
            &export,
            libc::MS_BIND
                | libc::MS_REMOUNT
                | libc::MS_RDONLY
                | libc::MS_NOSUID
                | libc::MS_NODEV
                | libc::MS_NOEXEC,
        )?;
        self.check_export_pair(true)
    }

    fn check_export_pair(&self, require_readonly: bool) -> Result<()> {
        let staging = self.staging_dir();
        let export = self.run.join("export");
        let mounts = mount_table()?;
        let staged = mount_at(&mounts, &staging)?.context("microVM staging mount is missing")?;
        let exposed = mount_at(&mounts, &export)?.context("microVM export mount is missing")?;
        let a = fs::metadata(&staging)?;
        let b = fs::metadata(&export)?;
        ensure!(
            staged.shared.is_some()
                && staged.shared == exposed.shared
                && !staged.readonly
                && (!require_readonly || exposed.readonly)
                && a.dev() == b.dev()
                && a.ino() == b.ino(),
            "microVM staging and export must be the owned writable and read-only mount peers"
        );
        Ok(())
    }

    pub(super) async fn prepare_network(&self, mtu: u32, shared: bool) -> Result<()> {
        if shared && fs::read_to_string("/proc/sys/net/bridge/bridge-nf-call-iptables").is_err() {
            let _ = Command::new("modprobe").arg("br_netfilter").status().await;
        }
        if shared {
            let hook = "/proc/sys/net/bridge/bridge-nf-call-iptables";
            fs::write(hook, "1").context("enable IPv4 bridge filtering for shared microVMs")?;
            ensure!(fs::read_to_string(hook)?.trim() == "1", "shared microVM traffic requires IPv4 bridge filtering");
        }
        let mtu = mtu.to_string();
        if self.owned_tap()? {
            return self.configure_link(&mtu, shared).await;
        }
        let tun = self.open_tap(true)?;
        // SAFETY: the live TAP descriptor accepts an integer UID argument.
        syscall(unsafe { libc::ioctl(tun.as_raw_fd(), libc::TUNSETOWNER, 0 as libc::c_ulong) })
            .context("set the microVM TAP owner to root")?;
        self.link(&["alias", &self.alias]).await?;
        self.configure_link(&mtu, shared).await?;
        // Persist only after setting the generation alias. Earlier failures
        // drop the descriptor and the kernel removes the transient TAP.
        set_persistent(&tun, true)
    }

    async fn configure_link(&self, mtu: &str, shared: bool) -> Result<()> {
        self.link(&["mtu", mtu, "master", BRIDGE, "up"]).await?;
        if shared {
            self.link(&["type", "bridge_slave", "learning", "on", "hairpin", "on"]).await?;
        }
        Ok(())
    }

    async fn link(&self, args: &[&str]) -> Result<()> {
        let status = tokio::time::timeout(CONTROL_TIMEOUT, async {
            Command::new("ip")
                .args(["link", "set", "dev", &self.tap])
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await
        })
        .await
        .context("configure microVM TAP timed out")?
        .context("invoke ip for the microVM TAP")?;
        ensure!(
            status.success(),
            "configure owned microVM TAP {} failed",
            self.tap
        );
        Ok(())
    }

    fn owned_tap(&self) -> Result<bool> {
        let interface = Path::new("/sys/class/net").join(&self.tap);
        if !interface.try_exists().context("locate the microVM TAP")? {
            return Ok(false);
        }
        let alias = fs::read_to_string(interface.join("ifalias"))
            .context("read the microVM TAP owner alias")?;
        ensure!(
            alias.trim_end() == self.alias,
            "the microVM TAP name belongs to another owner"
        );
        let owner = fs::read_to_string(interface.join("owner"))
            .context("read the microVM TAP owner UID")?;
        let flags = fs::read_to_string(interface.join("tun_flags"))
            .context("read the microVM TAP flags")?;
        let flags = i32::from_str_radix(flags.trim().trim_start_matches("0x"), 16)
            .context("decode the microVM TAP flags")?;
        ensure!(
            owner.trim() == "0" && flags & (TAP_FLAGS | libc::IFF_MULTI_QUEUE) == TAP_FLAGS,
            "the owned microVM TAP has incompatible owner or queue flags"
        );
        Ok(true)
    }

    fn open_tap(&self, exclusive: bool) -> Result<File> {
        let tun = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open("/dev/net/tun")
            .context("open /dev/net/tun for the microVM")?;
        ensure!(
            tun.metadata()?.file_type().is_char_device(),
            "microVM TAP requires the Linux TUN device"
        );
        // SAFETY: a zeroed ifreq is valid and the name fits IFNAMSIZ.
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        for (slot, byte) in request.ifr_name.iter_mut().zip(self.tap.bytes()) {
            *slot = byte as libc::c_char;
        }
        request.ifr_ifru.ifru_flags =
            (TAP_FLAGS | if exclusive { libc::IFF_TUN_EXCL } else { 0 }) as libc::c_short;
        // SAFETY: request is fully initialized and outlives the ioctl.
        syscall(unsafe { libc::ioctl(tun.as_raw_fd(), libc::TUNSETIFF, &mut request) })
            .context("open the generation's TAP queue")?;
        Ok(tun)
    }

    pub(super) async fn start(
        &self,
        assets: &Assets,
        memory_mib: usize,
        vcpus: u8,
        host_memory_bytes: u64,
        host_cpu_milli: u64,
    ) -> Result<()> {
        let guest_bytes = u64::try_from(memory_mib)?
            .checked_mul(1 << 20)
            .context("microVM memory size is too large")?;
        let quota = host_cpu_milli
            .checked_mul(100)
            .context("microVM CPU quota is too large")?;
        ensure!(
            memory_mib >= 128 && vcpus != 0 && host_memory_bytes >= guest_bytes && quota != 0,
            "invalid microVM guest or host capacity"
        );
        ensure!(self.owned_tap()?, "microVM TAP has not been prepared");
        self.check_export_pair(true)?;
        self.prepare_cgroup(host_memory_bytes, quota)?;

        let placement = OpenOptions::new()
            .write(true)
            .open(self.cgroup.join("cgroup.procs"))
            .context("open the microVM cgroup for placement")?;
        let output = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.run.join("vmm.log"))
            .context("open the owned microVM VMM log")?;
        let meta = output.metadata()?;
        ensure!(
            meta.is_file() && meta.uid() == 0 && meta.mode() & 0o077 == 0,
            "microVM VMM log is not private"
        );
        if std::env::var_os("LITEK8S_HOST_TRUST").is_some() {
            tokio::task::spawn_blocking(crate::trust::verify_host).await??;
        }
        assets.verify_current()?;
        let mut command = Command::new(&assets.helper);
        command
            .arg("run")
            .arg(&self.run)
            .arg(&assets.directory)
            .arg(&self.tap)
            .arg(&self.mac)
            .arg(memory_mib.to_string())
            .arg(vcpus.to_string())
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::from(output.try_clone()?))
            .stderr(Stdio::from(output));
        // SAFETY: the child uses only async-signal-safe syscalls between fork
        // and exec. The CLOEXEC file is kept alive until spawn returns.
        unsafe {
            command.pre_exec(move || {
                syscall(libc::setsid())?;
                let pid = b"0\n";
                let written = libc::write(placement.as_raw_fd(), pid.as_ptr().cast(), pid.len());
                if written == pid.len() as isize {
                    Ok(())
                } else {
                    Err(if written < 0 {
                        io::Error::last_os_error()
                    } else {
                        io::Error::from_raw_os_error(libc::EIO)
                    })
                }
            });
        }
        let mut child = command
            .spawn()
            .context("launch the microVM helper in its capacity cgroup")?;
        let generation = self.run.file_name().expect("generation directory").to_owned();
        tokio::spawn(async move {
            let status = match child.wait().await {
                Ok(status) => status,
                Err(error) => {
                    eprintln!("node-agent: could not reap microVM {generation:?}: {error}");
                    return;
                }
            };
            if !status.success() {
                eprintln!("node-agent: microVM {generation:?} exited with {status}");
            }
            // An empty cgroup cannot distinguish a clean shutdown from a
            // forced kill. Preserve the kernel wait result on benchmark nodes.
            if let Some(dir) = std::env::var_os("LITEK8S_MICROVM_EXIT_DIR") {
                let result = (|| -> Result<()> {
                    use std::io::Write;
                    use std::os::unix::process::ExitStatusExt;
                    let mut receipt = tempfile::NamedTempFile::new_in(&dir)?;
                    writeln!(receipt, "{}", status.into_raw())?;
                    receipt.persist_noclobber(Path::new(&dir).join(&generation))?;
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("node-agent: record microVM {generation:?} exit: {error:#}");
                }
            }
        });
        Ok(())
    }

    fn prepare_cgroup(&self, memory_bytes: u64, cpu_quota: u64) -> Result<()> {
        enable_controllers(Path::new(CGROUP_ROOT))?;
        create_directory(Path::new(CGROUP_PARENT), 0o755)?;
        enable_controllers(Path::new(CGROUP_PARENT))?;
        create_directory(Path::new(CGROUP_VMS), 0o755)?;
        enable_controllers(Path::new(CGROUP_VMS))?;
        create_directory(&self.cgroup, 0o755)?;
        ensure!(
            !self.populated()?,
            "the microVM capacity cgroup already has a process"
        );
        ensure!(
            self.cgroup.join("cgroup.kill").is_file(),
            "the microVM capacity cgroup does not support scoped termination"
        );
        fs::write(self.cgroup.join("memory.max"), memory_bytes.to_string())
            .context("set the microVM host memory limit")?;
        fs::write(self.cgroup.join("memory.oom.group"), "1")
            .context("set the microVM cgroup OOM policy")?;
        fs::write(self.cgroup.join("cpu.max"), format!("{cpu_quota} 100000"))
            .context("set the microVM host CPU limit")?;
        Ok(())
    }

    pub(super) fn set_cpu_limit(&self, cpu_milli: u64) -> Result<()> {
        check_directory(&self.cgroup, false)?;
        let quota = cpu_milli.checked_mul(100).context("microVM CPU quota overflow")?;
        fs::write(self.cgroup.join("cpu.max"), format!("{quota} 100000"))
            .context("set the microVM steady CPU limit")
    }

    pub(super) fn populated(&self) -> Result<bool> {
        if !self
            .cgroup
            .try_exists()
            .context("locate the microVM capacity cgroup")?
        {
            return Ok(false);
        }
        check_directory(&self.cgroup, false)?;
        let events = fs::read_to_string(self.cgroup.join("cgroup.events"))
            .context("read the microVM cgroup state")?;
        match events
            .lines()
            .find_map(|line| line.strip_prefix("populated "))
        {
            Some("0") => Ok(false),
            Some("1") => Ok(true),
            _ => bail!("missing populated state for the microVM capacity cgroup"),
        }
    }

    pub(super) async fn alive(&self) -> Result<bool> {
        if !self.populated()? {
            return Ok(false);
        }
        match self.control("status", "running").await {
            Ok(()) => Ok(true),
            Err(error)
                if error.downcast_ref::<io::Error>().is_some_and(|cause| {
                    matches!(
                        cause.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    )
                }) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    async fn control(&self, request: &str, state: &str) -> Result<()> {
        check_directory(self.run_dir(), true)?;
        tokio::time::timeout(CONTROL_TIMEOUT, async {
            let mut stream = UnixStream::connect(self.run.join("control.sock"))
                .await
                .context("connect to the owning microVM helper")?;
            let peer = stream
                .peer_cred()
                .context("identify the microVM control peer")?;
            let pid = peer
                .pid()
                .filter(|pid| *pid > 0)
                .context("microVM control peer has no process identity")?;
            let members = fs::read_to_string(self.cgroup.join("cgroup.procs"))
                .context("verify the microVM control peer cgroup")?;
            ensure!(
                peer.uid() == 0 && members.lines().any(|entry| entry.parse::<i32>() == Ok(pid)),
                "the microVM control peer does not belong to the owning cgroup"
            );
            stream.write_all(request.as_bytes()).await?;
            stream.write_all(b"\n").await?;
            let mut bytes = Vec::new();
            BufReader::new(stream.take(513))
                .read_until(b'\n', &mut bytes)
                .await?;
            ensure!(
                bytes.len() <= 512 && bytes.ends_with(b"\n"),
                "invalid microVM control response frame"
            );
            let reply: ControlReply = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("invalid microVM control response"))?;
            ensure!(
                reply.version == 1
                    && reply.pid == pid
                    && reply.vmm_revision == HELPER_REVISION
                    && reply.state == state,
                "microVM control response does not match the owning helper"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("microVM control request timed out")?
    }

    pub(super) async fn stop(&self) -> Result<()> {
        if !self.populated()? {
            return Ok(());
        }
        if self.control("shutdown", "stopping").await.is_ok()
            && self.wait_empty(SHUTDOWN_TIMEOUT).await?
        {
            return Ok(());
        }
        if self.populated()? {
            // Terminate the owned cgroup as a unit. Never signal a reused PID.
            fs::write(self.cgroup.join("cgroup.kill"), "1")
                .context("terminate the owning microVM cgroup")?;
            ensure!(
                self.wait_empty(KILL_TIMEOUT).await?,
                "the owning microVM cgroup did not become empty"
            );
        }
        Ok(())
    }

    async fn wait_empty(&self, duration: Duration) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + duration;
        while self.populated()? {
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok(true)
    }

    pub(super) async fn remove_network(&self) -> Result<()> {
        ensure!(
            !self.populated()?,
            "cannot remove the microVM TAP while the VMM cgroup is populated"
        );
        if !self.owned_tap()? {
            return Ok(());
        }
        let tun = self.open_tap(false)?;
        // Check ownership again with a descriptor open to the endpoint.
        ensure!(
            self.owned_tap()?,
            "the owning microVM TAP disappeared during removal"
        );
        set_persistent(&tun, false)?;
        drop(tun);
        tokio::time::timeout(CONTROL_TIMEOUT, async {
            while self.owned_tap()? {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("the owned microVM TAP is still open after teardown")?
    }

    pub(super) async fn remove_member_endpoint(&self, ip: std::net::Ipv4Addr) -> Result<()> {
        if !self.owned_tap()? {
            return Ok(());
        }
        let [a, b, c, d] = ip.octets();
        let mac = format!("02:4c:{a:02x}:{b:02x}:{c:02x}:{d:02x}");
        let output = tokio::time::timeout(CONTROL_TIMEOUT, async {
            let _ = Command::new("bridge").args(["fdb", "del", &mac, "dev", &self.tap, "master"])
                .kill_on_drop(true).output().await?;
            Command::new("bridge").args(["-j", "fdb", "show", "dev", &self.tap]).kill_on_drop(true).output().await
        }).await.context("shared microVM forwarding entry cleanup timed out")??;
        ensure!(output.status.success(), "inspect shared microVM TAP forwarding entries");
        let entries: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout)?;
        ensure!(!entries.iter().any(|entry| entry["mac"] == mac), "shared microVM MAC is still on the TAP");
        let status = tokio::time::timeout(CONTROL_TIMEOUT,
            Command::new("ip").args(["neigh", "flush", "to", &ip.to_string(), "dev", BRIDGE]).kill_on_drop(true).status(),
        ).await.context("shared microVM neighbor cleanup timed out")??;
        ensure!(status.success(), "flush the retired microVM Pod neighbor entry");
        Ok(())
    }

    pub(super) fn unmount_attempts(&self, attempts: &[PathBuf]) -> Result<()> {
        if !self.run_dir().try_exists()? {
            return Ok(());
        }
        check_directory(Path::new(RUN_PARENT), false)?;
        check_directory(Path::new(RUN_ROOT), true)?;
        check_directory(self.run_dir(), true)?;
        let staging = self.staging_dir();
        if mount_at(&mount_table()?, &self.run.join("export"))?.is_some() {
            self.check_export_pair(false)?;
            for attempt in attempts {
                super::storage::unmount_exports(&staging.join(attempt))?;
            }
        }
        // cleanup_run checks mountinfo again before removing anything.
        Ok(())
    }

    pub(super) fn cleanup_run(&self) -> Result<()> {
        ensure!(
            !self.populated()?,
            "cannot clean up a microVM with a populated VMM cgroup"
        );
        match fs::symlink_metadata(self.run_dir()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("locate the microVM run directory"),
            Ok(_) => self.cleanup_run_dir()?,
        }
        remove_directory_if_present(&self.cgroup)
            .context("remove the empty microVM capacity cgroup")
    }

    fn cleanup_run_dir(&self) -> Result<()> {
        check_directory(self.run_dir(), true)?;
        let staging = self.staging_dir();
        let export = self.run.join("export");
        let mounts = mount_table()?;
        let owned_roots = [&staging, &export].map(|path| path.as_os_str().as_bytes());
        let prefix = format!("{}/", self.run.display());
        ensure!(
            mounts
                .iter()
                .all(|entry| !entry.path.starts_with(prefix.as_bytes())
                    || owned_roots.contains(&entry.path.as_slice())),
            "microVM run directory still contains mounted workload resources"
        );
        ensure!(
            mount_at(&mounts, &self.run)?.is_none(),
            "the microVM run directory is itself a mount"
        );
        if mount_at(&mounts, &export)?.is_some() {
            self.check_export_pair(false)?;
            unmount(&export)?;
        }
        if mount_at(&mounts, &staging)?.is_some() {
            unmount(&staging)?;
        }
        ensure!(
            mount_table()?
                .iter()
                .all(|entry| entry.path != self.run.as_os_str().as_bytes()
                    && !entry.path.starts_with(prefix.as_bytes())),
            "a mount remains in the microVM run directory"
        );
        fs::remove_dir_all(self.run_dir()).context("remove the owned microVM run directory")
    }
}

#[derive(Deserialize)]
struct ControlReply {
    version: u32,
    state: String,
    pid: i32,
    vmm_revision: String,
}

fn syscall(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn set_persistent(tun: &File, persistent: bool) -> Result<()> {
    // SAFETY: tun is a live TAP descriptor and the ioctl takes a scalar flag.
    syscall(unsafe {
        libc::ioctl(
            tun.as_raw_fd(),
            libc::TUNSETPERSIST,
            libc::c_ulong::from(persistent),
        )
    })
    .context("set generation-owned microVM TAP persistence")
}

fn create_directory(path: &Path, mode: u32) -> Result<()> {
    match DirBuilder::new().mode(mode).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("create microVM directory {}", path.display()));
        }
    }
    check_directory(path, mode & 0o077 == 0)
}

fn check_directory(path: &Path, private: bool) -> Result<()> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("inspect microVM directory {}", path.display()))?;
    let denied = if private { 0o077 } else { 0o022 };
    ensure!(
        meta.is_dir() && meta.uid() == 0 && meta.mode() & denied == 0,
        "microVM directory {} is not owned and protected by root",
        path.display()
    );
    Ok(())
}

pub(super) fn remove_directory_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn enable_controllers(path: &Path) -> Result<()> {
    let control = path.join("cgroup.subtree_control");
    let current =
        fs::read_to_string(&control).context("read microVM cgroup subtree controllers")?;
    if !["cpu", "memory"]
        .into_iter()
        .all(|name| current.split_whitespace().any(|enabled| enabled == name))
    {
        fs::write(control, "+cpu +memory")
            .context("enable CPU and memory controllers for microVM cgroups")?;
    }
    Ok(())
}

fn mount(source: Option<&Path>, target: &Path, flags: libc::c_ulong) -> Result<()> {
    let source = source
        .map(|path| CString::new(path.as_os_str().as_bytes()))
        .transpose()?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: the optional source and target refer to live NUL-terminated paths.
    syscall(unsafe {
        libc::mount(
            source
                .as_ref()
                .map_or(std::ptr::null(), |path| path.as_ptr()),
            target.as_ptr(),
            std::ptr::null(),
            flags,
            std::ptr::null(),
        )
    })
    .context("configure a microVM export mount")
}

fn unmount(target: &Path) -> Result<()> {
    let target = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: the target refers to a live NUL-terminated path in the owned run directory.
    syscall(unsafe { libc::umount2(target.as_ptr(), 0) })
        .context("unmount an owned microVM export peer")
}

struct MountEntry {
    path: Vec<u8>,
    shared: Option<Vec<u8>>,
    readonly: bool,
}

fn mount_table() -> Result<Vec<MountEntry>> {
    let data = fs::read("/proc/self/mountinfo").context("read the microVM host mount table")?;
    Ok(data
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|byte| *byte == b' ');
            let path = fields.nth(4)?.to_vec();
            let readonly = fields
                .next()?
                .split(|byte| *byte == b',')
                .any(|flag| flag == b"ro");
            let shared = fields
                .take_while(|field| *field != b"-")
                .find_map(|field| field.strip_prefix(b"shared:"))
                .map(<[u8]>::to_vec);
            Some(MountEntry {
                path,
                shared,
                readonly,
            })
        })
        .collect())
}

fn mount_at<'a>(mounts: &'a [MountEntry], path: &Path) -> Result<Option<&'a MountEntry>> {
    let mut matches = mounts
        .iter()
        .filter(|entry| entry.path == path.as_os_str().as_bytes());
    let entry = matches.next();
    ensure!(
        matches.next().is_none(),
        "multiple mounts occupy a microVM-owned path"
    );
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_names_are_scoped_and_validate_identifiers() -> Result<()> {
        let id = "0123456789ab0123456789ab01234567";
        let process = Process::new(id)?;
        assert_eq!(process.tap, "lkv0123456789ab");
        assert_eq!(process.alias, format!("litek8s-microvm:{id}"));
        assert_eq!(process.mac, "02:01:23:45:67:89");
        assert_eq!(process.run_dir(), Path::new(RUN_ROOT).join(id));
        assert_eq!(process.staging_dir(), process.run_dir().join("staging"));
        assert_eq!(process.socket(), process.run_dir().join("vsock.sock"));
        assert!(Process::new("../another-node").is_err());
        assert!(Process::new(&id.to_uppercase()).is_err());
        Ok(())
    }
}
