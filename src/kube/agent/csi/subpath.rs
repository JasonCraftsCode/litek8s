//! Resolve CSI subpaths below the published mount and bind the opened inode
//! to a node-owned path before handing it to the container runtime.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use super::super::mount_slot::{
    MOUNTINFO, MEDIA_PREFIX, NFS_PREFIX, directory_mode, is_mounted, open_beneath, open_publish_root,
    pin_subpath, publish_mount_id, remove_slot, unmount,
};

pub(in crate::kube::agent) fn prepare(published: &Path, relative: &Path, target: &Path, read_only: bool) -> Result<()> {
    pin_subpath(published, relative, target, read_only, mkdir_with_mode)
}

fn published_root(target: &Path) -> Result<(File, u64)> {
    open_publish_root(target)
        .context("CSI publish mount is missing")
        .context("CSI NodePublishVolume completed but its mount is not visible on the node")
}

pub(super) fn ensure_published(target: &Path) -> Result<()> {
    published_root(target)?;
    Ok(())
}

/// Keep the journal operation locked even if the Pod worker is cancelled
/// while the blocking ownership walk is still in progress.
pub(super) async fn finish_publish(
    target: &Path,
    group: Option<super::super::runtime::FilesystemGroup>,
    label: super::selinux::Label,
    operation: tokio::sync::OwnedMutexGuard<()>,
) -> Result<()> {
    if group.is_none() && label == Default::default() { return ensure_published(target) }
    let (root, mount) = published_root(target)?;
    let target = target.to_owned();
    tokio::task::spawn_blocking(move || {
        let _operation = operation;
        label.finish(&root, mount)?;
        if let Some(group) = group {
            super::super::volume_group::apply_filesystem_group(&root, group)
                .context("apply fsGroup to CSI filesystem")?;
        }
        ensure!(publish_mount_id(&root, &target)? == mount, "CSI publish mount changed");
        Ok(())
    }).await?
}

#[cfg(test)]
fn open_subpath(base: &File, relative: &Path, read_only: bool) -> io::Result<File> {
    super::super::mount_slot::open_with(base, relative, read_only, mkdir_with_mode)
}

fn mkdir_with_mode(parent: &File, name: &OsStr, mode: libc::mode_t) -> io::Result<()> {
    // Prepare the mode on a temporary sibling. A failed chmod, a lost
    // notification or a parent mode change must never leave a partially
    // created directory at the name another Pod will resolve.
    let temporary = CString::new(format!(".litek8s-subpath-{}", super::super::crun::image::random_hex(16)))?;
    let name = CString::new(name.as_encoded_bytes())?;
    let inherited = parent.metadata()?.mode() & libc::S_ISGID;
    let set_id = mode & (libc::S_ISUID | libc::S_ISGID);
    // mkdirat inherits setgid from the immediate parent and cannot set the
    // set-ID bits independently. The creation event identifies the precise
    // inode to chmod even if the new directory is renamed.
    let creation = if inherited != set_id {
        // open_by_handle_at expects a directory opened for reading. The
        // path descriptor remains the authority for locating that directory.
        let mount = open_beneath(parent, Path::new("."), libc::O_RDONLY | libc::O_DIRECTORY)?;
        let events = watch_creation(&mount)?;
        Some((mount, events))
    } else {
        None
    };
    // SAFETY: parent is a confined directory and temporary is one component.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), temporary.as_ptr(), mode) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        if let Some((mount, events)) = creation {
            chmod_created(&mount, events, mode)?;
        }
        publish_directory(parent, &temporary, &name, mode)
    })();
    // The only cleanup is rmdir of our unique temporary name. Files and
    // directories placed inside it by another process are left intact.
    // SAFETY: temporary is a single generated name inside parent.
    unsafe { libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), libc::AT_REMOVEDIR) };
    result
}

fn publish_directory(parent: &File, temporary: &CStr, name: &CStr, mode: libc::mode_t) -> io::Result<()> {
    let staged = Path::new(OsStr::from_bytes(temporary.to_bytes()));
    let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    let staged = open_beneath(parent, staged, flags)?.metadata()?;
    if directory_mode(staged.mode()) != mode {
        return Err(io::Error::other("staged CSI subPath mode differs from the volume root"));
    }
    // SAFETY: both paths are individual names in the same pinned directory.
    if unsafe {
        libc::syscall(
            libc::SYS_renameat2, parent.as_raw_fd(), temporary.as_ptr(),
            parent.as_raw_fd(), name.as_ptr(), libc::RENAME_NOREPLACE,
        )
    } < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::AlreadyExists { Ok(()) } else { Err(error) };
    }
    let published = open_beneath(parent, Path::new(OsStr::from_bytes(name.to_bytes())), flags)?.metadata()?;
    if (staged.dev(), staged.ino()) != (published.dev(), published.ino()) || directory_mode(published.mode()) != mode {
        return Err(io::Error::other("staged CSI subPath changed before publication"));
    }
    Ok(())
}

fn watch_creation(parent: &File) -> io::Result<File> {
    // SAFETY: these fanotify flags request the new child's file handle.
    let fd = unsafe {
        libc::fanotify_init(
            libc::FAN_CLOEXEC
                | libc::FAN_NONBLOCK
                | libc::FAN_REPORT_TID
                | libc::FAN_REPORT_DFID_NAME_TARGET,
            0,
        )
    };
    if fd < 0 {
        return Err(directory_creation_error("watch CSI subPath creation"));
    }
    // SAFETY: events owns this new descriptor.
    let events = unsafe { File::from_raw_fd(fd) };
    // SAFETY: both descriptors are live and the path refers to the pinned parent.
    if unsafe {
        libc::fanotify_mark(
            fd,
            libc::FAN_MARK_ADD | libc::FAN_MARK_ONLYDIR,
            libc::FAN_CREATE | libc::FAN_ONDIR,
            parent.as_raw_fd(),
            c".".as_ptr(),
        )
    } < 0
    {
        return Err(directory_creation_error("mark the CSI subPath parent"));
    }
    Ok(events)
}

fn chmod_created(parent: &File, mut events: File, mode: libc::mode_t) -> io::Result<()> {
    let mut buffer = [0; 8192];
    // SAFETY: gettid takes no arguments and does not access user memory.
    let thread = unsafe { libc::gettid() };
    // The creation event is queued before mkdir returns, potentially after
    // events from other threads. Bound the number of reads under contention.
    for _ in 0..512 {
        let n = events.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if let Some(handle) = created_directory_handle(&buffer[..n], thread) {
            return chmod_handle(parent, handle, mode);
        }
    }
    Err(io::Error::other("could not identify the created CSI subPath directory"))
}

fn chmod_handle(parent: &File, handle: &[u8], mode: libc::mode_t) -> io::Result<()> {
    // SAFETY: handle contains the complete record, including its variable
    // bytes. open_by_handle_at reads the record and opens it on parent's mount.
    let fd = unsafe {
        libc::open_by_handle_at(
            parent.as_raw_fd(),
            handle.as_ptr().cast_mut().cast(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(directory_creation_error("open the created CSI subPath by handle"));
    }
    // SAFETY: created owns the new descriptor until after fchmod returns.
    let created = unsafe { File::from_raw_fd(fd) };
    if unsafe { libc::fchmod(created.as_raw_fd(), mode) } < 0 {
        return Err(directory_creation_error("set the mode on the created CSI subPath"));
    }
    Ok(())
}

fn directory_creation_error(operation: &str) -> io::Error {
    let error = io::Error::last_os_error();
    io::Error::new(error.kind(), format!("{operation}: {error}"))
}

fn created_directory_handle(mut events: &[u8], thread: libc::pid_t) -> Option<&[u8]> {
    while events.len() >= size_of::<libc::fanotify_event_metadata>() {
        // SAFETY: the buffer contains a complete integer-only metadata header.
        let event = unsafe {
            events
                .as_ptr()
                .cast::<libc::fanotify_event_metadata>()
                .read_unaligned()
        };
        let metadata = usize::from(event.metadata_len);
        let length = event.event_len as usize;
        if event.vers != libc::FANOTIFY_METADATA_VERSION
            || event.mask & libc::FAN_Q_OVERFLOW != 0
            || metadata < size_of::<libc::fanotify_event_metadata>()
        {
            return None;
        }
        let mut info = events.get(metadata..length)?;
        events = events.get(length..)?;
        let created_directory = libc::FAN_CREATE | libc::FAN_ONDIR;
        if event.pid != thread || event.mask & created_directory != created_directory {
            continue;
        }
        while info.len() >= size_of::<libc::fanotify_event_info_header>() {
            // SAFETY: the record contains a complete integer-only info header.
            let header = unsafe {
                info.as_ptr()
                    .cast::<libc::fanotify_event_info_header>()
                    .read_unaligned()
            };
            let length = usize::from(header.len);
            if length < size_of::<libc::fanotify_event_info_header>() {
                return None;
            }
            if header.info_type == libc::FAN_EVENT_INFO_TYPE_FID {
                let handle = info.get(size_of::<libc::fanotify_event_info_fid>()..length)?;
                let bytes = u32::from_ne_bytes(handle.get(..4)?.try_into().ok()?) as usize;
                let total = size_of::<libc::file_handle>().checked_add(bytes)?;
                return handle.get(..total);
            }
            info = info.get(length..)?;
        }
        return None;
    }
    None
}

pub(super) fn cleanup(root: &Path) -> Result<()> {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let mounts = fs::read(MOUNTINFO)?;
    cleanup_dir(root, &mounts, 3)
}

fn cleanup_dir(dir: &Path, mounts: &[u8], depth: usize) -> Result<()> {
    ensure!(
        fs::symlink_metadata(dir)?.is_dir() && !is_mounted(mounts, dir),
        "unexpected CSI subPath directory {}",
        dir.display()
    );
    let mut shared = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if depth == 3 && [NFS_PREFIX, MEDIA_PREFIX].iter().any(|prefix| entry.file_name().as_bytes().starts_with(prefix.as_bytes())) {
            // The native publisher checks its own mount identity under its
            // Pod lock. Even a stat of one of its binds can wait for RPC.
            shared = true;
            continue;
        }
        let path = entry.path();
        if depth > 1 {
            cleanup_dir(&path, mounts, depth - 1)?;
        } else {
            if is_mounted(mounts, &path) {
                unmount(&path)?;
            }
            // Never recursively remove a bind target, even if unmount failed.
            remove_slot(&path)?;
        }
    }
    if !shared {
        fs::remove_dir(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(litek8s_fixture = "mounts")]
    use super::super::super::{crun::sys::bind, mount_slot::{bind_subpath, descriptor_mount_id, ensure_unmounted_tree}};
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn csi_subpath_opens_and_creates_only_within_the_volume() {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("volume");
        fs::create_dir(&volume).unwrap();
        let base = File::open(&volume).unwrap();
        let created = open_subpath(&base, Path::new("parent/new"), false).unwrap();
        fs::write(volume.join("parent/new/proof"), "data").unwrap();
        symlink("parent/new", volume.join("inside")).unwrap();
        let file = open_subpath(&base, Path::new("inside/proof"), false).unwrap();
        assert!(file.metadata().unwrap().is_file());
        assert!(created.metadata().unwrap().is_dir());

        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, volume.join("absolute-link")).unwrap();
        symlink("../outside", volume.join("relative-link")).unwrap();
        for link in ["absolute-link", "relative-link"] {
            assert!(open_subpath(&base, Path::new(link), false).is_err());
            assert!(open_subpath(&base, &Path::new(link).join("missing"), false).is_err());
        }
        assert!(!outside.join("missing").exists());
    }

    #[test]
    fn csi_subpath_restores_new_directory_mode_and_keeps_existing() {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("volume");
        fs::create_dir(&volume).unwrap();
        let mode = 0o777 | libc::S_ISGID;
        fs::set_permissions(&volume, fs::Permissions::from_mode(mode)).unwrap();
        let base = File::open(&volume).unwrap();
        let keep = volume.join("keep");
        fs::create_dir(&keep).unwrap();
        fs::set_permissions(&keep, fs::Permissions::from_mode(0o700)).unwrap();

        open_subpath(&base, Path::new("keep"), false).unwrap();
        open_subpath(&base, Path::new("fresh/nested"), false).unwrap();

        assert_eq!(fs::metadata(&keep).unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            directory_mode(fs::metadata(volume.join("fresh")).unwrap().mode()),
            mode
        );
        assert_eq!(
            directory_mode(fs::metadata(volume.join("fresh/nested")).unwrap().mode()),
            mode
        );
    }

    #[test]
    fn csi_subpath_does_not_publish_a_directory_with_an_unexpected_mode() {
        let dir = tempfile::tempdir().unwrap();
        let parent = File::open(dir.path()).unwrap();
        let staged = dir.path().join("temporary");
        let destination = dir.path().join("destination");
        fs::create_dir(&staged).unwrap();
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(publish_directory(&parent, c"temporary", c"destination", 0o2755).is_err());
        assert!(!destination.exists());
        assert!(staged.exists());

        fs::create_dir(&destination).unwrap();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o700)).unwrap();
        publish_directory(&parent, c"temporary", c"destination", 0o755).unwrap();
        assert_eq!(directory_mode(fs::metadata(&destination).unwrap().mode()), 0o700);
        assert!(staged.exists());
    }

    #[test]
    fn csi_subpath_read_only_source_does_not_create_a_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("volume");
        fs::create_dir(&volume).unwrap();
        let base = File::open(&volume).unwrap();
        fs::create_dir(volume.join("present")).unwrap();

        let missing = open_subpath(&base, Path::new("missing/child"), true).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(!volume.join("missing").exists());
        assert!(
            open_subpath(&base, Path::new("present"), true)
                .unwrap()
                .metadata()
                .unwrap()
                .is_dir()
        );
    }

    #[test]
    fn csi_subpath_prepare_requires_the_opened_publish_mount() {
        let dir = tempfile::tempdir().unwrap();
        let published = dir.path().join("volume");
        fs::create_dir(&published).unwrap();
        let error = prepare(
            published.as_path(),
            Path::new("child"),
            &dir.path().join("slot"),
            false,
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("publish mount"), "{message}");
        assert!(!published.join("child").exists());
    }

    #[tokio::test]
    async fn csi_group_policy_never_changes_an_unmounted_placeholder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let group = super::super::super::runtime::FilesystemGroup {
            gid: dir.path().metadata()?.gid(),
            only_on_mismatch: false,
        };
        let operations = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        let err = finish_publish(dir.path(), Some(group), Default::default(), operations.lock_owned().await).await.unwrap_err();
        assert!(format!("{err:#}").contains("CSI publish mount is missing"));
        assert_eq!(dir.path().metadata()?.mode() & 0o2777, 0o700);
        Ok(())
    }

    #[test]
    fn csi_subpath_cleanup_leaves_native_slots_to_their_owner() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("volume-subpaths");
        let native = root.join("nfs~data/app/0");
        fs::create_dir_all(&native)?;
        fs::create_dir_all(root.join("local~data/app/0"))?;
        fs::create_dir_all(root.join("nfs-data/app/0"))?;
        cleanup(&root)?;
        cleanup(&root)?;
        assert!(native.is_dir());
        assert!(root.join("local~data/app/0").is_dir());
        assert!(!root.join("nfs-data").exists());
        Ok(())
    }

    #[test]
    fn csi_subpath_cleanup_removes_unmounted_placeholders_and_retries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("volume-subpaths");
        let container = root.join("data/app");
        fs::create_dir_all(container.join("0")).unwrap();
        File::create(container.join("1")).unwrap();
        cleanup(&root).unwrap();
        cleanup(&root).unwrap();
        assert!(!root.exists());
    }

    #[cfg(litek8s_fixture = "mounts")]
    fn check_created_directory_mode(root: &Path) {
        let parent = root.join("existing");
        fs::create_dir(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        let mode = 0o2777;
        fs::set_permissions(root, fs::Permissions::from_mode(mode)).unwrap();
        let root = File::open(root).unwrap();
        let child = open_subpath(&root, Path::new("existing/child"), false).unwrap();
        assert_eq!(directory_mode(child.metadata().unwrap().mode()), mode);
        assert_eq!(directory_mode(fs::metadata(&parent).unwrap().mode()), 0o755);

        let replacement = parent.join("replacement");
        fs::create_dir(&replacement).unwrap();
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();
        let parent_fd = File::open(&parent).unwrap();
        let events = watch_creation(&parent_fd).unwrap();
        let created = parent.join("created");
        let moved = parent.join("moved");
        fs::create_dir(&created).unwrap();
        fs::rename(&created, &moved).unwrap();
        fs::rename(&replacement, &created).unwrap();
        chmod_created(&parent_fd, events, mode).unwrap();
        assert_eq!(directory_mode(fs::metadata(&moved).unwrap().mode()), mode);
        assert_eq!(
            directory_mode(fs::metadata(&created).unwrap().mode()),
            0o700
        );
    }

    #[cfg(litek8s_fixture = "mounts")]
    #[test]
    fn csi_subpath_bind_pins_inode_and_cleans_up() {
        // SAFETY: isolate the calling test thread's mounts from the rest of the system.
        assert_eq!(unsafe { libc::unshare(libc::CLONE_NEWNS) }, 0);
        // SAFETY: valid strings and a propagation-only mount operation.
        assert_eq!(
            unsafe {
                libc::mount(
                    std::ptr::null(),
                    c"/".as_ptr(),
                    std::ptr::null(),
                    libc::MS_REC | libc::MS_PRIVATE,
                    std::ptr::null(),
                )
            },
            0
        );

        let dir = tempfile::tempdir().unwrap();
        let published = dir.path().join("volume");
        let outside = dir.path().join("outside");
        let root = dir.path().join("volume-subpaths");
        let slot = root.join("data/app/0");
        fs::create_dir(&published).unwrap();
        fs::create_dir_all(slot.parent().unwrap()).unwrap();
        fs::write(published.join("file"), "volume data").unwrap();
        fs::write(&outside, "outside data").unwrap();
        bind(&published, &published).unwrap();
        assert!(is_mounted(&fs::read(MOUNTINFO).unwrap(), &published));
        check_created_directory_mode(&published);
        let source =
            open_subpath(&File::open(&published).unwrap(), Path::new("file"), false).unwrap();
        fs::rename(published.join("file"), published.join("original")).unwrap();
        symlink(&outside, published.join("file")).unwrap();

        let mount = descriptor_mount_id(&source).unwrap();
        bind_subpath(&source, &slot, mount).unwrap();
        drop(source);
        assert_eq!(fs::read_to_string(&slot).unwrap(), "volume data");
        assert!(prepare(&published, Path::new("file"), &slot, false).is_err());
        fs::remove_file(published.join("file")).unwrap();
        fs::write(published.join("file"), "new volume data").unwrap();
        prepare(&published, Path::new("file"), &slot, false).unwrap();
        prepare(&published, Path::new("file"), &slot, true).unwrap();
        assert_eq!(fs::read_to_string(&slot).unwrap(), "new volume data");
        assert!(
            prepare(
                &published,
                Path::new("absent"),
                &root.join("data/app/2"),
                true
            )
            .is_err()
        );
        assert!(!published.join("absent").exists());

        let busy = File::open(&slot).unwrap();
        assert!(ensure_unmounted_tree(&root).is_err());
        assert!(cleanup(&root).is_err());
        assert_eq!(fs::read_to_string(&slot).unwrap(), "new volume data");
        drop(busy);
        cleanup(&root).unwrap();
        ensure_unmounted_tree(&root).unwrap();
        assert!(!is_mounted(&fs::read(MOUNTINFO).unwrap(), &slot));
        assert!(!root.exists());
        assert_eq!(
            fs::read_to_string(published.join("original")).unwrap(),
            "volume data"
        );
        unmount(&published).unwrap();

        bind(&published, &published).unwrap();
        let (pinned_root, _) = open_publish_root(&published).unwrap();
        let path = CString::new(published.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the target is a valid C string in this test's private namespace.
        assert_eq!(unsafe { libc::umount2(path.as_ptr(), libc::MNT_DETACH) }, 0);
        assert!(publish_mount_id(&pinned_root, &published).is_err());
        let created = published.join("created");
        assert!(
            prepare(
                &published,
                Path::new("created"),
                &dir.path().join("slot"),
                false
            )
            .is_err()
        );
        assert!(
            !created.exists(),
            "an unmounted publish root must not gain a subpath"
        );
    }
}
