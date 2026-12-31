//! Prepare only dedicated whole disks. Keep the formatter away from the
//! device: it builds a private regular file while we hold the exclusive open.
use std::{ffi::CString, os::unix::fs::FileExt, time::Duration};

use super::super::{
    local_device, mount_slot, runtime::FilesystemGroup, selinux, volume_group, volumes::checked_dir,
};
use super::*;
use tokio::sync::watch;

mod subpath;

const SLOTS: &str = "media-volumes";

fn fd_path(file: &File) -> String {
    format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd())
}

fn active(cancel: &watch::Receiver<bool>) -> Result<()> {
    ensure!(
        !*cancel.borrow() && cancel.has_changed().is_ok(),
        "disk preparation cancelled"
    );
    Ok(())
}

// Called on a blocking thread. Helpers receive fixed arguments and a pinned
// file, never a path from a manifest. No shell or inherited terminal.
fn helper(
    program: &str,
    args: &[&str],
    file: &File,
    cancel: &watch::Receiver<bool>,
) -> Result<String> {
    active(cancel)?;
    let mut stop = cancel.clone();
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .arg(fd_path(file))
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    let output = tokio::runtime::Handle::current().block_on(async {
        tokio::select! {
            _ = stop.wait_for(|v| *v) => anyhow::bail!("disk preparation cancelled"),
            result = tokio::time::timeout(Duration::from_secs(30), command.output()) =>
                result.context("local disk tool timeout")?.context("execute local disk tool"),
        }
    })?;
    ensure!(
        output.status.success() && output.stderr.is_empty(),
        "{program} failed or reported a warning"
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn check_blank(file: &File, bytes: u64, cancel: &watch::Receiver<bool>) -> Result<()> {
    let mut buf = vec![0; 1024 * 1024];
    let mut offset = 0;
    while offset < bytes {
        active(cancel)?;
        let n = (bytes - offset).min(buf.len() as u64) as usize;
        file.read_exact_at(&mut buf[..n], offset)
            .context("scan entire local disk")?;
        ensure!(
            buf[..n].iter().all(|&b| b == 0),
            "nonzero data on unrecognized media"
        );
        offset += n as u64;
    }
    Ok(())
}

impl Assignment {
    fn prepare(
        &self,
        file: &File,
        dir: &Path,
        read_only: bool,
        cancel: &watch::Receiver<bool>,
    ) -> Result<()> {
        let uuid = &self.uuid;
        ensure!(
            uuid.len() == 36
                && uuid.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                }),
            "expected ext4 UUID"
        );
        let disk = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EXCL)
            .open(fd_path(file))
            .context("local disk already in use")?;
        self.verify(&disk)?;
        let signatures = helper(
            "wipefs",
            &["--noheadings", "--output", "TYPE"],
            &disk,
            cancel,
        )?;
        if signatures == "ext4" || self.iscsi.is_some() && signatures == "ext2" {
            return local_device::check_ext4(&disk, uuid);
        }
        ensure!(
            signatures.is_empty(),
            "foreign or ambiguous disk signatures"
        );
        ensure!(
            !read_only
                && self.format_blank
                && file.metadata()?.file_type().is_block_device()
                && disk_bytes(file)? == self.bytes
                && (16 << 20..=256 << 20).contains(&self.bytes),
            "blank formatting requires an assigned writable 16–256 MiB disk"
        );
        check_blank(&disk, self.bytes, cancel)?;
        let image = tempfile::tempfile_in(dir)?;
        image.set_len(self.bytes)?;
        helper(
            "mkfs.ext4",
            &["-q", "-U", uuid, "-E", "nodiscard"],
            &image,
            cancel,
        )?;
        local_device::check_ext4(&image, uuid)?;
        self.verify(&disk)?;
        check_blank(&disk, self.bytes, cancel)?;
        active(cancel)?;
        // Once committed, finish the bounded copy even if the Pod goes away.
        // Publish the primary superblock last. A torn copy with other data
        // and no superblock will fail the full zero scan on recovery.
        let writer = OpenOptions::new().write(true).open(fd_path(&disk))?;
        self.verify(&writer)?;
        let mut buf = vec![0; 1024 * 1024];
        let mut end = self.bytes;
        while end > 4096 {
            let start = end.saturating_sub(buf.len() as u64).max(4096);
            let chunk = &mut buf[..(end - start) as usize];
            image.read_exact_at(chunk, start)?;
            writer.write_all_at(chunk, start)?;
            end = start;
        }
        writer.sync_all()?;
        image.read_exact_at(&mut buf[..4096], 0)?;
        writer.write_all_at(&buf[..4096], 0)?;
        writer.sync_all()?;
        local_device::check_ext4(&disk, uuid)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Intent {
    disk: Assignment,
    read_only: bool,
    gid: Option<u32>,
    #[serde(default)]
    context: Option<String>,
}

impl Intent {
    fn root(&self, target: &Path) -> Result<(File, u64)> {
        // Label readback and resize need a readable descriptor, not O_PATH.
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(target)?;
        let id = mount_slot::publish_mount_id(&root, target)?;
        let meta = root.metadata()?;
        ensure!(
            meta.ino() == 2 && device_number(meta.dev()) == self.disk.device,
            "wrong ext4 mount root"
        );
        let mut stat = std::mem::MaybeUninit::uninit();
        // SAFETY: fstatvfs initializes the buffer on success.
        if unsafe { libc::fstatvfs(root.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: the syscall succeeded.
        let flags = unsafe { stat.assume_init() }.f_flag;
        ensure!(
            flags & libc::ST_NODEV != 0
                && flags & libc::ST_NOSUID != 0
                && (flags & libc::ST_RDONLY != 0) == self.read_only,
            "local mount flags changed"
        );
        if let Some(context) = &self.context {
            selinux::verify_mount_context(&root, id, context)?;
        }
        Ok((root, id))
    }

    fn shared(&self, pods: &Path) -> Result<Option<File>> {
        let table = fs::read(mount_slot::MOUNTINFO)?;
        let mut found = None;
        let bundles = pods
            .parent()
            .context("missing node root")?
            .join("crun/containers");
        for line in table.split(|&b| b == b'\n') {
            if line.split(|&b| b == b' ').nth(2) != Some(self.disk.device.as_bytes()) {
                continue;
            }
            let (_, point) = mount_slot::mount_points(line)
                .next()
                .context("invalid local mount")?;
            let target = mount_slot::mount_path(&point);
            // crun pins subpaths below the private container bundle. They
            // cannot authorize sharing; only a verified root below pods can.
            if let Ok(slot) = target.strip_prefix(&bundles) {
                let parts: Vec<_> = slot.iter().collect();
                ensure!(
                    parts.len() == 3
                        && parts[1] == "volume-subpaths"
                        && parts[2]
                            .to_str()
                            .is_some_and(|s| s.parse::<usize>().is_ok()),
                    "unexpected bundle mount"
                );
                continue;
            }
            let relative = target
                .strip_prefix(pods)
                .context("local device mounted outside agent")?;
            // A bind alone cannot authorize sharing or formatting. An
            // exclusive open also rejects a disk with only stale binds.
            if subpath::is_slot(relative) {
                continue;
            }
            let parts: Vec<_> = relative.iter().collect();
            ensure!(
                parts.len() == 4 && parts[1] == SLOTS && parts[3] == "mount",
                "foreign device mount"
            );
            let old = read_intent(target)?;
            ensure!(
                old.disk == self.disk
                    && old.context == self.context
                    && (self.gid.is_none() || old.gid == self.gid),
                "incompatible local consumer"
            );
            let (root, _) = old.root(target)?;
            if !old.read_only || found.is_none() {
                found = Some(root);
            }
        }
        Ok(found)
    }

    fn mount(&self, file: &File, target: &Path) -> Result<()> {
        mount_slot::ensure_unmounted_tree(target)?;
        ensure!(target.read_dir()?.next().is_none(), "occupied local target");
        let from = CString::new(fd_path(file))?;
        let to = CString::new(target.as_os_str().as_encoded_bytes())?;
        let flags =
            libc::MS_NODEV | libc::MS_NOSUID | if self.read_only { libc::MS_RDONLY } else { 0 };
        // The SELinux policy has canonicalized this label. MCS levels can contain commas.
        let options = self
            .context
            .as_ref()
            .map(|label| CString::new(format!("context=\"{label}\"")))
            .transpose()?;
        // SAFETY: pinned device and C strings remain live through mount.
        if unsafe {
            libc::mount(
                from.as_ptr(),
                to.as_ptr(),
                c"ext4".as_ptr(),
                flags,
                options
                    .as_ref()
                    .map_or(std::ptr::null(), |o| o.as_ptr().cast()),
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error()).context("mount local ext4 filesystem");
        }
        Ok(())
    }
}

fn read_intent(target: &Path) -> Result<Intent> {
    Ok(serde_json::from_slice(&fs::read(
        target
            .parent()
            .context("invalid local target")?
            .join("intent.json"),
    )?)?)
}

#[derive(Clone, Debug)]
pub(crate) struct Publication {
    pub(in crate::kube::agent) target: PathBuf,
    intent: Intent,
    mount: u64,
}

impl Publication {
    pub(in crate::kube::agent) fn iscsi(&self) -> Option<&iscsi::Lease> {
        self.intent.disk.iscsi.as_ref()
    }

    pub(in crate::kube::agent) fn read_only(&self) -> bool {
        self.intent.read_only
    }

    pub(in crate::kube::agent) fn identity(&self) -> (&Path, &str, u64) {
        (
            &self.intent.disk.path,
            &self.intent.disk.uuid,
            self.intent.disk.diskseq,
        )
    }

    pub(in crate::kube::agent) fn verify(&self, path: &Path) -> Result<()> {
        let pod = self
            .target
            .ancestors()
            .nth(3)
            .context("invalid publication")?;
        if let Some(lease) = self.iscsi() {
            let disk = &self.intent.disk;
            ensure!(
                disk.path == path && self.intent.root(&self.target)?.1 == self.mount,
                "iSCSI mount changed"
            );
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)?;
            disk.verify(&file)?;
            lease.verify(pod, file.metadata()?.rdev())?;
            return local_device::check_ext4(&file, &disk.uuid);
        }
        let (_lock, now, file) = assigned(pod, &self.intent.disk.pv_uid, path, "Filesystem")?;
        ensure!(
            now == self.intent.disk && self.intent.root(&self.target)?.1 == self.mount,
            "local filesystem changed"
        );
        local_device::check_ext4(&file, &now.uuid)
    }
}

pub(in crate::kube::agent) fn publish(
    pod: &Path,
    name: &str,
    uid: &str,
    path: &Path,
    read_only: bool,
    group: Option<FilesystemGroup>,
    context: Option<String>,
    cancel: watch::Receiver<bool>,
) -> Result<Publication> {
    active(&cancel)?;
    let (_lock, disk, file) = assigned(pod, uid, path, "Filesystem")?;
    publish_disk(pod, name, disk, file, read_only, group, context, cancel)
}

pub(super) fn publish_disk(
    pod: &Path,
    name: &str,
    disk: Assignment,
    file: File,
    read_only: bool,
    group: Option<FilesystemGroup>,
    context: Option<String>,
    cancel: watch::Receiver<bool>,
) -> Result<Publication> {
    active(&cancel)?;
    ensure!(
        context.is_some() == selinux::enabled(),
        "local filesystem needs a matching SELinux mount policy"
    );
    ensure!(registered::component(name), "invalid volume name");
    let base = pod.join(SLOTS);
    checked_dir(pod, &base)?;
    let guard = File::open(&base)?;
    guard.try_lock().context("local publication busy")?;
    let intent = Intent {
        disk,
        read_only,
        gid: group.map(|g| g.gid),
        context,
    };
    let target = registered::record(pod, SLOTS, name, &intent)?;
    let dir = target.parent().unwrap();
    let mounted = mount_slot::is_mounted(&fs::read(mount_slot::MOUNTINFO)?, &target);
    let shared = intent.shared(
        &pod.parent()
            .context("missing pods directory")?
            .canonicalize()?,
    )?;
    if shared.is_some() {
        local_device::check_ext4(&file, &intent.disk.uuid)?;
    } else {
        ensure!(!mounted, "unexpected mount at local target");
        intent.disk.prepare(&file, dir, read_only, &cancel)?;
    }
    active(&cancel)?;
    if !mounted {
        intent.disk.verify(&file)?;
        if read_only && let Some(root) = &shared {
            clone_read_only(root, &target)?;
        } else {
            intent.mount(&file, &target)?;
        }
    }
    let (root, mount) = intent.root(&target)?;
    let done = dir.join("initialized");
    if !done.try_exists()? {
        if let Some(group) = group
            && (shared.is_none() || mounted)
        {
            volume_group::apply_filesystem_group(&root, group)?;
        }
        File::create_new(done)?.sync_all()?;
        File::open(dir)?.sync_all()?;
    }
    Ok(Publication {
        target,
        intent,
        mount,
    })
}

pub(in crate::kube::agent) fn unpublish(pod: &Path) -> Result<()> {
    let base = pod.join(SLOTS);
    ensure!(
        pod.symlink_metadata()?.is_dir() && base.symlink_metadata()?.is_dir(),
        "invalid media directory"
    );
    let guard = File::open(&base)?;
    guard
        .try_lock()
        .context("local publication still running")?;
    for entry in base.read_dir()? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_dir(), "invalid local volume slot");
        let target = entry.path().join("mount");
        let table = fs::read(mount_slot::MOUNTINFO)?;
        subpath::detach(&target, &table)?;
        if mount_slot::is_mounted(&table, &target) {
            read_intent(&target)?.root(&target)?;
            super::super::crun::sys::unmount_image_volume(&target)?;
        }
    }
    mount_slot::ensure_unmounted_tree(&base)
}

fn disk_bytes(file: &File) -> Result<u64> {
    let mut size = 0_u64;
    // SAFETY: BLKGETSIZE64 writes a u64 to the supplied buffer.
    if unsafe { libc::ioctl(file.as_raw_fd(), 0x80081272u32 as _, &mut size) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(size)
}

fn ext4_size(file: &File) -> Result<(u64, u64)> {
    let mut sb = [0u8; 340];
    file.read_exact_at(&mut sb, 1024)?;
    let field =
        |offset: usize| u32::from_le_bytes(sb[offset..offset + 4].try_into().unwrap()) as u64;
    ensure!(field(24) <= 6, "invalid ext4 block size");
    let block = 1024u64 << field(24);
    let count = field(4) | (field(336) << 32);
    Ok((
        count.checked_mul(block).context("invalid ext4 size")?,
        block,
    ))
}

impl Publication {
    pub(in crate::kube::agent) fn growth_enabled(&self) -> bool {
        self.intent.disk.grow_to.is_some()
    }

    pub(in crate::kube::agent) fn grow(&self, bytes: u64) -> Result<()> {
        let disk = &self.intent.disk;
        ensure!(
            !self.intent.read_only && disk.grow_to == Some(bytes) && bytes > disk.bytes,
            "growth requires explicit authorization for the requested size"
        );
        let pod = self
            .target
            .ancestors()
            .nth(3)
            .context("invalid publication")?;
        let (_lock, now, file) = assigned(pod, &disk.pv_uid, &disk.path, "Filesystem")?;
        let (root, id) = self.intent.root(&self.target)?;
        ensure!(
            id == self.mount && now == *disk && disk_bytes(&file)? == bytes,
            "unexpected growth device or capacity"
        );
        local_device::check_ext4(&file, &disk.uuid)?;
        let (before, block) = ext4_size(&file)?;
        ensure!(
            bytes % block == 0 && (before == disk.bytes || before == bytes),
            "unexpected ext4 size"
        );
        if before < bytes {
            let blocks = bytes / block;
            // SAFETY: EXT4_IOC_RESIZE_FS consumes a u64 block count. This
            // operates on the pinned writable mount, never a reopened path.
            if unsafe { libc::ioctl(root.as_raw_fd(), 0x40086610, &blocks) } != 0 {
                return Err(std::io::Error::last_os_error())
                    .context("grow mounted ext4 filesystem");
            }
        }
        // SAFETY: the mounted root remains open throughout sync and readback.
        if unsafe { libc::syncfs(root.as_raw_fd()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        now.verify(&file)?;
        local_device::check_ext4(&file, &now.uuid)?;
        ensure!(
            ext4_size(&file)?.0 == bytes && self.intent.root(&self.target)?.1 == id,
            "ext4 growth not confirmed"
        );
        Ok(())
    }
}

// ext4 rejects a second mount with a conflicting superblock read-only
// flag. Restrict a detached clone before attaching it to the reader's slot.
fn clone_read_only(root: &File, target: &Path) -> Result<()> {
    use std::os::fd::FromRawFd;
    mount_slot::ensure_unmounted_tree(target)?;
    ensure!(target.read_dir()?.next().is_none(), "occupied local target");
    let path = CString::new(target.as_os_str().as_encoded_bytes())?;
    // SAFETY: root is pinned, with no recursive clone of nested mounts.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_open_tree,
            root.as_raw_fd(),
            c"".as_ptr(),
            libc::OPEN_TREE_CLONE | libc::OPEN_TREE_CLOEXEC | libc::AT_EMPTY_PATH as u32,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).context("clone local mount");
    }
    // SAFETY: open_tree returned a new descriptor.
    let tree = unsafe { File::from_raw_fd(fd as i32) };
    let attr = libc::mount_attr {
        attr_set: libc::MOUNT_ATTR_RDONLY | libc::MOUNT_ATTR_NODEV | libc::MOUNT_ATTR_NOSUID,
        attr_clr: 0,
        propagation: 0,
        userns_fd: 0,
    };
    // SAFETY: attr and the detached tree live through the syscall.
    if unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            tree.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            &attr,
            size_of::<libc::mount_attr>(),
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error()).context("restrict local mount");
    }
    // SAFETY: both the detached tree and the destination are live.
    if unsafe {
        libc::syscall(
            libc::SYS_move_mount,
            tree.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::MOVE_MOUNT_F_EMPTY_PATH,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error()).context("publish local reader");
    }
    Ok(())
}
