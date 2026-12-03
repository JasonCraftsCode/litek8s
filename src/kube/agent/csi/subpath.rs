//! Resolve CSI subpaths below the published mount and bind the opened inode
//! to a node-owned path before handing it to the container runtime.

use std::borrow::Cow;
use std::ffi::{CString, OsStr};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::super::crun::sys::bind;

// Mount namespaces can differ between threads in the same process.
const MOUNTINFO: &str = "/proc/thread-self/mountinfo";

pub(super) fn prepare(
    published: &Path,
    relative: &Path,
    target: &Path,
    read_only: bool,
) -> Result<()> {
    // Open first and keep one descriptor. A mount check of the pathname can
    // succeed, then the mount can disappear before open, and the path would
    // name the placeholder directory underneath.
    let (root, mount) = open_publish_root(published)?;
    let source =
        open_subpath(&root, relative, read_only).context("resolve CSI subPath within volume")?;
    let current = publish_mount_id(&root, published)?;
    ensure!(current == mount, "CSI publish mount is missing");
    bind_subpath(&source, target, mount)
}

pub(super) fn ensure_published(target: &Path) -> Result<()> {
    open_publish_root(target)
        .context("CSI NodePublishVolume completed but its mount is not visible on the node")?;
    Ok(())
}

fn open_publish_root(published: &Path) -> Result<(File, u64)> {
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(published)
        .with_context(|| format!("open CSI publish mount {}", published.display()))?;
    let mount = publish_mount_id(&root, published)?;
    Ok((root, mount))
}

fn publish_mount_id(root: &File, published: &Path) -> Result<u64> {
    let id = descriptor_mount_id(root)?;
    let published = published.canonicalize()?;
    let mounts = fs::read(MOUNTINFO)?;
    ensure!(
        mount_points(&mounts).any(|(mount, point)| mount == id && mount_path(&point) == published),
        "CSI publish mount is missing"
    );
    Ok(id)
}

fn descriptor_mount_id(file: &File) -> io::Result<u64> {
    let text = fs::read(format!("/proc/thread-self/fdinfo/{}", file.as_raw_fd()))?;
    for line in text.split(|byte| *byte == b'\n') {
        let Some(rest) = line.strip_prefix(b"mnt_id:") else {
            continue;
        };
        let id = std::str::from_utf8(rest.trim_ascii_start())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        return id
            .parse()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "descriptor has no mount id",
    ))
}

fn open_beneath(base: &File, relative: &Path, flags: i32) -> io::Result<File> {
    let path = CString::new(relative.as_os_str().as_encoded_bytes())?;
    // SAFETY: open_how is a Linux UAPI struct with integer fields.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_CLOEXEC | flags) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_MAGICLINKS | libc::RESOLVE_NO_XDEV;
    // SAFETY: base stays open and path and how are valid for this syscall.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            base.as_raw_fd(),
            path.as_ptr(),
            &how,
            size_of_val(&how),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat2 returned a new, owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn open_subpath(base: &File, relative: &Path, read_only: bool) -> io::Result<File> {
    match open_beneath(base, relative, libc::O_PATH) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !read_only => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "CSI subPath is missing on a read-only volume",
            ));
        }
        result => return result,
    }
    // Set the permissions at creation. Reopening a newly created name for
    // chmod could change a different inode after a concurrent rename. Use a
    // short-lived thread with a private umask for the mkdir calls.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, || {
                // SAFETY: CLONE_FS gives this thread private cwd, root and umask.
                if unsafe { libc::unshare(libc::CLONE_FS) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: the umask now belongs to this thread alone.
                unsafe { libc::umask(0) };
                create_subpath(base, relative)
            })?
            .join()
            .map_err(|_| io::Error::other("CSI subPath directory creation panicked"))?
    })
}

fn create_subpath(base: &File, relative: &Path) -> io::Result<File> {
    // Linux mkdirat inherits setgid from the parent. Supply the ordinary
    // mode and sticky bit without modifying any existing directory.
    let mode = directory_mode(base.metadata()?.mode());
    let mut parent = base.try_clone()?;
    let mut prefix = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        prefix.push(name);
        let flags = if prefix == relative {
            libc::O_PATH
        } else {
            libc::O_PATH | libc::O_DIRECTORY
        };
        match open_beneath(base, &prefix, flags) {
            Ok(opened) => {
                parent = opened;
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            Err(_) => {
                let component = CString::new(name.as_encoded_bytes())?;
                // SAFETY: parent is a confined directory and component is one path component.
                if unsafe { libc::mkdirat(parent.as_raw_fd(), component.as_ptr(), mode) } != 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                }
                parent = open_beneath(base, &prefix, flags)?;
            }
        }
    }
    // Re-resolve the entire name from the volume root after creation. A
    // concurrent rename or symlink replacement cannot redirect this lookup.
    open_beneath(base, relative, libc::O_PATH)
}

fn directory_mode(mode: u32) -> libc::mode_t {
    mode & (libc::S_ISUID | libc::S_ISGID | libc::S_ISVTX | 0o777)
}

fn mount_points(mounts: &[u8]) -> impl Iterator<Item = (u64, Cow<'_, [u8]>)> {
    mounts.split(|byte| *byte == b'\n').filter_map(|line| {
        let mut fields = line.split(|byte| *byte == b' ');
        let id = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
        let point = fields.nth(3)?;
        Some((id, unescape_mount_path(point)))
    })
}

fn unescape_mount_path(point: &[u8]) -> Cow<'_, [u8]> {
    if !point.contains(&b'\\') {
        return Cow::Borrowed(point);
    }
    let mut result = Vec::with_capacity(point.len());
    let mut rest = point;
    while let Some((&first, tail)) = rest.split_first() {
        if first == b'\\'
            && let [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', following @ ..] = tail
        {
            result.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
            rest = following;
        } else {
            result.push(first);
            rest = tail;
        }
    }
    Cow::Owned(result)
}

fn mount_path(point: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(point))
}

fn is_mounted(mounts: &[u8], path: &Path) -> bool {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    mount_points(mounts).any(|(_, point)| mount_path(&point) == canonical)
}

pub(super) fn ensure_unmounted_tree(path: &Path) -> Result<()> {
    let path = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mounts = fs::read(MOUNTINFO)?;
    ensure!(
        !mount_points(&mounts).any(|(_, point)| mount_path(&point).starts_with(&path)),
        "a mount remains under {}", path.display(),
    );
    Ok(())
}

fn bind_subpath(source: &File, target: &Path, root_mount: u64) -> Result<()> {
    ensure!(
        descriptor_mount_id(source)? == root_mount,
        "CSI subPath left the publish mount"
    );
    let metadata = source.metadata()?;
    ensure!(
        metadata.is_dir() || metadata.is_file(),
        "CSI subPath must be a directory or regular file"
    );
    let mounts = fs::read(MOUNTINFO)?;
    if is_mounted(&mounts, target) {
        let current = fs::metadata(target)?;
        if (current.dev(), current.ino()) == (metadata.dev(), metadata.ino()) {
            return Ok(());
        }
        unmount(target)?;
    }
    remove_slot(target)?;
    if metadata.is_dir() {
        fs::create_dir(target)?;
    } else {
        File::create_new(target)?;
    }
    // Bind via the pinned descriptor in this thread's mount namespace,
    // without resolving the user path again.
    bind(
        Path::new(&format!("/proc/thread-self/fd/{}", source.as_raw_fd())),
        target,
    )
}

fn unmount(path: &Path) -> Result<()> {
    let target = CString::new(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: target is a valid C string. A busy bind must block CSI unpublish.
    if unsafe { libc::umount2(target.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("unmount CSI subPath {}", path.display()));
    }
    Ok(())
}

fn remove_slot(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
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
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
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
    fs::remove_dir(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn mountinfo_keeps_escaped_and_stacked_paths() {
        let mounts = br"10 2 0:4 / /path\040with\134slash rw - tmpfs none rw
11 10 0:5 / /path\040with\134slash ro - tmpfs none ro
";
        let parsed: Vec<_> = mount_points(mounts).map(|(id, path)| (id, mount_path(&path).to_owned())).collect();
        let expected = PathBuf::from(r"/path with\slash");
        assert_eq!(parsed, vec![(10, expected.clone()), (11, expected)]);
    }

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

    #[test]
    #[ignore = "requires CAP_SYS_ADMIN and a Linux mount namespace"]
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
