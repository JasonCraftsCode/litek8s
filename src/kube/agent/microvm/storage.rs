//! Export a prepared container rootfs and its individually pinned mounts.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

use super::super::volume_group::set_volume_group;
use super::super::crun::{CrunPods, beneath, image::Image, logs, spec::ImageConfig, sys};
use super::super::runtime::{ContainerSpec, FilesystemGroup, MountSource, MountSpec, Propagation};

pub(super) fn apply_filesystem_group(runtime: &CrunPods, mounts: &[MountSpec], group: FilesystemGroup) -> Result<()> {
    for mount in mounts {
        let MountSource::Volume { name, subpath: None } = &mount.source else { continue };
        let directory = runtime.vm_volume_path(name)?;
        let volume = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY).open(&directory)?;
        let mask = if mount.read_only { 0o440 } else { 0o660 };
        let metadata = volume.metadata()?;
        let required = mask | 0o2110;
        if group.only_on_mismatch && metadata.gid() == group.gid && metadata.mode() & required == required {
            continue;
        }
        set_volume_group(volume, group.gid, mask).with_context(|| format!("apply fsGroup to microVM volume {name:?}"))?;
    }
    Ok(())
}

pub(super) fn prepare(
    runtime: &CrunPods, pod_root: &Path, attempt: &Path, scratch: &Path, log_dir: &Path,
    filesystem_group: Option<FilesystemGroup>, spec: &ContainerSpec, image: Image,
) -> Result<(ContainerSpec, ImageConfig, String)> {
    ensure!(!spec.privileged && !spec.host_pid && spec.devices.is_empty() && spec.cdi_devices.is_empty()
        && spec.block_devices.is_empty(), "microVM containers cannot use host namespaces, privilege or host devices");

    fs::create_dir_all(attempt.join("rootfs"))?;
    fs::create_dir_all(attempt.join("mounts"))?;
    fs::create_dir_all(scratch)?;
    let log_stage = attempt.join(logs::RETAINED);
    fs::create_dir(&log_stage)?;
    fs::create_dir_all(log_dir)?;
    let log_directory = beneath::open(log_dir, "", false)?;
    ensure!(log_directory.is_dir, "microVM log directory is not a directory");
    publish_mount(log_directory.fd.as_fd(), &log_stage, false)?;
    let merged = scratch.join("merged");
    fs::create_dir(&merged)?;
    runtime.vm_prepare_rootfs(&image, scratch, &merged)?;
    let root = beneath::open(&merged, "", false)?;
    publish_mount(root.fd.as_fd(), &attempt.join("rootfs"), false)?;
    let mut guest = spec.clone();
    for (index, mount) in guest.mounts.iter_mut().enumerate() {
        ensure!(mount.propagation == Propagation::Private, "microVM mount {} requires private propagation", mount.target);
        let opened = match &mount.source {
            MountSource::Tmpfs | MountSource::GuestMemory { .. } => continue,
            MountSource::Bind(source) => {
                // Pin the projection or termination log beneath this Pod's UID.
                let relative = Path::new(source).strip_prefix(pod_root)
                    .with_context(|| format!("microVM mount {} has an unsupported host source", mount.target))?;
                beneath::open_projection(pod_root, relative.to_str().context("non-UTF-8 Pod mount path")?)?
            }
            MountSource::Volume { name, subpath } => {
                let volume = runtime.vm_volume_path(name)?;
                let staging = volume.parent().context("managed volume has no private parent")?;
                beneath::open_scoped(&volume, subpath.as_deref().unwrap_or_default(), Some(staging), filesystem_group.map(|group| group.gid))?
            }
            _ => bail!("microVM mount {} has an unsupported host source", mount.target),
        };

        let metadata = File::from(opened.fd.try_clone()?).metadata()?;
        ensure!(metadata.is_dir() || metadata.is_file(), "microVM mount {} must be a regular file or directory", mount.target);
        let slot = format!("mounts/{index}");
        let target = attempt.join(&slot);
        if opened.is_dir {
            fs::create_dir(&target)?;
        } else {
            File::create_new(&target)?;
        }
        publish_mount(opened.fd.as_fd(), &target, mount.read_only)?;
        mount.source = MountSource::Bind(slot);
    }
    Ok((guest, image.config, image.id))
}

fn publish_mount(source: BorrowedFd<'_>, target: &Path, read_only: bool) -> Result<()> {
    #[repr(C)]
    struct MountAttr {
        attr_set: u64,
        attr_clr: u64,
        propagation: u64,
        userns_fd: u64,
    }
    let attr = MountAttr {
        attr_set: libc::MOUNT_ATTR_NODEV | libc::MOUNT_ATTR_NOSUID | libc::MOUNT_ATTR_NOEXEC
            | if read_only { libc::MOUNT_ATTR_RDONLY } else { 0 },
        attr_clr: 0, propagation: 0, userns_fd: 0,
    };
    let path = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: source is pinned and there is no recursive clone of submounts.
    let fd = unsafe { libc::syscall(libc::SYS_open_tree, source.as_raw_fd(), c"".as_ptr(),
        libc::OPEN_TREE_CLONE | libc::OPEN_TREE_CLOEXEC | libc::AT_EMPTY_PATH as libc::c_uint) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).context("clone detached microVM export mount");
    }
    // SAFETY: open_tree returned a new descriptor for the detached mount.
    let tree = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    // Apply the restrictions before move_mount propagates the attachment to the VMM.
    // SAFETY: tree names the new private mount and attrs is valid for the syscall.
    let rc = unsafe {
        libc::syscall(libc::SYS_mount_setattr, tree.as_raw_fd(), c"".as_ptr(), libc::AT_EMPTY_PATH,
            &raw const attr, size_of::<MountAttr>())
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("restrict microVM export {}", target.display()));
    }
    // SAFETY: the private staging path and detached mount remain valid through the syscall.
    let rc = unsafe { libc::syscall(libc::SYS_move_mount, tree.as_raw_fd(), c"".as_ptr(),
        libc::AT_FDCWD, path.as_ptr(), libc::MOVE_MOUNT_F_EMPTY_PATH) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("publish microVM export {}", target.display()));
    }
    Ok(())
}

pub(super) fn unmount_exports(attempt: &Path) -> Result<()> {
    let mounts = attempt.join("mounts");
    if mounts.try_exists()? {
        for slot in fs::read_dir(&mounts)? {
            sys::unmount_image_volume(&slot?.path())?;
        }
    }
    sys::unmount_image_volume(&attempt.join("rootfs"))?;
    sys::unmount_image_volume(&attempt.join(logs::RETAINED))
}

pub(super) fn forget_attempt(attempt: &Path, scratch: &Path) -> Result<()> {
    if attempt.try_exists()? {
        unmount_exports(attempt)?;
        fs::remove_dir_all(attempt)?;
    }
    if scratch.try_exists()? {
        sys::unmount_image_volume(&scratch.join("merged"))?;
        fs::remove_dir_all(scratch)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn filesystem_group_updates_volume_files_without_following_symlinks() -> Result<()> {
        let root = tempfile::tempdir()?;
        let volume = root.path().join("volume");
        let file = volume.join("data");
        let external = root.path().join("external");
        fs::create_dir(&volume)?;
        for path in [&file, &external] {
            File::create(path)?.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        std::os::unix::fs::symlink(&external, volume.join("link"))?;
        // SAFETY: getegid has no preconditions.
        let gid = unsafe { libc::getegid() };
        set_volume_group(File::open(&volume)?, gid, 0o660)?;
        assert_eq!(fs::metadata(&file)?.gid(), gid);
        assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o660);
        assert_ne!(fs::metadata(&volume)?.mode() & 0o2000, 0);
        assert_eq!(fs::metadata(&external)?.mode() & 0o777, 0o600);
        Ok(())
    }
}
