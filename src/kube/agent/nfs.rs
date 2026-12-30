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

use super::{csi, registered};
use crate::kube::controllers::local_volume::NfsExport;

const MOUNTINFO: &str = "/proc/thread-self/mountinfo";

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
    let point = target
        .to_str()
        .context("non-UTF8 NFS target")?
        .replace('\\', r"\134")
        .replace(' ', r"\040")
        .replace('\t', r"\011")
        .replace('\n', r"\012");
    let mut ids = table.lines().filter_map(|line| {
        let mut fields = line.split_ascii_whitespace();
        let id = fields.next()?;
        (fields.nth(3)? == point).then_some(id)
    });
    let id = ids.next().map(str::parse).transpose()?;
    ensure!(ids.next().is_none(), "stacked NFS mount");
    Ok(id)
}

fn mount_table() -> Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(MOUNTINFO)?).into_owned())
}

impl Publication {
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
        let prefix = format!("{id} ");
        let line = mounts
            .lines()
            .find(|l| l.starts_with(&prefix))
            .context("NFS mount is gone")?;
        let (left, right) = line.split_once(" - ").context("invalid NFS mountinfo")?;
        let mut fields = left.split_ascii_whitespace();
        ensure!(fields.nth(3) == Some("/"), "unexpected NFS subtree");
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
        ensure!(
            fields.next() == Some(if version == "3" { "nfs" } else { "nfs4" })
                && fields.next() == Some(self.source().as_str()),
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
            flags.push(',');
            flags.push_str(option);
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
        csi::ensure_unmounted_tree(target)?;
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
    csi::checked_dir(pod, &base)?;
    let lock = File::open(&base)?;
    lock.try_lock().context("NFS Pod publication busy")?;
    let dir = base.join(name);
    csi::checked_dir(pod, &dir)?;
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
        let dir = entry.path();
        let target = dir.canonicalize()?.join("mount");
        let table = mount_table()?;
        if let Some(id) = mounted_at(&table, &target)? {
            let intent: Intent = serde_json::from_slice(&fs::read(dir.join("intent.json"))?)?;
            intent.check_mount(&table, id)?;
            let path = CString::new(target.as_os_str().as_encoded_bytes())?;
            // SAFETY: the path is NUL-terminated. After container removal,
            // detach only this UID's verified mount, without waiting for RPC.
            if unsafe { libc::umount2(path.as_ptr(), libc::UMOUNT_NOFOLLOW | libc::MNT_DETACH) }
                != 0
            {
                return Err(std::io::Error::last_os_error()).context("detach NFS volume");
            }
        }
    }
    csi::ensure_unmounted_tree(&base)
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
    assert!(super::remove_pod_dir(&pod, false, true).is_err());
    drop(lock);
    assert!(super::remove_pod_dir(&pod, false, false).is_err());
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
        let (handle, _) = file.keep()?;
        drop(handle);
        super::remove_pod_dir(&writer, false, true)?;
        ro.verify(&request)?;
        assert_eq!(fs::read_to_string(&remote)?, version);
        let again = mount(&writer, false).await?;
        assert_eq!(fs::read_to_string(again.target.join(&leaf))?, version);
        fs::remove_file(again.target.join(leaf))?;
        super::remove_pod_dir(&reader, false, true)?;
        super::remove_pod_dir(&writer, false, true)?;
        csi::ensure_unmounted_tree(&root)?;
    }
    fs::remove_dir_all(root)?;
    Ok(())
}
