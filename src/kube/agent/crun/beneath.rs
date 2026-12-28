//! Paths inside a volume that its containers can write to, resolved one
//! component at a time without following symlinks. A container can replace
//! any directory of a subPath with a symlink to the node's files, so the
//! agent must neither create, chmod nor mount through one (CVE-2017-1002101).

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use anyhow::{Context, Result, bail};

/// A file or directory opened under a volume.
pub(crate) struct Opened {
    pub fd: OwnedFd,
    pub is_dir: bool,
}

/// What opening a non-directory leaf takes: a path-only descriptor on Linux
/// (no FIFO or device is opened for real), a plain non-blocking one
/// elsewhere, where the crun runtime only runs in unit tests.
#[cfg(target_os = "linux")]
const LEAF_FLAGS: libc::c_int = libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const LEAF_FLAGS: libc::c_int = libc::O_RDONLY | libc::O_NONBLOCK;

/// The components of `rel`, a relative path inside a volume.
fn components(rel: &str) -> Result<Vec<CString>> {
    let mut out = Vec::new();
    for c in rel.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if c == ".." {
            bail!("invalid subPath {rel}: \"..\" is not allowed");
        }
        out.push(CString::new(c).with_context(|| format!("invalid subPath {rel}"))?);
    }
    Ok(out)
}

pub(super) fn open_at(dir: &OwnedFd, name: &CString, flags: libc::c_int, same_mount: bool) -> std::io::Result<OwnedFd> {
    let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    #[cfg(target_os = "linux")]
    if same_mount {
        return open_same_mount(dir, name, flags, libc::RESOLVE_NO_SYMLINKS);
    }
    #[cfg(not(target_os = "linux"))]
    if same_mount {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    // SAFETY: valid descriptor and NUL-terminated name.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
fn open_same_mount(dir: &OwnedFd, name: &CString, flags: libc::c_int, symlinks: u64) -> std::io::Result<OwnedFd> {
    #[repr(C)]
    struct OpenHow { flags: u64, mode: u64, resolve: u64 }
    let how = OpenHow { flags: flags as u64, mode: 0, resolve: libc::RESOLVE_NO_XDEV | libc::RESOLVE_BENEATH | symlinks };
    // SAFETY: dir pins the parent and both pointers remain valid through openat2.
    let fd = unsafe { libc::syscall(libc::SYS_openat2, dir.as_raw_fd(), name.as_ptr(), &raw const how, size_of::<OpenHow>()) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openat2 returned a new descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
}

fn is_symlink_at(dir: &OwnedFd, name: &CString) -> bool {
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: valid descriptor, name and output buffer.
    let rc = unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    // SAFETY: fstatat filled it in when it returned 0.
    rc == 0 && (unsafe { st.assume_init() }.st_mode & libc::S_IFMT) == libc::S_IFLNK
}

/// Open `rel` under `base` (a directory the agent owns). With `create`,
/// missing directories are created on the way, the last one included.
/// The result is never a symlink, and nothing on the way was one.
pub(crate) fn open(base: &Path, rel: &str, create: bool) -> Result<Opened> {
    open_inner(base, rel, create, None, false)
}

/// A microVM can export one managed volume, with no traversal into nested mounts.
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
pub(in crate::kube::agent) fn open_scoped(base: &Path, rel: &str, staging: Option<&Path>, gid: Option<u32>) -> Result<Opened> {
    open_inner(base, rel, staging.is_some(), staging.map(|root| (root, gid)), true)
}

/// Kubelet-style projections use relative `..data` symlinks inside the Pod root.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(in crate::kube::agent) fn open_projection(base: &Path, rel: &str) -> Result<Opened> {
    components(rel)?;
    let root = open_scoped(base, "", None, None)?;
    let name = CString::new(if rel.is_empty() { "." } else { rel })?;
    let fd = open_same_mount(&root.fd, &name, libc::O_PATH | libc::O_CLOEXEC, libc::RESOLVE_NO_MAGICLINKS)
        .with_context(|| format!("open scoped microVM projection {rel:?}"))?;
    let file = std::fs::File::from(fd);
    let is_dir = file.metadata()?.is_dir();
    Ok(Opened { fd: file.into(), is_dir })
}

fn open_inner(base: &Path, rel: &str, create: bool, staging: Option<(&Path, Option<u32>)>, same_mount: bool) -> Result<Opened> {
    let names = components(rel)?;
    let base_c = CString::new(base.as_os_str().as_encoded_bytes())?;
    // SAFETY: valid NUL-terminated path.
    let base_flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | if same_mount { libc::O_NOFOLLOW } else { 0 };
    let fd = unsafe { libc::open(base_c.as_ptr(), base_flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("failed to open {}", base.display()));
    }
    // SAFETY: open returned a new descriptor we own.
    let mut dir = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut mkdir_mode = 0o777;
    if create && staging.is_none() && !names.is_empty() {
        use std::os::unix::fs::PermissionsExt;
        mkdir_mode |= std::fs::File::from(dir.try_clone()?).metadata()?.permissions().mode() & 0o1000;
    }
    let symlink = || anyhow::anyhow!("subPath {rel} goes through a symlink, which is not allowed");
    for (i, name) in names.iter().enumerate() {
        let last = i + 1 == names.len();
        let directory_flags = libc::O_RDONLY | libc::O_DIRECTORY;
        match open_at(&dir, name, directory_flags, same_mount) {
            Ok(next) => dir = next,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) && create => {
                #[cfg(target_os = "linux")]
                if let Some((root, gid)) = staging {
                    publish_directory(&dir, name, root, gid)
                        .with_context(|| format!("failed to publish scoped subPath {rel}"))?;
                }
                if staging.is_none() {
                    // SAFETY: valid descriptor and name.
                    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), mkdir_mode as libc::mode_t) } != 0 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() != Some(libc::EEXIST) {
                            return Err(err).with_context(|| format!("failed to create subPath {rel}"));
                        }
                    }
                }
                dir = open_at(&dir, name, directory_flags, same_mount)
                    .map_err(|e| if e.raw_os_error() == Some(libc::ELOOP) { symlink() } else { anyhow::Error::from(e) })?;
            }
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(symlink()),
            // Linux checks O_DIRECTORY before O_NOFOLLOW: a symlink fails
            // with ENOTDIR there.
            Err(_) if is_symlink_at(&dir, name) => return Err(symlink()),
            Err(e) if e.raw_os_error() == Some(libc::ENOTDIR) && last => {
                // A file (or a symlink, which O_NOFOLLOW opens as itself).
                let leaf = open_at(&dir, name, LEAF_FLAGS, same_mount).with_context(|| format!("failed to open subPath {rel}"))?;
                let file = std::fs::File::from(leaf);
                if file.metadata()?.file_type().is_symlink() {
                    return Err(symlink());
                }
                return Ok(Opened { fd: file.into(), is_dir: false });
            }
            Err(e) => return Err(e).with_context(|| format!("failed to open subPath {rel}")),
        }
    }
    Ok(Opened { fd: dir, is_dir: true })
}

#[cfg(target_os = "linux")]
fn publish_directory(parent: &OwnedFd, name: &CString, staging: &Path, gid: Option<u32>) -> Result<()> {
    use std::fs::{self, File, Permissions};
    use std::os::unix::fs::PermissionsExt;

    // Staging is on the same mount as the destination and outside the area
    // writable by the workload. Set ownership and mode before publishing.
    let staging = tempfile::Builder::new().prefix(".subpath-").tempdir_in(staging)?;
    let source = staging.path().join("directory");
    fs::create_dir(&source)?;
    let directory = File::open(&source)?;
    let mode = if let Some(gid) = gid {
        // SAFETY: the private directory is pinned; -1 preserves the UID.
        if unsafe { libc::fchown(directory.as_raw_fd(), libc::uid_t::MAX, gid) } != 0 {
            return Err(std::io::Error::last_os_error()).context("set the new subPath group");
        }
        0o2770
    } else {
        0o777
    };
    directory.set_permissions(Permissions::from_mode(mode))?;
    let source = CString::new(source.as_os_str().as_encoded_bytes())?;
    // SAFETY: source is private and parent pins the confined destination.
    let rc = unsafe {
        libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, source.as_ptr(),
            parent.as_raw_fd(), name.as_ptr(), libc::RENAME_NOREPLACE)
    };
    if rc != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
    }
    Ok(())
}

/// Make the directory `opened` world-writable, as emptyDir volumes are.
pub(crate) fn chmod_world_writable(opened: &Opened) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // A newly created subPath inherits setgid from the volume root.
    let dir = std::fs::File::from(opened.fd.try_clone()?);
    let flags = dir.metadata()?.permissions().mode() & 0o3000;
    // SAFETY: valid descriptor of a directory opened for reading.
    let rc = unsafe { libc::fchmod(opened.fd.as_raw_fd(), (flags | 0o777) as libc::mode_t) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).context("failed to chmod a volume directory");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_creates_directories_below_the_base() {
        let tmp = tempfile::tempdir().unwrap();
        let o = open(tmp.path(), "a/b/./c/", true).unwrap();
        assert!(o.is_dir);
        assert!(tmp.path().join("a/b/c").is_dir());
        assert!(open(tmp.path(), "a/missing", false).is_err());
        std::fs::write(tmp.path().join("a/file"), "x").unwrap();
        let f = open(tmp.path(), "a/file", false).unwrap();
        assert!(!f.is_dir);
        assert!(open(tmp.path(), "", false).unwrap().is_dir, "the volume itself");
    }

    #[test]
    fn refuses_parent_components_and_symlinks_anywhere() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        assert!(open(tmp.path(), "a/../b", true).is_err());
        std::fs::create_dir(tmp.path().join("a")).unwrap();
        std::os::unix::fs::symlink(outside.path(), tmp.path().join("a/link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("f"), tmp.path().join("a/flink")).unwrap();
        std::fs::write(outside.path().join("f"), "x").unwrap();
        for rel in ["a/link", "a/link/sub", "a/flink"] {
            for create in [false, true] {
                let err = open(tmp.path(), rel, create).err().map(|e| e.to_string()).unwrap_or_default();
                assert!(err.contains("symlink"), "{rel} create={create}: {err}");
            }
        }
        assert!(!outside.path().join("sub").exists(), "nothing created through the symlink");
    }

    #[test]
    fn grouped_subpath_keeps_sticky_and_setgid_bits() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, MetadataExt};
        let tmp = tempfile::tempdir()?;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o3777))?;
        let sub = tmp.path().join("nested");
        let opened = open(tmp.path(), "nested", true)?;
        // macOS does not inherit setgid on mkdir. Exercise the chmod path
        // with the same starting mode as a newly created Linux subPath.
        #[cfg(not(target_os = "linux"))]
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o3777))?;
        chmod_world_writable(&opened)?;
        assert_eq!(sub.metadata()?.mode() & 0o7777, 0o3777);
        Ok(())
    }

    #[test]
    fn chmods_through_the_descriptor() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let o = open(tmp.path(), "d", true).unwrap();
        chmod_world_writable(&o).unwrap();
        assert_eq!(std::fs::metadata(tmp.path().join("d")).unwrap().permissions().mode() & 0o777, 0o777);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scoped_subpaths_preserve_existing_modes_and_set_the_new_directory_group() -> Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir()?;
        let volume = tmp.path().join("volume");
        let existing = volume.join("existing");
        std::fs::create_dir_all(&existing)?;
        std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o2750))?;
        let gid = std::fs::metadata(&existing)?.gid();

        assert!(open_scoped(&volume, "existing/new/child", Some(tmp.path()), Some(gid))?.is_dir);
        assert_eq!(std::fs::metadata(&existing)?.mode() & 0o7777, 0o2750);
        for path in ["new", "new/child"] {
            let metadata = std::fs::metadata(existing.join(path))?;
            assert_eq!(metadata.gid(), gid);
            assert_eq!(metadata.mode() & 0o7777, 0o2770);
        }
        let root = open_scoped(&volume, "", None, None)?;
        publish_directory(&root.fd, &CString::new("existing")?, tmp.path(), None)?;
        assert_eq!(std::fs::metadata(&existing)?.mode() & 0o7777, 0o2750);
        std::os::unix::fs::symlink("existing", volume.join("link"))?;
        assert!(open_scoped(&volume, "link", None, Some(gid)).is_err());
        assert!(open_scoped(&volume, "link/escape", Some(tmp.path()), Some(gid)).is_err());
        assert!(!existing.join("escape").exists());
        assert_eq!(std::fs::read_dir(tmp.path())?.count(), 1);
        Ok(())
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn scoped_projections_follow_relative_links_inside_the_pod_root() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let projection = tmp.path().join("projection");
        std::fs::create_dir_all(projection.join("version"))?;
        std::fs::write(projection.join("version/key"), "data")?;
        std::os::unix::fs::symlink("version", projection.join("..data"))?;
        std::os::unix::fs::symlink("..data/key", projection.join("key"))?;
        std::os::unix::fs::symlink("../..", projection.join("external"))?;

        assert!(!open_projection(tmp.path(), "projection/key")?.is_dir);
        assert!(open_projection(tmp.path(), "projection/external").is_err());
        Ok(())
    }
}
