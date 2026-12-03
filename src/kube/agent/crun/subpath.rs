//! Pin an opened hostPath subdirectory or file to a node-owned OCI bundle
//! path before crun sees it.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::super::runtime::{MountSource, MountSpec};

const DIR: &str = "volume-subpaths";

/// Linux `mount(2)` flags for a hostPath subPath staging bind.
/// A directory uses `MS_BIND|MS_REC` so a filesystem already mounted inside
/// the selection stays visible. Older crun mounts bound that directory
/// recursively; a plain staging bind would hide it after upgrade.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn subpath_bind_flags(directory: bool) -> u64 {
    const MS_BIND: u64 = 4096;
    const MS_REC: u64 = 16384;
    if directory { MS_BIND | MS_REC } else { MS_BIND }
}

pub(super) fn target(bundle: &Path, index: usize) -> PathBuf {
    bundle.join(DIR).join(index.to_string())
}

pub(super) fn prepare(bundle: &Path, mounts: &[MountSpec]) -> Result<()> {
    for (index, mount) in mounts.iter().enumerate() {
        if let MountSource::HostPath {
            path,
            subpath: Some(subpath),
            ..
        } = &mount.source
        {
            bind(Path::new(path), Path::new(subpath), &target(bundle, index))?;
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn bind(_: &Path, _: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("hostPath persistent volume subPath requires Linux")
}

#[cfg(not(target_os = "linux"))]
pub(super) fn cleanup(_: &Path) -> Result<()> {
    Ok(())
}

/// Pin an existing file or directory on this mount host. Nothing is created
/// inside the volume. Callers that cannot bind here must not pass a path to
/// the runtime instead.
#[cfg(not(target_os = "linux"))]
pub(crate) fn stage_existing(_: &Path, _: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("hostPath subPath staging requires a Linux mount host")
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn cleanup_stage(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
use linux::bind;
#[cfg(target_os = "linux")]
pub(super) use linux::cleanup;
#[cfg(target_os = "linux")]
pub(crate) use linux::{cleanup_stage, stage_existing};

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::CString;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Component, Path, PathBuf};

    use anyhow::{Context, Result, ensure};

    pub(in super::super) fn cleanup(bundle: &Path) -> Result<()> {
        cleanup_dir(&bundle.join(super::DIR))
    }

    fn cleanup_dir(dir: &Path) -> Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let name = CString::new(path.as_os_str().as_encoded_bytes())?;
            // SAFETY: name is a valid C string.
            if unsafe { libc::umount2(name.as_ptr(), libc::MNT_DETACH) } != 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                // EINVAL means there is no mount at the slot.
                if error.raw_os_error() != Some(libc::EINVAL) {
                    return Err(error).with_context(|| format!("unmount {}", path.display()));
                }
            }
            // Make no recursive filesystem operations under a bind target.
            let removed = if entry.file_type()?.is_dir() {
                fs::remove_dir(&path)
            } else {
                fs::remove_file(&path)
            };
            if let Err(error) = removed
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(error.into());
            }
        }
        match fs::remove_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        }
    }

    pub(super) fn bind(path: &Path, relative: &Path, target: &Path) -> Result<()> {
        let source =
            open_subpath(path, relative).context("resolve hostPath subPath within volume")?;
        let metadata = source.metadata()?;
        ensure!(
            metadata.is_dir() || metadata.is_file(),
            "hostPath subPath must be a directory or regular file"
        );
        fs::create_dir_all(
            target
                .parent()
                .context("missing subPath staging directory")?,
        )?;
        if metadata.is_dir() {
            fs::create_dir(target)?;
        } else {
            File::create_new(target)?;
        }
        super::super::sys::bind_flags(
            &fd_path(&source),
            target,
            super::subpath_bind_flags(metadata.is_dir()),
        )
    }

    /// Bind an existing file or directory. Missing components are not created,
    /// so a failed open leaves the volume unchanged.
    pub(crate) fn stage_existing(path: &Path, relative: &Path, target: &Path) -> Result<()> {
        let source =
            open_existing(path, relative).context("resolve hostPath subPath within volume")?;
        let metadata = source.metadata()?;
        ensure!(
            metadata.is_dir() || metadata.is_file(),
            "hostPath subPath must be a directory or regular file"
        );
        fs::create_dir_all(
            target
                .parent()
                .context("missing subPath staging directory")?,
        )?;
        if metadata.is_dir() {
            fs::create_dir(target)?;
        } else {
            File::create_new(target)?;
        }
        if let Err(error) = super::super::sys::bind_flags(
            &fd_path(&source),
            target,
            super::subpath_bind_flags(metadata.is_dir()),
        ) {
            if metadata.is_dir() {
                let _ = fs::remove_dir(target);
            } else {
                let _ = fs::remove_file(target);
            }
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn cleanup_stage(dir: &Path) -> Result<()> {
        cleanup_dir(dir)
    }

    fn open_existing(path: &Path, relative: &Path) -> Result<File> {
        let (base, relative) = open_base(path, relative)?;
        open_beneath(&base, &relative, 0).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                anyhow::anyhow!("hostPath subPath must be an existing file or directory")
            } else {
                anyhow::Error::from(error)
            }
        })
    }

    fn open_subpath(path: &Path, relative: &Path) -> Result<File> {
        let (base, relative) = open_base(path, relative)?;
        let metadata = base.metadata()?;
        match open_beneath(&base, &relative, 0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => return Ok(result?),
        }

        // As with kubelet, create missing directories using the volume's mode.
        let mode = metadata.mode() & 0o7777;
        let mut parent = base.try_clone()?;
        let mut prefix = PathBuf::new();
        for part in relative.components() {
            let Component::Normal(name) = part else {
                continue;
            };
            prefix.push(name);
            parent = match open_beneath(&base, &prefix, libc::O_DIRECTORY) {
                Ok(dir) => dir,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let name = CString::new(name.as_encoded_bytes())?;
                    // SAFETY: parent is open and name is a single path component.
                    let created = unsafe {
                        libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode as libc::mode_t)
                    } == 0;
                    if !created {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(error.into());
                        }
                    }
                    let dir = open_beneath(&base, &prefix, libc::O_DIRECTORY | libc::O_NOFOLLOW)?;
                    if created {
                        // mkdirat applies the process umask. Restore the volume's
                        // mode on the opened directory, as kubelet does.
                        fs::set_permissions(fd_path(&dir), fs::Permissions::from_mode(mode))?;
                    }
                    dir
                }
                Err(error) => return Err(error.into()),
            };
        }
        // Resolve the whole path again from the volume, even if a parent
        // was renamed while creating the missing components.
        Ok(open_beneath(&base, &relative, 0)?)
    }

    fn open_base(path: &Path, relative: &Path) -> Result<(File, PathBuf)> {
        ensure!(
            !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
            "invalid hostPath subPath"
        );
        let relative = relative.components().collect::<PathBuf>();
        let base = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
            .open(path)?;
        let metadata = base.metadata()?;
        let root = fs::metadata("/")?;
        ensure!(
            (metadata.dev(), metadata.ino()) != (root.dev(), root.ino()),
            "hostPath must be below the host root"
        );
        Ok((base, relative))
    }

    fn fd_path(file: &File) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }

    fn open_beneath(base: &File, relative: &Path, flags: i32) -> io::Result<File> {
        match resolve_beneath(base, relative, flags, 0) {
            Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
                // An absolute symlink needs a containment check even if its
                // destination is still inside the volume. Reopen the resolved
                // path relative to the pinned root with all symlinks disabled.
                let root = fs::read_link(fd_path(base))?;
                let resolved = fs::canonicalize(fd_path(base).join(relative))?;
                let inside = resolved.strip_prefix(&root).map_err(|_| error)?;
                let inside = if inside.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    inside
                };
                resolve_beneath(base, inside, flags, libc::RESOLVE_NO_SYMLINKS)
            }
            result => result,
        }
    }

    fn resolve_beneath(base: &File, relative: &Path, flags: i32, resolve: u64) -> io::Result<File> {
        let path = CString::new(relative.as_os_str().as_encoded_bytes())?;
        // SAFETY: open_how is a Linux UAPI struct with integer fields.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (libc::O_PATH | libc::O_CLOEXEC | flags) as u64;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_MAGICLINKS | resolve;
        // SAFETY: base stays open, and path and how are valid pointers.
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

    #[cfg(test)]
    mod tests {
        use std::os::unix::fs::symlink;

        use super::*;

        #[test]
        fn hostpath_subpath_pins_the_selected_file_and_preserves_metadata() {
            let dir = tempfile::tempdir().unwrap();
            let volume = dir.path().join("volume");
            fs::create_dir(&volume).unwrap();
            fs::set_permissions(&volume, fs::Permissions::from_mode(0o775)).unwrap();
            let nested = Path::new("one/two");
            let nested_dir = open_subpath(&volume, nested).unwrap().metadata().unwrap();
            assert!(nested_dir.is_dir());
            assert_eq!(nested_dir.mode() & 0o777, 0o775);

            let file = nested.join("sentinel");
            fs::write(volume.join(&file), b"sentinel").unwrap();
            let original = fs::metadata(volume.join(&file)).unwrap();
            let opened = open_subpath(&volume, &file).unwrap();
            fs::rename(volume.join(&file), volume.join("renamed")).unwrap();
            fs::write(volume.join(&file), b"replacement").unwrap();
            let metadata = opened.metadata().unwrap();
            assert!(metadata.is_file());
            assert_eq!(
                (metadata.dev(), metadata.ino()),
                (original.dev(), original.ino())
            );
            assert_eq!(
                (metadata.uid(), metadata.gid(), metadata.mode()),
                (original.uid(), original.gid(), original.mode())
            );
        }

        #[test]
        fn hostpath_subpath_stays_within_the_declared_path() {
            let dir = tempfile::tempdir().unwrap();
            let volume = dir.path().join("volume");
            fs::create_dir(&volume).unwrap();
            fs::create_dir(volume.join("inside")).unwrap();
            symlink("inside", volume.join("relative")).unwrap();
            symlink(volume.join("inside"), volume.join("absolute")).unwrap();
            symlink(dir.path(), volume.join("outside")).unwrap();

            assert!(open_subpath(&volume, Path::new("relative")).is_ok());
            let inside = fs::metadata(volume.join("inside")).unwrap();
            let opened = open_subpath(&volume, Path::new("absolute"))
                .unwrap()
                .metadata()
                .unwrap();
            assert_eq!((opened.dev(), opened.ino()), (inside.dev(), inside.ino()));
            for path in ["/", "../", "outside", "outside/missing"] {
                assert!(open_subpath(&volume, Path::new(path)).is_err(), "{path}");
            }
            assert!(!dir.path().join("missing").exists());
        }
    }
}

#[cfg(test)]
mod flag_tests {
    use super::subpath_bind_flags;

    #[test]
    fn directory_subpath_keeps_nested_mounts() {
        assert_eq!(subpath_bind_flags(false), 4096);
        assert_eq!(subpath_bind_flags(true), 4096 | 16384);
    }
}
