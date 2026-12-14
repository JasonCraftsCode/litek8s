//! Prepare named volume paths relative to opened directories.

use std::ffi::{CStr, CString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path};

use anyhow::{Context, Result, ensure};

pub(super) fn open_root(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("open CRI volume root {}", path.display()))
}

pub(super) fn prepare_subpath(root: &File, relative: &Path) -> Result<()> {
    ensure!(
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            && !relative.as_os_str().is_empty(),
        "invalid CRI volume subpath"
    );
    let mut parts = relative.components().peekable();
    let mut parent = root.try_clone()?;
    while let Some(Component::Normal(part)) = parts.next() {
        let part = CString::new(part.as_encoded_bytes())?;
        let last = parts.peek().is_none();
        let flags = if last { 0 } else { libc::O_DIRECTORY };
        let opened = match open_at(&parent, &part, flags) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                use std::os::unix::fs::PermissionsExt;
                let sticky = root.metadata()?.permissions().mode() & 0o1000;
                make_dir(&parent, &part, last, sticky)?;
                open_at(&parent, &part, flags)?
            }
            result => result?,
        };
        let metadata = opened.metadata()?;
        ensure!(
            metadata.is_dir() || (last && metadata.is_file()),
            "CRI volume subpath must be a directory or regular file"
        );
        parent = opened;
    }
    Ok(())
}

fn open_at(parent: &File, part: &CStr, flags: libc::c_int) -> io::Result<File> {
    #[cfg(target_os = "linux")]
    let access = libc::O_PATH;
    #[cfg(not(target_os = "linux"))]
    let access = libc::O_RDONLY | libc::O_NONBLOCK;
    // SAFETY: parent is open and part is a single component.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            part.as_ptr(),
            flags | access | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a fresh, owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn make_dir(parent: &File, part: &CStr, world_writable: bool, sticky: u32) -> io::Result<()> {
    let create = || {
        // SAFETY: parent is open and part is a single component.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), part.as_ptr(), (0o777 | sticky) as libc::mode_t) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::AlreadyExists {
            return Ok(());
        }
        Err(error)
    };
    if !world_writable || !cfg!(target_os = "linux") {
        return create();
    }
    #[cfg(target_os = "linux")]
    {
        // Set the leaf's mode at creation. A later lookup for chmod could
        // select a different inode after a concurrent rename.
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .spawn_scoped(scope, || {
                    // SAFETY: CLONE_FS gives this thread a private umask.
                    if unsafe { libc::unshare(libc::CLONE_FS) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    // SAFETY: this thread no longer shares its umask.
                    unsafe { libc::umask(0) };
                    create()
                })?
                .join()
                .map_err(|_| io::Error::other("CRI subpath directory creation panicked"))?
        })
    }
    #[cfg(not(target_os = "linux"))]
    unreachable!()
}
