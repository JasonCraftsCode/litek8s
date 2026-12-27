//! Launch, adopt and recover the standalone Pod monitor.
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio::process::{Child, Command};

use super::monitor_state::{Launch, Monitor, Owner, Process};
use super::{ContainerMeta, CrunPods, ExitRecord, SandboxMeta, cgroup_populated, kill_cgroup, read_json, subpath, sys, write_json};
use crate::kube::agent::runtime::LABEL_ATTEMPT;

pub(super) fn launch(meta: &ContainerMeta) -> Result<Launch> {
    let attempt = meta
        .labels
        .get(LABEL_ATTEMPT)
        .map(|n| n.parse::<u32>())
        .transpose()
        .context("invalid container attempt")?
        .unwrap_or(0);
    Ok(Launch::Container {
        sandbox: meta.sandbox.clone(),
        id: meta.id.clone(),
        attempt,
    })
}

/// Serialize launch against teardown, including across an agent restart.
/// The inherited open file description stays locked until the launcher
/// exits. The detached child replaces stdin only after publishing its PID.
pub(super) fn lock(dir: &Path) -> Result<File> {
    try_lock(dir)?.with_context(|| format!("monitor operation in progress in {}", dir.display()))
}

fn try_lock(dir: &Path) -> Result<Option<File>> {
    let file = File::open(dir)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e).with_context(|| format!("lock {}", dir.display())),
    }
}

/// The exit watcher can be waiting for a killed cgroup or deleting crun
/// state. Let it finish before removal archives logs and deletes the bundle.
pub(super) async fn removal_lock(dir: &Path) -> Result<File> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(file) = try_lock(dir)? {
                return Ok(file);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .with_context(|| format!("timed out waiting to remove {}", dir.display()))?
}

pub(super) fn start(mut cmd: Command, guard: File, launch: Launch) -> Result<Child> {
    cmd.arg("--monitor-v1").arg(serde_json::to_string(&launch)?);
    cmd.stdin(guard)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("launch the standalone v1 monitor")
}

fn owner(dir: &Path, selection: Monitor, launch: Launch) -> Result<Option<Process>> {
    ensure!(
        selection.legacy() || selection == Monitor::CURRENT,
        "unknown monitor version in {}",
        dir.display()
    );
    let path = dir.join("monitor.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let record: Owner = serde_json::from_slice(&bytes).with_context(|| format!("invalid owner in {}", path.display()))?;
    let p = &record.process;
    ensure!(
        record.monitor == Monitor::CURRENT
            && selection == record.monitor
            && record.launch == launch
            && p.pid > 1
            && !p.boot_id.is_empty()
            && p.inode != 0,
        "monitor identity mismatch in {}",
        path.display()
    );
    // A syntactically valid record must not turn an unrelated live process
    // into a monitor (especially a namespace holder we may signal).
    if live(p)? {
        let bytes = match fs::read(format!("/proc/{}/cmdline", p.pid)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let args: Vec<_> = bytes.split(|b| *b == 0).collect();
        let role = match launch {
            Launch::Container { .. } => "crun-shim",
            Launch::Pause { .. } => "crun-pause-v1",
        };
        let matches = args.get(1) == Some(&role.as_bytes())
            && args
                .windows(2)
                .any(|pair| pair[0] == b"--monitor-v1" && serde_json::from_slice::<Launch>(pair[1]).ok().as_ref() == Some(&launch));
        ensure!(matches || !live(p)?, "live monitor arguments differ in {}", dir.display());
    }
    Ok(Some(record.process))
}

pub(super) enum Status {
    Launching,
    Published(Process),
    Unowned,
}

pub(super) fn container(dir: &Path, meta: &ContainerMeta) -> Result<Option<Process>> {
    match status(dir, meta)? {
        Status::Launching => anyhow::bail!("monitor launch in progress in {}", dir.display()),
        Status::Published(process) => Ok(Some(process)),
        Status::Unowned => Ok(None),
    }
}

/// Keep the attempt visible to inventory while the launcher owns the lock.
/// Only publication of its authenticated process permits adoption.
pub(super) fn status(dir: &Path, meta: &ContainerMeta) -> Result<Status> {
    ensure!(
        dir.file_name() == Some(meta.id.as_ref()),
        "container ID differs from bundle {}",
        dir.display()
    );
    let launch = launch(meta)?;
    if let Some(process) = owner(dir, meta.monitor, launch.clone())? {
        return Ok(Status::Published(process));
    }
    if !meta.monitor.legacy() {
        let Some(_guard) = try_lock(dir)? else {
            return Ok(Status::Launching);
        };
        // Publication may have raced the first read and released the lock.
        if let Some(process) = owner(dir, meta.monitor, launch)? {
            return Ok(Status::Published(process));
        }
        for artifact in ["shim.pid", "init.pid", "started", "crun.log", "exit.json"] {
            ensure!(!dir.join(artifact).try_exists()?, "missing monitor owner in {}", dir.display());
        }
    }
    Ok(Status::Unowned)
}

pub(super) fn sandbox(dir: &Path, meta: &mut SandboxMeta) -> Result<()> {
    ensure!(
        dir.file_name() == Some(meta.id.as_ref()),
        "sandbox ID differs from bundle {}",
        dir.display()
    );
    let launch = Launch::Pause { sandbox: meta.id.clone() };
    if let Some(process) = owner(dir, meta.monitor, launch)? {
        ensure!(
            meta.pause_pid.is_none_or(|p| p == process.pid),
            "pause PID differs from monitor owner"
        );
        // The child may have published its owner just before an agent crash.
        if !meta.stopped {
            meta.pause_pid = Some(process.pid);
        }
        meta.pause_owner = Some(process);
    } else {
        ensure!(
            meta.monitor.legacy() || meta.pause_pid.is_none(),
            "missing pause owner in {}",
            dir.display()
        );
    }
    Ok(())
}

pub(super) fn live(process: &Process) -> Result<bool> {
    match Process::read(process.pid) {
        Ok(actual) => Ok(process == &actual),
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => Ok(false),
        Err(e) => Err(e).context("verify monitor identity"),
    }
}

pub(super) fn legacy(pid: i32, id: Option<&str>) -> Result<bool> {
    ensure!(pid > 1, "invalid legacy monitor PID");
    let bytes = match fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => return Ok(false),
        Err(e) => return Err(e).context("verify legacy monitor"),
    };
    Ok(legacy_command(&bytes, id))
}

fn legacy_command(bytes: &[u8], id: Option<&str>) -> bool {
    let args: Vec<_> = bytes.split(|b| *b == 0).collect();
    match id {
        Some(id) => {
            args.get(1) == Some(&b"crun-shim".as_slice()) && args.windows(2).any(|pair| pair == [b"--id".as_slice(), id.as_bytes()])
        }
        None => args.get(1) == Some(&b"crun-pause".as_slice()),
    }
}

pub(super) fn pid(dir: &Path, meta: &ContainerMeta) -> Result<Option<i32>> {
    if let Some(process) = container(dir, meta)? {
        return Ok(live(&process)?.then_some(process.pid));
    }
    legacy_pid(dir, meta)
}

pub(super) fn running(dir: &Path, meta: &ContainerMeta) -> Result<bool> {
    match status(dir, meta)? {
        Status::Launching => Ok(true),
        Status::Published(process) => live(&process),
        Status::Unowned => Ok(legacy_pid(dir, meta)?.is_some()),
    }
}

fn legacy_pid(dir: &Path, meta: &ContainerMeta) -> Result<Option<i32>> {
    if !meta.monitor.legacy() || dir.join("exit.json").try_exists()? {
        return Ok(None);
    }
    let pid = match fs::read_to_string(dir.join("shim.pid")) {
        Ok(raw) => raw.trim().parse().context("invalid shim.pid")?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(legacy(pid, Some(&meta.id))?.then_some(pid))
}

pub(super) fn pause_live(meta: &SandboxMeta) -> Result<bool> {
    match (&meta.pause_owner, meta.pause_pid) {
        (Some(owner), _) => live(owner),
        (None, Some(pid)) if meta.monitor.legacy() => legacy(pid, None),
        (None, None) => Ok(false),
        _ => anyhow::bail!("missing pause owner"),
    }
}

pub(super) fn stop_pause(meta: &SandboxMeta) -> Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(pid) = meta.pause_pid {
        use std::os::fd::AsRawFd;
        // Pin first, then verify. A recycled numeric PID cannot be signalled.
        let fd = match super::sys::pidfd_open(pid) {
            Ok(fd) => fd,
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if pause_live(meta)? {
            // SAFETY: the descriptor remains open and no siginfo is supplied.
            if unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            } < 0
            {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::ESRCH) {
                    return Err(e.into());
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    ensure!(meta.pause_pid.is_none(), "pause processes require Linux");
    Ok(())
}

struct Watch {
    pods: CrunPods,
    id: String,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.pods.inner.watching.lock().unwrap().remove(&self.id);
    }
}

impl CrunPods {
    /// The helper owns waitpid, exit.json and crun until it dies. The
    /// watcher only takes over after checking the pinned process and the
    /// original attempt again under the same lock used by removal.
    pub(super) fn watch_owner(&self, meta: ContainerMeta, process: Option<Process>) -> Result<()> {
        let cgroup = self.workload_cgroup(&meta)?;
        let id = meta.id.clone();
        let dir = self.container_dir(&id);
        if dir.join("monitor.cleaned").try_exists()? || !self.inner.watching.lock().unwrap().insert(id.clone()) {
            return Ok(());
        }
        let watch = Watch { pods: self.clone(), id: id.clone() };
        tokio::spawn(async move {
            let pods = &watch.pods;
            // A restarted agent may encounter an inherited launch lock.
            let process = match process {
                Some(process) => process,
                None => loop {
                    match status(&dir, &meta) {
                        Ok(Status::Launching) => tokio::time::sleep(Duration::from_millis(20)).await,
                        Ok(Status::Published(process)) => break process,
                        Ok(Status::Unowned) => return,
                        Err(e) => {
                            eprintln!("node-agent: cannot adopt monitor for {id}: {e:#}");
                            return;
                        }
                    }
                },
            };
            // Avoid keeping a full process spec and environment per watcher.
            drop(meta);
            #[cfg(target_os = "linux")]
            if let Ok(fd) = sys::watch_pid(process.pid)
                && matches!(live(&process), Ok(true))
            {
                let _ = fd.readable().await;
            }
            loop {
                if matches!(dir.try_exists(), Ok(false)) {
                    return;
                }
                if matches!(live(&process), Ok(false)) {
                    let result = async {
                        let _guard = lock(&dir)?;
                        let Some(current) = pods.read_container_meta_strict(&id)? else {
                            return Ok(());
                        };
                        if dir.join("monitor.cleaned").try_exists()? {
                            return Ok(());
                        }
                        ensure!(
                            container(&dir, &current)?.as_ref() == Some(&process) && pods.workload_cgroup(&current)? == cgroup,
                            "monitor owner changed"
                        );
                        pods.finish_owner(&current, &dir, &cgroup).await?;
                        if read_json::<ExitRecord>(&dir.join("exit.json")).is_some_and(|exit| exit.node_oom()) {
                            pods.inner.node_oom.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        let _ = pods.inner.exits_tx.send(id.clone());
                        Ok::<_, anyhow::Error>(())
                    }
                    .await;
                    match result {
                        Ok(_) => return,
                        Err(e) => eprintln!("node-agent: retry monitor cleanup for {}: {e:#}", id),
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                } else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        });
        Ok(())
    }

    /// Keep the bundle and its logs for inspection and previous-log reads.
    /// Called only with an exclusive bundle lock. The cleanup marker is
    /// committed last so an interrupted recovery retries after restart.
    pub(super) async fn finish_owner(&self, meta: &ContainerMeta, dir: &Path, cgroup: &Path) -> Result<()> {
        ensure!(pid(dir, meta)?.is_none(), "container monitor is still alive");
        let id = &meta.id;
        let exit = dir.join("exit.json");
        if cgroup_populated(cgroup)? {
            if kill_cgroup(cgroup).is_err() {
                let _ = tokio::time::timeout(Duration::from_secs(1), self.crun(&["kill", "--all", id, "KILL"])).await;
            }
            ensure!(
                self.wait_stopped(meta, Duration::from_secs(1)).await?,
                "workload cgroup is still populated"
            );
        }
        let state = self.inner.state_root.join(id);
        if state.try_exists()? {
            self.crun(&["delete", "-f", id]).await.context("delete abandoned crun state")?;
            ensure!(!state.try_exists()?, "crun state remains for {id}");
        }
        if self.inner.images.is_some() {
            let _ = fs::remove_file(Self::attach_socket(id));
        } else {
            let _ = fs::remove_file(dir.join(super::GUEST_ATTACH_SOCKET));
        }
        let _ = fs::remove_file(dir.join("reopen.sock"));
        subpath::cleanup(dir)?;
        let rootfs = dir.join("rootfs");
        sys::unmount(&rootfs);
        ensure!(!sys::is_mount_point(&rootfs), "cannot unmount {}", rootfs.display());
        for layer in ["upper", "work"] {
            let path = dir.join(layer);
            if path.try_exists()? {
                fs::remove_dir_all(path)?;
            }
        }
        let _ = fs::remove_dir(cgroup);
        if !exit.try_exists()? {
            write_json(
                &exit,
                &serde_json::json!({
                    "exitCode": 255, "finishedAt": chrono::Utc::now().to_rfc3339(),
                    "error": "container shim exited unexpectedly"
                }),
            )?;
        }
        write_json(&dir.join("monitor.cleaned"), &true)
    }
}

#[test]
fn monitor_legacy_identity_requires_exact_role_and_id_arguments() {
    assert!(legacy_command(b"litek8s\0crun-shim\0--id\0abc\0", Some("abc")));
    assert!(legacy_command(b"litek8s\0crun-pause\0--shim-cgroup\0a\0", None));
    assert!(!legacy_command(b"litek8s\0crun-shim\0--id\0abc1\0", Some("abc")));
    assert!(!legacy_command(b"other\0--arg\0crun-pause\0", None));
}

#[tokio::test]
async fn monitor_lock_excludes_competing_teardown() -> Result<()> {
    use std::os::fd::AsRawFd;

    let dir = tempfile::tempdir()?;
    let guard = lock(dir.path())?;
    // SAFETY: F_GETFD takes only the live file descriptor and the command.
    let flags = unsafe { libc::fcntl(guard.as_raw_fd(), libc::F_GETFD) };
    assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
    assert!(try_lock(dir.path())?.is_none());
    drop(guard);
    // A parallel fork can retain the open file description until exec.
    tokio::time::timeout(Duration::from_millis(250), removal_lock(dir.path())).await??;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn monitor_rejects_reused_pid_and_executable() -> Result<()> {
    let current = Process::read(std::process::id() as i32)?;
    assert!(live(&current)?);
    assert!(!live(&Process {
        start_ticks: current.start_ticks + 1,
        ..current.clone()
    })?);
    assert!(!live(&Process {
        inode: current.inode + 1,
        ..current.clone()
    })?);
    assert!(!live(&Process {
        boot_id: "other".into(),
        ..current
    })?);
    Ok(())
}
