//! Native NFS. A root-installed registration authorizes the exact endpoint.
//! Each Pod volume owns one durable intent and one private mount target.
//! Never traverse a mounted tree during recovery or Pod directory cleanup.
use std::{
    ffi::CString,
    fs::{self, File},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::{process::Command, sync::watch, time::timeout};

use super::{mount_slot, registered, volumes::checked_dir};
use crate::kube::controllers::local_volume::NfsExport;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Intent {
    pv_uid: String,
    export: NfsExport,
    read_only: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Publication {
    pub(super) target: PathBuf,
    pub(super) export: NfsExport,
    pub(super) read_only: bool,
    mount: u64,
}

// Read the local mount table instead of stat(2) on a stalled NFS server.
// Resolve only the local parent. Reject stacked mounts even on teardown.
fn mounted_at(table: &str, target: &Path) -> Result<Option<u64>> {
    let mut ids = mount_slot::mount_points(table.as_bytes())
        .filter_map(|(id, point)| (mount_slot::mount_path(&point) == target).then_some(id));
    let id = ids.next();
    ensure!(ids.next().is_none(), "stacked NFS mount");
    Ok(id)
}

fn mount_device(table: &str, id: u64) -> Result<&str> {
    let prefix = format!("{id} ");
    table
        .lines()
        .find_map(|line| line.strip_prefix(&prefix)?.split_ascii_whitespace().nth(1))
        .context("missing NFS mount device")
}

fn mount_table() -> Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(mount_slot::MOUNTINFO)?).into_owned())
}

// NFS does not provide renameat2(RENAME_NOREPLACE). Create exactly one
// component below the pinned directory and leave permission inheritance to
// the server. The common resolver reopens from the root with openat2.
fn mkdir(parent: &File, name: &std::ffi::OsStr, mode: libc::mode_t) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let name = CString::new(name.as_encoded_bytes())?;
    // SAFETY: parent is the opened directory and name a single normal component.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Ok(())
}

// The server can recycle an inode number before the client's attribute
// cache expires. Force a getattr on the existing bind before comparing
// inode numbers. Only replace a verified stale slot, never a busy mount.
fn refresh_slot(target: &Path, id: u64) -> Result<()> {
    let path = CString::new(target.as_os_str().as_encoded_bytes())?;
    // SAFETY: statx accepts a zeroed result buffer and a NUL-terminated path.
    let mut info: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_statx,
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW | libc::AT_STATX_FORCE_SYNC,
            libc::STATX_BASIC_STATS,
            &raw mut info,
        )
    };
    if rc != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESTALE) {
            return Err(error).context("refresh NFS subPath");
        }
        ensure!(
            mounted_at(&mount_table()?, target)? == Some(id),
            "NFS bind changed"
        );
        mount_slot::unmount(target)?;
    }
    Ok(())
}

// Use the Pod's volume-subpaths tree for node tooling. Never move an
// existing bind during an upgrade, or adopt two trees for one volume.
// Called under the publication lock with a canonical local volume directory.
fn slot_root(dir: &Path, table: &str) -> Result<PathBuf> {
    let pod = dir
        .parent()
        .and_then(Path::parent)
        .context("missing NFS Pod")?;
    let volume = dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("missing NFS volume")?;
    ensure!(registered::component(volume), "invalid NFS volume name");
    let legacy = dir.join("volume-subpaths");
    let root = pod.join("volume-subpaths");
    let name = format!("{}{volume}", mount_slot::NFS_PREFIX);
    let local_dir = |path: &Path| -> Result<bool> {
        ensure!(
            mounted_at(table, path)?.is_none(),
            "unexpected NFS slot parent mount"
        );
        match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.is_dir(), "invalid NFS slot parent");
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    };
    let old = local_dir(&legacy)?;
    // Older workers accepted components longer than Kubernetes volume names.
    if name.len() > 255 {
        return Ok(legacy);
    }
    let current = root.join(name);
    let exists = local_dir(&root)? && local_dir(&current)?;
    if old {
        ensure!(!exists, "ambiguous NFS subPath ownership");
        Ok(legacy)
    } else {
        Ok(current)
    }
}

impl Publication {
    // Containerd needs a stable host path. Give it a bind of the opened
    // inode, never the manifest's relative path. Hard NFS lookups can stall
    // in the kernel, so limit concurrent lookups and keep the Pod lock in
    // the lookup thread even when the caller times out or is cancelled.
    pub(super) async fn pin(
        &self,
        container: &str,
        index: usize,
        relative: &str,
    ) -> Result<PathBuf> {
        static LOOKUPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
        ensure!(registered::component(container), "invalid NFS container");
        let dir = self.target.parent().context("missing NFS directory")?;
        let lock = File::open(dir.parent().context("missing NFS Pod directory")?)?;
        lock.try_lock().context("NFS Pod publication busy")?;
        self.verify(&self.export)?;
        let table = mount_table()?;
        let slots = slot_root(dir, &table)?.join(container);
        ensure!(
            mounted_at(&table, &slots)?.is_none(),
            "unexpected NFS container mount"
        );
        checked_dir(
            dir.parent()
                .and_then(Path::parent)
                .context("missing NFS Pod")?,
            &slots,
        )?;
        let target = slots.join(index.to_string());
        let existing = mounted_at(&table, &target)?;
        if let Some(id) = existing {
            ensure!(
                mount_device(&table, id)? == mount_device(&table, self.mount)?,
                "NFS subPath mount changed"
            );
            let intent: Intent = serde_json::from_slice(&fs::read(dir.join("intent.json"))?)?;
            intent.check_mount(&table, self.mount)?;
            intent.check_target(&table, id, true)?;
        }
        let source = self.target.clone();
        let path = PathBuf::from(relative);
        let read_only = self.read_only;
        let permit = LOOKUPS.try_acquire().context("NFS subPath capacity busy")?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("nfs-subpath".into())
            .spawn(move || {
                let result = existing
                    .map(|id| refresh_slot(&target, id))
                    .transpose()
                    .and_then(|_| {
                        mount_slot::pin_subpath(&source, &path, &target, read_only, mkdir)
                    });
                drop(lock);
                drop(permit);
                let _ = tx.send(result.map(|()| target));
            })?;
        timeout(Duration::from_secs(20), rx)
            .await
            .context("NFS subPath timed out")??
    }

    pub(super) fn verify(&self, export: &NfsExport) -> Result<()> {
        ensure!(
            export == &self.export
                && mounted_at(&mount_table()?, &self.target)? == Some(self.mount),
            "NFS publication changed"
        );
        Ok(())
    }
}

impl Intent {
    fn source(&self) -> String {
        format!("{}:{}", self.export.server, self.export.path)
    }

    fn check_mount(&self, mounts: &str, id: u64) -> Result<()> {
        self.check_target(mounts, id, false)
    }

    fn check_target(&self, mounts: &str, id: u64, subpath: bool) -> Result<()> {
        let prefix = format!("{id} ");
        let line = mounts
            .lines()
            .find(|l| l.starts_with(&prefix))
            .context("NFS mount is gone")?;
        let (left, right) = line.split_once(" - ").context("invalid NFS mountinfo")?;
        let mut fields = left.split_ascii_whitespace();
        let root = fields.nth(3).context("missing NFS root")?;
        ensure!(subpath || root == "/", "unexpected NFS subtree");
        let flags = fields.nth(1).context("missing NFS mount flags")?;
        let has = |v| flags.split(',').any(|f| f == v);
        ensure!(
            has("nosuid") && has("nodev") && has(if self.read_only { "ro" } else { "rw" }),
            "unsafe NFS mount flags"
        );
        for option in &self.export.options {
            ensure!(
                has(option) || option == "sync" && right.split([',', ' ']).any(|v| v == "sync"),
                "NFS mount option missing: {option}"
            );
        }
        let mut fields = right.split_ascii_whitespace();
        let version = &self.export.version;
        let kind = fields.next();
        let source = fields.next().context("missing NFS source")?;
        let expected = self.source();
        // Linux appends the pinned object's path to the displayed NFS
        // source. Require a component boundary and the export's device.
        ensure!(
            kind == Some(if version == "3" { "nfs" } else { "nfs4" })
                && (source == expected
                    || subpath
                        && source
                            .strip_prefix(expected.trim_end_matches('/'))
                            .is_some_and(|suffix| suffix.starts_with('/'))),
            "NFS source changed"
        );
        let options = fields.next().context("missing NFS options")?;
        ensure!(
            !options.split(',').any(|v| v.starts_with("context="))
                && options.split(',').any(|v| v == format!("vers={version}"))
                && options.split(',').any(|v| v == "proto=tcp"),
            "unexpected NFS protocol"
        );
        Ok(())
    }

    fn options(&self) -> String {
        let mode = if self.read_only { "ro" } else { "rw" };
        let mut flags = format!(
            "{mode},vers={},proto=tcp,nosuid,nodev,retry=0",
            self.export.version
        );
        for option in &self.export.options {
            if !matches!(option.as_str(), "nosuid" | "nodev") {
                flags.push(',');
                flags.push_str(option);
            }
        }
        flags
    }

    async fn mount(
        &self,
        target: &Path,
        lock: &File,
        exclusive: bool,
        cancel: watch::Receiver<bool>,
    ) -> Result<()> {
        mount_slot::ensure_unmounted_tree(target)?;
        ensure!(
            target.read_dir()?.next().is_none(),
            "NFS mount target occupied"
        );
        let source = self.source();
        if exclusive {
            ensure!(
                !mount_table()?.lines().any(|l| l
                    .split_once(" - ")
                    .is_some_and(
                        |(_, r)| r.split_ascii_whitespace().nth(1) == Some(source.as_str())
                    )),
                "exclusive NFS export already mounted"
            );
        }
        let mut command = Command::new("/sbin/mount.nfs");
        command
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .arg(source)
            .arg(target)
            .arg("-o")
            .arg(self.options())
            // Keep the Pod directory locked while the child is alive, even if
            // the worker crashes between the mount syscall and verification.
            .stdin(lock.try_clone()?);
        run_helper(command, cancel, Duration::from_secs(20)).await
    }
}

async fn run_helper(
    mut command: Command,
    mut cancel: watch::Receiver<bool>,
    limit: Duration,
) -> Result<()> {
    ensure!(!*cancel.borrow(), "NFS mount cancelled");
    let mut child = command
        .kill_on_drop(true)
        .spawn()
        .context("run mount.nfs")?;
    let error = tokio::select! {
        _ = cancel.wait_for(|stop| *stop) => "NFS mount cancelled",
        result = timeout(limit, child.wait()) => match result {
            Ok(status) => {
                let status = status?;
                ensure!(status.success(), "mount.nfs failed: {status}");
                return Ok(());
            }
            Err(_) => "NFS mount timed out",
        }
    };
    child.start_kill()?;
    let _ = timeout(Duration::from_secs(2), child.wait()).await;
    bail!(error)
}

pub(super) enum Authorization<'a> {
    Claim { uid: &'a str, exclusive: bool },
    Inline { namespace: &'a str },
}

fn authorize(
    pod: &Path,
    auth: &Authorization<'_>,
    request: &NfsExport,
) -> Result<(File, NfsExport)> {
    let node = pod
        .parent()
        .and_then(Path::parent)
        .context("missing node directory")?;
    let (registry, key) = match *auth {
        Authorization::Claim { uid, .. } => ("nfs-exports", uid),
        Authorization::Inline { namespace } => ("nfs-inline", namespace),
    };
    ensure!(
        registered::component(key),
        "invalid NFS registration identity"
    );
    let dir = node.join(registry);
    registered::trusted(&dir, true).context("NFS requires node registration")?;
    let file = dir.join(format!("{key}.json"));
    registered::trusted(&file, false).context("unregistered NFS export")?;
    let lock = File::open(&file)?;
    if matches!(
        auth,
        Authorization::Claim {
            exclusive: true,
            ..
        }
    ) {
        lock.try_lock()
            .context("exclusive NFS publication in progress")?;
    }
    let bytes = fs::read(&file)?;
    let grants: Vec<NfsExport> = match auth {
        Authorization::Claim { .. } => vec![serde_json::from_slice(&bytes)?],
        Authorization::Inline { .. } => serde_json::from_slice(&bytes)?,
    };
    let export = grants
        .into_iter()
        .find(|grant| {
            let mut expected = request.clone();
            if expected.version.is_empty() {
                expected.version.clone_from(&grant.version);
            }
            matches!(grant.version.as_str(), "3" | "4.0") && &expected == grant
        })
        .context("NFS source and options do not match node registration")?;
    Ok((lock, export))
}

pub(super) async fn publish(
    pod: &Path,
    name: &str,
    auth: Authorization<'_>,
    request: NfsExport,
    read_only: bool,
    cancel: watch::Receiver<bool>,
) -> Result<Publication> {
    ensure!(registered::component(name), "invalid NFS volume name");
    let (_registration, export) = authorize(pod, &auth, &request)?;
    let (pv_uid, exclusive) = match auth {
        Authorization::Claim { uid, exclusive } => (uid, exclusive),
        Authorization::Inline { .. } => ("", false),
    };
    let intent = Intent {
        pv_uid: pv_uid.into(),
        read_only: read_only || export.read_only,
        export,
    };
    let base = pod.join("nfs-volumes");
    checked_dir(pod, &base)?;
    let lock = File::open(&base)?;
    lock.try_lock().context("NFS Pod publication busy")?;
    let dir = base.join(name);
    checked_dir(pod, &dir)?;
    let target = dir.canonicalize()?.join("mount");
    if mounted_at(&mount_table()?, &target)?.is_none() {
        registered::record(pod, "nfs-volumes", name, &intent)?;
        intent.mount(&target, &lock, exclusive, cancel).await?;
    } else {
        let old: Intent = serde_json::from_slice(&fs::read(dir.join("intent.json"))?)?;
        ensure!(old == intent, "NFS publication identity changed");
    }
    let table = mount_table()?;
    let mount = mounted_at(&table, &target)?.context("NFS target was not mounted")?;
    intent.check_mount(&table, mount)?;
    Ok(Publication {
        target,
        export: request,
        read_only: intent.read_only,
        mount,
    })
}

pub(super) fn unpublish(pod: &Path) -> Result<()> {
    let base = pod.join("nfs-volumes");
    ensure!(
        pod.symlink_metadata()?.is_dir() && base.symlink_metadata()?.is_dir(),
        "invalid NFS publication directory"
    );
    let lock = File::open(&base)?;
    lock.try_lock().context("NFS publisher still running")?;
    for entry in base.read_dir()? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_dir(), "invalid NFS volume entry");
        let dir = entry.path().canonicalize()?;
        let table = mount_table()?;
        let detach = |target: &Path, subpath| -> Result<()> {
            if let Some(id) = mounted_at(&table, target)? {
                let intent: Intent = serde_json::from_slice(&fs::read(dir.join("intent.json"))?)?;
                if subpath {
                    let root = mounted_at(&table, &dir.join("mount"))?
                        .context("NFS subPath without an export")?;
                    intent.check_mount(&table, root)?;
                    ensure!(
                        mount_device(&table, id)? == mount_device(&table, root)?,
                        "foreign NFS bind"
                    );
                }
                intent.check_target(&table, id, subpath)?;
                let path = CString::new(target.as_os_str().as_encoded_bytes())?;
                // SAFETY: the path is NUL-terminated. After container removal,
                // detach only this UID's verified mount, without waiting for RPC.
                if unsafe { libc::umount2(path.as_ptr(), libc::UMOUNT_NOFOLLOW | libc::MNT_DETACH) }
                    != 0
                {
                    return Err(std::io::Error::last_os_error()).context("detach NFS volume");
                }
            }
            Ok(())
        };
        // Enumerate the local slot parents only. Stat or canonicalize on a
        // bind target would contact the server during an outage.
        let slots = slot_root(&dir, &table)?;
        if slots.try_exists()? {
            ensure!(
                slots.symlink_metadata()?.is_dir(),
                "invalid NFS subPath directory"
            );
            for container in slots.read_dir()? {
                let container = container?;
                ensure!(
                    mounted_at(&table, &container.path())?.is_none()
                        && container.file_type()?.is_dir(),
                    "invalid NFS subPath container"
                );
                for slot in container.path().read_dir()? {
                    detach(&slot?.path(), true)?;
                }
            }
        }
        detach(&dir.join("mount"), false)?;
    }
    mount_slot::ensure_unmounted_tree(&base)
}

#[test]
fn nfs_pod_slots_recover_legacy_binds_and_refuse_ambiguous_ownership() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let pod = tmp.path().canonicalize()?;
    let dir = pod.join("nfs-volumes/data");
    fs::create_dir_all(&dir)?;
    let root = pod.join("volume-subpaths");
    let current = root.join("nfs~data");
    let legacy = dir.join("volume-subpaths");
    assert_eq!(slot_root(&dir, "")?, current);
    fs::create_dir_all(legacy.join("app/0"))?;
    assert_eq!(slot_root(&dir, "")?, legacy);
    fs::create_dir_all(current.join("app/0"))?;
    assert!(unpublish(&pod).is_err());
    fs::remove_dir_all(&legacy)?;
    assert_eq!(slot_root(&dir, "")?, current);
    let table = format!("1 0 0:1 / {} rw - tmpfs tmpfs rw", root.display());
    assert!(slot_root(&dir, &table).is_err());
    fs::rename(&root, pod.join("other"))?;
    std::os::unix::fs::symlink("other", root)?;
    assert!(unpublish(&pod).is_err());
    Ok(())
}

#[test]
fn nfs_recovery_matches_export_protocol_mount_flags_and_identity() -> Result<()> {
    let intent = Intent {
        pv_uid: "uid".into(),
        export: NfsExport {
            server: "10.0.0.2".parse()?,
            path: "/export/one".into(),
            version: "4.0".into(),
            options: Vec::new(),
            read_only: false,
        },
        read_only: false,
    };
    let table = "72 1 0:76 / /mnt rw,nodev,nosuid shared:12 - nfs4 10.0.0.2:/export/one rw,vers=4.0,proto=tcp";
    intent.check_mount(table, 72)?;
    let child = table.replace("/one ", "/one/child ");
    intent.check_target(&child, 72, true)?;
    assert!(intent.check_mount(&child, 72).is_err());
    assert!(
        intent
            .check_target(&table.replace("/one ", "/one-more "), 72, true)
            .is_err()
    );
    assert_eq!(mount_device(table, 72)?, "0:76");
    assert!(intent.check_mount(table, 7).is_err());
    for (from, to) in [
        ("nodev", "dev"),
        ("nosuid", "suid"),
        ("rw,", "ro,"),
        ("one", "two"),
        ("4.0", "4.1"),
        ("tcp", "udp"),
        ("tcp", "tcp,context=other"),
        (" / ", " /subtree "),
    ] {
        assert!(
            intent.check_mount(&table.replace(from, to), 72).is_err(),
            "{from}"
        );
    }
    Ok(())
}

#[test]
fn nfs_mount_lookup_uses_the_exact_unstacked_consumer_target() -> Result<()> {
    let table = r"8 1 0:42 / /pod\040a/data rw,nodev,nosuid - nfs 10.0.0.2:/share rw,vers=3,proto=tcp
9 1 0:42 / /pod-b/data rw,nodev,nosuid - nfs 10.0.0.2:/share rw,vers=3,proto=tcp";
    assert_eq!(mounted_at(table, Path::new("/pod a/data"))?, Some(8));
    assert_eq!(mounted_at(table, Path::new("/pod-b/data"))?, Some(9));
    assert_eq!(mounted_at(table, Path::new("/pod-b"))?, None);
    assert!(mounted_at(&format!("{table}\n{table}"), Path::new("/pod-b/data")).is_err());
    Ok(())
}

#[tokio::test]
async fn nfs_helper_cancel_timeout_failure_and_retry() -> Result<()> {
    let (stop, rx) = watch::channel(false);
    let slow = || {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("10");
        cmd
    };
    let limit = Duration::from_secs(3);
    let task = tokio::spawn(run_helper(slow(), rx, limit));
    tokio::task::yield_now().await;
    stop.send(true)?;
    let error = timeout(limit, task).await??.unwrap_err();
    assert!(error.to_string().contains("cancelled"));
    let (_stop, rx) = watch::channel(false);
    let error = run_helper(slow(), rx.clone(), Duration::from_millis(20))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("timed out"));
    assert!(
        run_helper(Command::new("/bin/false"), rx.clone(), limit)
            .await
            .is_err()
    );
    run_helper(Command::new("/bin/true"), rx, limit).await
}

#[test]
fn nfs_teardown_obeys_busy_and_retained_consumers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let pod = root.path().join("pod");
    let base = pod.join("nfs-volumes");
    fs::create_dir_all(base.join("data/mount"))?;
    let lock = File::open(&base)?;
    lock.try_lock()?;
    // Model the descriptor passed to mount.nfs surviving the publisher.
    let helper = lock.try_clone()?;
    drop(lock);
    let busy = super::remove_pod_dir(&pod, false, true).unwrap_err();
    assert!(
        matches!(
            busy.downcast_ref::<std::fs::TryLockError>(),
            Some(std::fs::TryLockError::WouldBlock)
        ),
        "{busy:#}"
    );
    // A parallel fork can also hold a copy until exec. End the simulated
    // publication explicitly instead of relying on the last close.
    helper.unlock()?;
    let retained = super::remove_pod_dir(&pod, false, false).unwrap_err();
    assert_eq!(retained.to_string(), "NFS export still in use");
    assert!(base.exists());
    super::remove_pod_dir(&pod, false, true)?;
    assert!(!pod.exists());
    Ok(())
}

/// Run only in a disposable, private mount namespace with a real server.
/// Never let TempDir recursively delete a still-mounted export on failure.
#[cfg(litek8s_fixture = "nfs")]
#[tokio::test]
async fn native_nfs_publication_lifecycle() -> Result<()> {
    use serde_json::json;
    use std::io::Write;

    let mut request = NfsExport::source(&json!({
        "server":std::env::var("LITEK8S_NFS_SERVER")?,
        "path":std::env::var("LITEK8S_NFS_PATH")?,
    }))
    .context("invalid fixture export")?;
    let root = tempfile::tempdir()?.keep();
    let registry = root.join("nfs-exports");
    fs::create_dir(&registry)?;
    let writer = root.join("pods/writer");
    let reader = root.join("pods/reader");
    let grant = registry.join("pv.json");
    let (_stop, cancel) = watch::channel(false);
    let auth = || Authorization::Claim {
        uid: "pv",
        exclusive: false,
    };
    for version in ["3", "4.0"] {
        request.version = version.to_string();
        fs::write(&grant, serde_json::to_vec(&request)?)?;
        let mount = |pod, ro| publish(pod, "data", auth(), request.clone(), ro, cancel.clone());
        let (rw, ro) = tokio::try_join!(mount(&writer, false), mount(&reader, true))?;
        assert_ne!(rw.mount, ro.mount);
        assert_eq!(mount(&writer, false).await?.mount, rw.mount);
        assert!(mount(&writer, true).await.is_err());
        let mut file = tempfile::NamedTempFile::new_in(&rw.target)?;
        file.write_all(version.as_bytes())?;
        file.as_file().sync_all()?;
        let leaf = file.path().file_name().unwrap().to_owned();
        let remote = ro.target.join(&leaf);
        assert_eq!(fs::read_to_string(&remote)?, version);
        assert_eq!(
            fs::OpenOptions::new()
                .write(true)
                .open(&remote)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
        let relative = leaf.to_str().unwrap();
        let slot = ro.pin("reader", 0, relative).await?;
        assert_eq!(
            slot,
            reader
                .canonicalize()?
                .join("volume-subpaths/nfs~data/reader/0")
        );
        let pinned = mounted_at(&mount_table()?, &slot)?.context("missing file bind")?;
        assert_eq!(fs::read_to_string(&slot)?, version);
        assert_eq!(ro.pin("reader", 0, relative).await?, slot);
        assert_eq!(mounted_at(&mount_table()?, &slot)?, Some(pinned));
        mount_slot::unmount(&slot)?;
        assert_eq!(mounted_at(&mount_table()?, &slot)?, None);
        assert_eq!(ro.pin("reader", 0, relative).await?, slot);
        assert_eq!(fs::read_to_string(&slot)?, version);
        assert!(ro.pin("reader", 1, "../outside").await.is_err());
        assert!(ro.pin("reader", 1, "missing-on-read-only").await.is_err());
        let nested = format!("{relative}-dir");
        let dir = rw.pin("writer", 0, &nested).await?;
        assert!(dir.is_dir());
        assert!(rw.pin("writer", 1, "/etc").await.is_err());
        let link = rw.target.join(format!("{relative}-link"));
        std::os::unix::fs::symlink("/etc", &link)?;
        assert!(
            rw.pin("writer", 1, link.file_name().unwrap().to_str().unwrap())
                .await
                .is_err()
        );
        fs::remove_file(link)?;
        // A replacement directory can have the same inode number but a
        // different generation. A fresh container must see the new data.
        let entry = rw.target.join(&nested);
        fs::remove_dir(&entry)?;
        fs::create_dir(&entry)?;
        fs::write(entry.join("marker"), version)?;
        let repinned = rw.pin("writer", 0, &nested).await?;
        assert_eq!(fs::read_to_string(repinned.join("marker"))?, version);
        fs::remove_file(entry.join("marker"))?;
        // Model a restart after the exported subdirectory was replaced.
        // A bind may still exist even when getattr on it returns ESTALE.
        fs::remove_dir(rw.target.join(&nested))?;
        fs::write(rw.target.join(&nested), b"replacement")?;
        let replacement = rw.pin("writer", 0, &nested).await?;
        assert_eq!(fs::read(replacement)?, b"replacement");
        fs::remove_file(rw.target.join(nested))?;
        let (handle, _) = file.keep()?;
        drop(handle);
        super::remove_pod_dir(&writer, false, true)?;
        ro.verify(&request)?;
        assert_eq!(fs::read_to_string(&remote)?, version);
        let again = mount(&writer, false).await?;
        assert_eq!(fs::read_to_string(again.target.join(&leaf))?, version);
        fs::remove_file(again.target.join(leaf))?;
        // Deletion on the server can make a pinned inode stale. Teardown
        // must work without trying to read or stat that inode again.
        assert!(mounted_at(&mount_table()?, &slot)?.is_some());
        super::remove_pod_dir(&reader, false, true)?;
        super::remove_pod_dir(&writer, false, true)?;
        mount_slot::ensure_unmounted_tree(&root)?;
    }
    fs::remove_dir_all(root)?;
    Ok(())
}
