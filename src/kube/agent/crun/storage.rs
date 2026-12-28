//! Bounded disk accounting for the current attempt of a limited container.

use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::{CrunPods, beneath, log_reader};

impl CrunPods {
    pub(in crate::kube::agent) fn container_storage_bytes(&self, id: &str) -> u64 {
        container_bytes(&self.container_dir(id))
    }
}

#[derive(Default)]
struct Usage {
    bytes: u64,
    files: HashSet<(u64, u64)>,
    entries: usize,
}

impl Usage {
    fn account(&mut self, m: &fs::Metadata) {
        if m.is_file() && self.files.insert((m.dev(), m.ino())) {
            self.bytes = self.bytes.saturating_add(m.blocks().saturating_mul(512));
        }
    }

    // Pin each parent while iterating. A concurrent rename or symlink
    // replacement must never redirect the scan outside the writable layer.
    fn walk(&mut self, dir: OwnedFd, _path: &Path, depth: usize) {
        if depth > 64 { return }
        #[cfg(target_os = "linux")]
        let path = format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&dir));
        #[cfg(not(target_os = "linux"))]
        let path = _path; // The runtime only runs on Linux.
        let Ok(entries) = fs::read_dir(path) else { return };
        for entry in entries.flatten() {
            if self.entries >= 10_000 { break }
            self.entries += 1;
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                let Ok(name) = CString::new(entry.file_name().as_encoded_bytes()) else { continue };
                let flags = libc::O_RDONLY | libc::O_DIRECTORY;
                if let Ok(child) = beneath::open_at(&dir, &name, flags, cfg!(target_os = "linux")) {
                    self.walk(child, &entry.path(), depth + 1);
                }
            } else {
                self.account(&meta);
            }
        }
    }
}

fn container_bytes(bundle: &Path) -> u64 {
    let mut usage = Usage::default();
    for log in log_reader::paths(bundle) {
        if let Ok(meta) = fs::symlink_metadata(log) {
            usage.account(&meta);
        }
    }
    if let Ok(upper) = beneath::open(bundle, "upper", false)
        && upper.is_dir
    {
        usage.walk(upper.fd, &bundle.join("upper"), 0);
    }
    usage.bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_storage_counts_allocated_blocks_once_and_excludes_mounts_and_images() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        fs::create_dir_all(dir.join("upper/work"))?;
        fs::create_dir_all(dir.join("rootfs/mounted"))?;
        let file = dir.join("upper/work/data");
        fs::write(&file, vec![1; 64 << 10])?;
        fs::hard_link(&file, dir.join("upper/link"))?;
        fs::File::create(dir.join("upper/sparse"))?.set_len(32 << 20)?;
        fs::write(dir.join("rootfs/image"), vec![2; 1 << 20])?;
        fs::write(dir.join("rootfs/mounted/data"), vec![3; 1 << 20])?;
        std::os::unix::fs::symlink(dir.join("rootfs"), dir.join("upper/outside"))?;
        fs::write(dir.join("log"), "current")?;
        fs::write(dir.join("log.1"), "rotated")?;
        let allocated = [file, dir.join("log"), dir.join("log.1"), dir.join("upper/sparse")].iter()
            .map(|p| fs::metadata(p).unwrap().blocks() * 512).sum::<u64>();
        assert!(allocated > 0);
        assert_eq!(container_bytes(dir), allocated);
        Ok(())
    }
}
