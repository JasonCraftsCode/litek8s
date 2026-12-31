//! Linux devices explicitly assigned by a node administrator. A PV path,
//! even one that currently points at a blank disk, is never authority.
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{iscsi, registered};
pub(super) mod block;
pub(super) mod filesystem;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    iscsi: Option<iscsi::Lease>,
    pv_uid: String,
    boot_id: String,
    diskseq: u64,
    path: PathBuf,
    device: String,
    bytes: u64,
    mode: String,
    #[serde(default)]
    uuid: String,
    #[serde(default)]
    format_blank: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grow_to: Option<u64>,
}

fn device_number(rdev: u64) -> String {
    format!("{}:{}", libc::major(rdev), libc::minor(rdev))
}

// Preserve the older PV-UID registry on enforcing workers. A device
// record selects this backend but only assigned() can authorize it.
pub(super) fn has_record(node: &Path, path: &str) -> Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    let name = format!("{}.json", device_number(meta.rdev()));
    match node.join("local-media").join(name).symlink_metadata() {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

fn diskseq(file: &File) -> Result<u64> {
    let mut seq = 0_u64;
    // SAFETY: BLKGETDISKSEQ writes one u64 to the supplied buffer.
    if unsafe { libc::ioctl(file.as_raw_fd(), 0x80081280u32 as _, &mut seq) } != 0 {
        return Err(std::io::Error::last_os_error()).context("read disk sequence");
    }
    ensure!(seq != 0, "missing disk sequence");
    Ok(seq)
}

impl Assignment {
    fn verify(&self, file: &File) -> Result<()> {
        let meta = file.metadata()?;
        let current = self.path.symlink_metadata()?;
        ensure!(
            meta.file_type().is_block_device()
                && current.file_type().is_block_device()
                && current.rdev() == meta.rdev()
                && self.device == device_number(meta.rdev())
                && self.boot_id == fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim()
                && self.diskseq == diskseq(file)?,
            "local disk identity changed"
        );
        let sys = Path::new("/sys/dev/block")
            .join(&self.device)
            .canonicalize()?;
        ensure!(
            sys.file_name() == self.path.file_name()
                && !sys.join("partition").try_exists()?
                && sys.join("holders").read_dir()?.next().is_none(),
            "not a free whole disk"
        );
        for entry in sys.read_dir()? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                ensure!(
                    !entry.path().join("partition").try_exists()?,
                    "disk has partitions"
                );
            }
        }
        let sectors: u64 = fs::read_to_string(sys.join("size"))?.trim().parse()?;
        ensure!(
            self.bytes > 0
                && sectors
                    .checked_mul(512)
                    .is_some_and(|size| size == self.bytes
                        || self.mode == "Filesystem"
                            && size > self.bytes
                            && self.grow_to == Some(size)),
            "disk capacity changed"
        );
        Ok(())
    }
}

// Key by device number so that two PV names cannot independently
// authorize the same disk. The file lock serializes first use and recovery.
fn assigned(pod: &Path, uid: &str, path: &Path, mode: &str) -> Result<(File, Assignment, File)> {
    ensure!(
        registered::component(uid)
            && path.parent() == Some(Path::new("/dev"))
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(registered::component),
        "expected a direct local device path"
    );
    let registry = pod
        .parent()
        .and_then(Path::parent)
        .context("missing node root")?
        .join("local-media");
    registered::trusted(&registry, true).context("local media registration required")?;
    let node = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = node.metadata()?;
    ensure!(
        meta.file_type().is_block_device(),
        "expected a local block device"
    );
    let record = registry.join(format!("{}.json", device_number(meta.rdev())));
    registered::trusted(&record, false).context("unassigned local device")?;
    let lock = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(record)?;
    lock.try_lock().context("local disk preparation busy")?;
    let assignment: Assignment = serde_json::from_reader(&lock)?;
    ensure!(
        assignment.iscsi.is_none()
            && assignment.pv_uid == uid
            && assignment.path == path
            && assignment.mode == mode
            && (mode != "Block" || assignment.uuid.is_empty() && !assignment.format_blank),
        "wrong PV, device or volume mode"
    );
    let file = File::open(format!("/proc/self/fd/{}", node.as_raw_fd()))?;
    assignment.verify(&file)?;
    block::check(pod, &assignment)?;
    Ok((lock, assignment, file))
}

#[derive(Debug, Clone)]
pub(crate) struct Raw {
    assignment: Assignment,
    pub(super) file: Arc<File>,
}

impl Raw {
    pub(super) fn open(pod: &Path, uid: &str, path: &Path, _reservation: File) -> Result<Self> {
        let (_lock, assignment, file) = assigned(pod, uid, path, "Block")?;
        Self::publish(pod, assignment, file)
    }

    fn publish(pod: &Path, assignment: Assignment, file: File) -> Result<Self> {
        // Share the exclusive kernel claim across consumers of this exact
        // PV. A weak entry never keeps a device open past the last consumer.
        static CLAIMS: OnceLock<Mutex<HashMap<(u64, String), Weak<File>>>> = OnceLock::new();
        let mut claims = CLAIMS.get_or_init(Default::default).lock().unwrap();
        claims.retain(|_, f| f.strong_count() != 0);
        let slot = claims
            .entry((assignment.diskseq, assignment.pv_uid.clone()))
            .or_default();
        let pinned = if let Some(existing) = slot.upgrade() {
            existing
        } else {
            let exclusive = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_EXCL)
                .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
                .context("local disk busy")?;
            let pinned = Arc::new(exclusive);
            *slot = Arc::downgrade(&pinned);
            pinned
        };
        drop(claims);
        assignment.verify(&pinned)?;
        block::publish(pod, &assignment)?;
        Ok(Self {
            assignment,
            file: pinned,
        })
    }

    pub(super) fn iscsi(&self) -> Option<&iscsi::Lease> {
        self.assignment.iscsi.as_ref()
    }

    pub(super) fn identity(&self) -> (&Path, u64) {
        (&self.assignment.path, self.assignment.diskseq)
    }

    pub(super) fn verify(&self, pod: &Path, uid: &str, path: &Path) -> Result<()> {
        if let Some(lease) = self.iscsi() {
            ensure!(
                self.assignment.pv_uid == uid && self.assignment.path == path,
                "wrong iSCSI binding"
            );
            lease.verify(pod, self.file.metadata()?.rdev())?;
            block::verify(pod, &self.assignment)?;
            return self.assignment.verify(&self.file);
        }
        let (_lock, now, _) = assigned(pod, uid, path, "Block")?;
        ensure!(now == self.assignment, "local block assignment changed");
        block::verify(pod, &now)?;
        self.assignment.verify(&self.file)
    }
}

#[cfg(all(test, litek8s_fixture = "local-media"))]
mod tests;

// Session ownership is established by the iSCSI backend. Reuse the same
// whole-disk and publication checks without minting local registrations.
pub(super) struct NetworkDisk(Assignment, File);

impl NetworkDisk {
    pub(super) fn open(
        pod: &Path,
        uid: String,
        path: PathBuf,
        bytes: u64,
        uuid: String,
        lease: iscsi::Lease,
    ) -> Result<Self> {
        ensure!(
            path.parent() == Some(Path::new("/dev"))
                && path.symlink_metadata()?.file_type().is_block_device(),
            "expected a direct iSCSI device"
        );
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        let rdev = file.metadata()?.rdev();
        lease.verify(pod, rdev)?;
        let disk = Assignment {
            iscsi: Some(lease),
            pv_uid: uid,
            path,
            bytes,
            mode: if uuid.is_empty() {
                "Block"
            } else {
                "Filesystem"
            }
            .into(),
            boot_id: fs::read_to_string("/proc/sys/kernel/random/boot_id")?
                .trim()
                .into(),
            device: device_number(rdev),
            diskseq: diskseq(&file)?,
            uuid,
            format_blank: false,
            grow_to: None,
        };
        disk.verify(&file)?;
        block::check(pod, &disk)?;
        Ok(Self(disk, file))
    }

    pub(super) fn raw(self, pod: &Path) -> Result<Raw> {
        ensure!(self.0.mode == "Block", "expected raw LUN");
        let _reservation = block::reserve(pod)?;
        Raw::publish(pod, self.0, self.1)
    }

    pub(super) fn mount(
        self,
        pod: &Path,
        name: &str,
        read_only: bool,
        group: Option<super::runtime::FilesystemGroup>,
        context: Option<String>,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> Result<filesystem::Publication> {
        ensure!(self.0.mode == "Filesystem", "expected filesystem LUN");
        filesystem::publish_disk(pod, name, self.0, self.1, read_only, group, context, cancel)
    }
}
