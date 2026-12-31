//! Linux mount and subPath operations shared by volume backends.
//! Callers authorize the backing, lock the publication and own its lifetime.
//! Bind an opened inode to a worker path before handing it to the runtime.

use std::borrow::Cow;
use std::ffi::{CString, OsStr};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::crun::sys::bind;

// Mount namespaces can differ between threads in the same process.
pub(super) const MOUNTINFO: &str = "/proc/thread-self/mountinfo";

// CSI uses the literal Pod volume name. '~' is not a valid name character,
// so native subPaths can share the Pod's slot root without sharing teardown.
pub(super) const MEDIA_PREFIX: &str = "local~";
pub(super) const NFS_PREFIX: &str = "nfs~";

type MakeDirectory = fn(&File, &OsStr, libc::mode_t) -> io::Result<()>;

pub(super) fn pin_subpath(
    published: &Path,
    relative: &Path,
    target: &Path,
    read_only: bool,
    mkdir: MakeDirectory,
) -> Result<()> {
    // Open first and keep one descriptor. A mount check of the pathname can
    // succeed, then the mount can disappear before open, and the path would
    // name the placeholder directory underneath.
    let (root, mount) = open_publish_root(published)?;
    let source =
        open_with(&root, relative, read_only, mkdir).context("resolve subPath within volume")?;
    let current = publish_mount_id(&root, published)?;
    ensure!(current == mount, "opened directory is not the visible publish mount");
    bind_subpath(&source, target, mount)
}

pub(super) fn open_publish_root(published: &Path) -> Result<(File, u64)> {
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(published)
        .with_context(|| format!("open volume publish mount {}", published.display()))?;
    let mount = publish_mount_id(&root, published)?;
    Ok((root, mount))
}

pub(super) fn publish_mount_id(root: &File, published: &Path) -> Result<u64> {
    let id = descriptor_mount_id(root)?;
    let published = published.canonicalize()?;
    let mounts = fs::read(MOUNTINFO)?;
    ensure!(
        mount_points(&mounts).any(|(mount, point)| mount == id && mount_path(&point) == published),
        "opened directory is not the visible publish mount"
    );
    Ok(id)
}

pub(super) fn descriptor_mount_id(file: &File) -> io::Result<u64> {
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

pub(super) fn open_beneath(base: &File, relative: &Path, flags: i32) -> io::Result<File> {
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

pub(super) fn open_with(
    base: &File,
    relative: &Path,
    read_only: bool,
    mkdir: MakeDirectory,
) -> io::Result<File> {
    match open_beneath(base, relative, libc::O_PATH) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !read_only => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "volume subPath is missing on a read-only volume",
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
                create_subpath(base, relative, mkdir)
            })?
            .join()
            .map_err(|_| io::Error::other("volume subPath directory creation panicked"))?
    })
}

fn create_subpath(base: &File, relative: &Path, mkdir: MakeDirectory) -> io::Result<File> {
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
                mkdir(&parent, name, mode)?;
                parent = open_beneath(base, &prefix, flags)?;
            }
        }
    }
    // Re-resolve the entire name from the volume root after creation. A
    // concurrent rename or symlink replacement cannot redirect this lookup.
    open_beneath(base, relative, libc::O_PATH)
}

pub(super) fn directory_mode(mode: u32) -> libc::mode_t {
    mode & (libc::S_ISUID | libc::S_ISGID | libc::S_ISVTX | 0o777)
}

pub(super) fn mount_points(mounts: &[u8]) -> impl Iterator<Item = (u64, Cow<'_, [u8]>)> {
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
            && let [
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                following @ ..,
            ] = tail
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

pub(super) fn mount_path(point: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(point))
}

pub(super) fn is_mounted(mounts: &[u8], path: &Path) -> bool {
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
        "a mount remains under {}",
        path.display(),
    );
    Ok(())
}

pub(super) fn bind_subpath(source: &File, target: &Path, root_mount: u64) -> Result<()> {
    ensure!(
        descriptor_mount_id(source)? == root_mount,
        "volume subPath left the publish mount"
    );
    let metadata = source.metadata()?;
    ensure!(
        metadata.is_dir() || metadata.is_file(),
        "volume subPath must be a directory or regular file"
    );
    let mounts = fs::read(MOUNTINFO)?;
    if is_mounted(&mounts, target) {
        match fs::metadata(target) {
            Ok(current) if (current.dev(), current.ino()) == (metadata.dev(), metadata.ino()) => {
                return Ok(());
            }
            Ok(_) => {}
            // A remote file handle can expire while the bind remains in
            // mountinfo. Replace that slot just like a changed inode. Never
            // treat a timeout or permission error as permission to unmount.
            Err(error) if error.raw_os_error() == Some(libc::ESTALE) => {}
            Err(error) => return Err(error.into()),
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

pub(super) fn unmount(path: &Path) -> Result<()> {
    let target = CString::new(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: target is a valid C string. A busy bind must block unpublication.
    if unsafe { libc::umount2(target.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("unmount volume subPath {}", path.display()));
    }
    Ok(())
}

pub(super) fn remove_slot(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mountinfo_keeps_escaped_and_stacked_paths() {
        let mounts = br"10 2 0:4 / /path\040with\134slash rw - tmpfs none rw
11 10 0:5 / /path\040with\134slash ro - tmpfs none ro
";
        let parsed: Vec<_> = mount_points(mounts)
            .map(|(id, path)| (id, mount_path(&path).to_owned()))
            .collect();
        let expected = PathBuf::from(r"/path with\slash");
        assert_eq!(parsed, vec![(10, expected.clone()), (11, expected)]);
    }
}
