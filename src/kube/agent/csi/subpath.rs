//! Resolve CSI subpaths below the published mount and bind the opened inode
//! to a node-owned path before handing it to the container runtime.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::super::crun::sys::bind;

// Mount namespaces can differ between threads in the same process.
const MOUNTINFO: &str = "/proc/thread-self/mountinfo";

pub(super) fn prepare(published: &Path, relative: &Path, target: &Path) -> Result<()> {
    let mounts = fs::read(MOUNTINFO)?;
    ensure!(
        is_mounted(&mounts, published),
        "CSI publish mount is missing"
    );
    let base = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(published)?;
    let source = open_subpath(&base, relative).context("resolve CSI subPath within volume")?;
    bind_subpath(&source, target, &mounts)
}

fn open_beneath(base: &File, relative: &Path, flags: i32) -> io::Result<File> {
    let path = CString::new(relative.as_os_str().as_encoded_bytes())?;
    // SAFETY: open_how is a Linux UAPI struct with integer fields.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_CLOEXEC | flags) as u64;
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

fn open_subpath(base: &File, relative: &Path) -> io::Result<File> {
    match open_beneath(base, relative, 0) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        result => return result,
    }
    let mode = (base.metadata()?.mode() & 0o777) as libc::mode_t;
    let mut parent = base.try_clone()?;
    let mut prefix = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        prefix.push(name);
        let flags = if prefix == relative {
            0
        } else {
            libc::O_DIRECTORY
        };
        match open_beneath(base, &prefix, flags) {
            Ok(opened) => {
                parent = opened;
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            Err(_) => {
                let name = CString::new(name.as_encoded_bytes())?;
                // SAFETY: parent is a confined directory and name is one path component.
                if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode) } != 0 {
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
    open_beneath(base, relative, 0)
}

fn is_mounted(mounts: &[u8], path: &Path) -> bool {
    // CSI publish and bind paths consist of node-owned ASCII components.
    let path = path.as_os_str().as_encoded_bytes();
    mounts
        .split(|&b| b == b'\n')
        .any(|line| line.split(|&b| b == b' ').nth(4) == Some(path))
}

fn bind_subpath(source: &File, target: &Path, mounts: &[u8]) -> Result<()> {
    let metadata = source.metadata()?;
    ensure!(
        metadata.is_dir() || metadata.is_file(),
        "CSI subPath must be a directory or regular file"
    );
    if is_mounted(mounts, target) {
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
    // Bind via the open descriptor, without resolving the user path again.
    bind(
        Path::new(&format!("/proc/self/fd/{}", source.as_raw_fd())),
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
    use std::os::unix::fs::symlink;

    #[test]
    fn csi_subpath_opens_and_creates_only_within_the_volume() {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("volume");
        fs::create_dir(&volume).unwrap();
        let base = File::open(&volume).unwrap();
        let created = open_subpath(&base, Path::new("parent/new")).unwrap();
        fs::write(volume.join("parent/new/proof"), "data").unwrap();
        symlink("parent/new", volume.join("inside")).unwrap();
        let file = open_subpath(&base, Path::new("inside/proof")).unwrap();
        assert!(file.metadata().unwrap().is_file());
        assert!(created.metadata().unwrap().is_dir());

        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, volume.join("absolute-link")).unwrap();
        symlink("../outside", volume.join("relative-link")).unwrap();
        for link in ["absolute-link", "relative-link"] {
            assert!(open_subpath(&base, Path::new(link)).is_err());
            assert!(open_subpath(&base, &Path::new(link).join("missing")).is_err());
        }
        assert!(!outside.join("missing").exists());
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
        let source = open_subpath(&File::open(&published).unwrap(), Path::new("file")).unwrap();
        fs::rename(published.join("file"), published.join("original")).unwrap();
        symlink(&outside, published.join("file")).unwrap();

        bind_subpath(&source, &slot, &fs::read(MOUNTINFO).unwrap()).unwrap();
        drop(source);
        assert_eq!(fs::read_to_string(&slot).unwrap(), "volume data");
        assert!(prepare(&published, Path::new("file"), &slot).is_err());
        fs::remove_file(published.join("file")).unwrap();
        fs::write(published.join("file"), "new volume data").unwrap();
        prepare(&published, Path::new("file"), &slot).unwrap();
        prepare(&published, Path::new("file"), &slot).unwrap();
        assert_eq!(fs::read_to_string(&slot).unwrap(), "new volume data");

        let busy = File::open(&slot).unwrap();
        assert!(cleanup(&root).is_err());
        assert_eq!(fs::read_to_string(&slot).unwrap(), "new volume data");
        drop(busy);
        cleanup(&root).unwrap();
        assert!(!is_mounted(&fs::read(MOUNTINFO).unwrap(), &slot));
        assert!(!root.exists());
        assert_eq!(
            fs::read_to_string(published.join("original")).unwrap(),
            "volume data"
        );
        unmount(&published).unwrap();
    }
}
