//! Set ownership on static local and verified CSI filesystems.
//! The administrator can name the root through a symlink or bind mount.
//! Once opened, walk only pinned descendants on that mount.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use anyhow::{Context, Result, ensure};

use super::runtime::FilesystemGroup;

type Identity = (u64, u64);

fn identity(metadata: &fs::Metadata) -> Identity {
    (metadata.dev(), metadata.ino())
}

/// Prepared volumes keep the lease until teardown. Different PV names
/// and bind aliases of the same directory must share one initialization.
#[derive(Debug)]
pub(crate) struct Lease {
    root: Identity,
    initialized: Mutex<bool>,
}

impl Lease {
    pub(super) fn matches_file(&self, file: &File) -> bool {
        file.metadata().is_ok_and(|meta| identity(&meta) == self.root)
    }

    pub(super) fn matches(&self, path: &Path) -> bool {
        path.metadata().is_ok_and(|meta| identity(&meta) == self.root)
    }
}

#[derive(Default)]
pub(super) struct LocalMounts(Mutex<HashMap<Identity, Weak<Lease>>>);

impl LocalMounts {
    pub(super) fn prepare(&self, path: &Path, group: Option<FilesystemGroup>) -> Result<Arc<Lease>> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)
            .with_context(|| format!("open local volume {}", path.display()))?;
        let metadata = dir.metadata()?;
        let root = identity(&metadata);
        ensure!(root != identity(&fs::metadata("/")?), "local volume cannot be the host root");
        let lease = {
            let mut mounts = self.0.lock().unwrap();
            mounts.retain(|_, entry| entry.strong_count() > 0);
            let entry = mounts.entry(root).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let lease = Arc::new(Lease {
                    root,
                    initialized: Mutex::new(false),
                });
                *entry = Arc::downgrade(&lease);
                lease
            })
        };
        // Serialize only this volume. A failed walk must be retried, and
        // an overlapping consumer must never take ownership from the first.
        let mut initialized = lease.initialized.lock().unwrap();
        if !*initialized && let Some(group) = group {
            apply_filesystem_group(&dir, group)?;
        }
        *initialized = true;
        drop(initialized);
        Ok(lease)
    }
}

/// The caller pins the volume root before checking the mount. Reopen the
/// descriptor for chown/chmod because CSI validation uses O_PATH.
pub(super) fn apply_filesystem_group(root: &File, group: FilesystemGroup) -> Result<()> {
    let metadata = root.metadata()?;
    ensure!(metadata.is_dir() && identity(&metadata) != identity(&fs::metadata("/")?), "invalid volume root");
    ensure!(group.gid != libc::gid_t::MAX, "invalid volume fsGroup");
    if group.only_on_mismatch && metadata.gid() == group.gid && metadata.mode() & 0o2770 == 0o2770 {
        return Ok(());
    }
    let dir = File::open(format!("/proc/self/fd/{}", root.as_raw_fd()))?;
    set_group_within_mount(&dir, group.gid, 0o660, mount_id(&dir)?, Some(0))
}

// Managed microVM volumes have a private backing and retain their
// existing hard-link semantics.
#[cfg(target_arch = "x86_64")]
pub(super) fn set_volume_group(file: File, gid: u32, mask: u32) -> Result<()> {
    let root_mount = mount_id(&file)?;
    set_group_within_mount(&file, gid, mask, root_mount, None)
}

pub(super) fn mount_id(file: &File) -> Result<u64> {
    // SAFETY: statx writes to the supplied initialized structure.
    let mut info: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_statx,
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            libc::STATX_MNT_ID,
            &raw mut info,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).context("identify the volume mount");
    }
    ensure!(info.stx_mask & libc::STATX_MNT_ID != 0, "filesystem volume has no mount identity");
    Ok(info.stx_mnt_id)
}

fn set_group_within_mount(file: &File, gid: u32, mask: u32, root_mount: u64, local_depth: Option<usize>) -> Result<()> {
    visit(file, root_mount, local_depth, &|file| {
        let mode = if file.metadata()?.is_dir() { mask | 0o2110 } else { mask };
        // SAFETY: the file is open and the sentinel preserves the current UID.
        if unsafe { libc::fchown(file.as_raw_fd(), libc::uid_t::MAX, gid) } != 0 {
            return Err(std::io::Error::last_os_error()).context("set the volume group");
        }
        let permissions = file.metadata()?.mode() & 0o7777;
        file.set_permissions(fs::Permissions::from_mode(permissions | mode))
            .context("set volume group permissions")
    })
}

pub(super) fn check_file_type(file: &File, label: &str) -> Result<()> {
    let mut bytes = [0u8; 4096];
    // SAFETY: the descriptor and writable byte buffer remain live for the call.
    let n = unsafe { libc::fgetxattr(file.as_raw_fd(), c"security.selinux".as_ptr(), bytes.as_mut_ptr().cast(), bytes.len()) };
    if n < 0 {
        return Err(std::io::Error::last_os_error()).context("read static local volume SELinux context");
    }
    let existing = std::str::from_utf8(&bytes[..n as usize])?;
    let expected = label.split(':').nth(2).context("missing container file type")?;
    ensure!(existing.split(':').nth(2) == Some(expected),
        "static local PV must be provisioned with SELinux type {expected}");
    Ok(())
}

pub(super) fn relabel_local(file: &File, label: &str) -> Result<()> {
    relabel_tree(file, label, true)
}

pub(super) fn relabel(file: &File, label: &str) -> Result<()> {
    relabel_tree(file, label, false)
}

fn relabel_tree(file: &File, label: &str, check_type: bool) -> Result<()> {
    let meta = file.metadata()?;
    ensure!(identity(&meta) != identity(&fs::metadata("/")?) &&
        (meta.is_dir() || meta.is_file() && meta.nlink() == 1), "unsafe SELinux volume root");
    visit(file, mount_id(file)?, Some(0), &|file| {
        if check_type { check_file_type(file, label)?; }
        // SAFETY: file is pinned for the call. The label length excludes any terminator.
        let rc = unsafe { libc::fsetxattr(file.as_raw_fd(), c"security.selinux".as_ptr(),
            label.as_ptr().cast(), label.len(), 0) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error()).context("set volume SELinux context");
        }
        Ok(())
    })
}

fn visit(file: &File, root_mount: u64, local_depth: Option<usize>, apply: &impl Fn(&File) -> Result<()>) -> Result<()> {
    ensure!(
        local_depth.is_none_or(|depth| depth <= 256),
        "volume exceeds directory traversal limit"
    );
    let metadata = file.metadata()?;
    if metadata.is_dir() {
        let path = format!("/proc/self/fd/{}", file.as_raw_fd());
        for entry in fs::read_dir(path)? {
            let name = CString::new(entry?.file_name().as_bytes())?;
            // SAFETY: the live directory descriptor pins the parent. O_PATH
            // lets us reject non-regular inodes before opening them for I/O.
            let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            if fd < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::NotFound {
                    continue;
                }
                return Err(error.into());
            }
            // SAFETY: openat returned a new descriptor owned here.
            let child = unsafe { File::from_raw_fd(fd) };
            let metadata = child.metadata()?;
            // A hard link may alias data outside a directory-backed PV.
            if (metadata.is_dir() || metadata.is_file() && (local_depth.is_none() || metadata.nlink() == 1))
                && mount_id(&child)? == root_mount
            {
                let pinned = format!("/proc/self/fd/{}", child.as_raw_fd());
                visit(&File::open(pinned)?, root_mount, local_depth.map(|depth| depth + 1), apply)?;
            }
        }
    }
    apply(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn group(only_on_mismatch: bool) -> Option<FilesystemGroup> {
        // SAFETY: getegid has no preconditions.
        Some(FilesystemGroup {
            gid: unsafe { libc::getegid() },
            only_on_mismatch,
        })
    }

    #[test]
    fn local_group_respects_links_and_applies_only_on_first_mount() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let volume = tmp.path().join("volume");
        fs::create_dir_all(volume.join("dir"))?;
        let file = volume.join("dir/file");
        let alias = tmp.path().join("alias");
        let external = tmp.path().join("external");
        for path in [&file, &external] {
            File::create(path)?.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        symlink(&volume, &alias)?;
        symlink(&external, volume.join("symlink"))?;
        fs::hard_link(&external, volume.join("hardlink"))?;
        let mounts = LocalMounts::default();
        let first = mounts.prepare(&alias, group(false))?;
        assert!(first.matches(&volume));
        assert_eq!(file.metadata()?.mode() & 0o777, 0o660);
        assert_eq!(volume.join("dir").metadata()?.mode() & 0o2770, 0o2770);
        assert_eq!(external.metadata()?.mode() & 0o777, 0o600);

        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        let second = mounts.prepare(&volume, group(false))?;
        assert!(Arc::ptr_eq(&first, &second));
        drop(first);
        assert_eq!(file.metadata()?.mode() & 0o777, 0o600);
        drop(second);
        drop(mounts.prepare(&volume, group(true))?);
        assert_eq!(file.metadata()?.mode() & 0o777, 0o600);
        drop(mounts.prepare(&volume, group(false))?);
        assert_eq!(file.metadata()?.mode() & 0o777, 0o660);
        Ok(())
    }

    #[test]
    fn no_group_or_read_only_mount_holds_the_first_publication() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let mounts = LocalMounts::default();
        let read_only = mounts.prepare(dir.path(), None)?;
        drop(mounts.prepare(dir.path(), group(false))?);
        assert_eq!(dir.path().metadata()?.mode() & 0o2777, 0o700);
        drop(read_only);
        drop(mounts.prepare(dir.path(), group(true))?);
        assert_eq!(dir.path().metadata()?.mode() & 0o2777, 0o2770);
        assert!(mounts.prepare(Path::new("/"), None).is_err());
        Ok(())
    }
}
