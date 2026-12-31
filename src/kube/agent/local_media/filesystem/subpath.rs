//! The Pod owns these binds across crun attempts. The container may retain
//! its own bind after a node-side detach. Reopen the source on every start.
use super::*;
use crate::kube::agent::mount_slot::MEDIA_PREFIX;
use std::collections::BTreeSet;

fn slot_name(name: &str) -> Result<String> {
    ensure!(registered::component(name), "invalid local volume name");
    Ok(format!("{MEDIA_PREFIX}{name}"))
}

pub(super) fn is_slot(path: &Path) -> bool {
    let parts: Vec<_> = path.iter().collect();
    parts.len() == 5
        && parts[1] == "volume-subpaths"
        && parts[2]
            .to_str()
            .and_then(|s| s.strip_prefix(MEDIA_PREFIX))
            .is_some_and(registered::component)
        && parts[3].to_str().is_some_and(registered::component)
        && parts[4]
            .to_str()
            .is_some_and(|s| s.parse::<usize>().is_ok())
}

// Check ancestors before descending. The slot itself may be a regular file.
// Reject unexpected and stacked mounts rather than unmounting a foreign tree.
fn check_tree(table: &[u8], root: &Path, volume: &Path, device: &str) -> Result<BTreeSet<PathBuf>> {
    let pods = root.ancestors().nth(2).context("missing pods")?;
    let mut binds = BTreeSet::new();
    for line in table.split(|b| *b == b'\n') {
        let Some((_, point)) = mount_slot::mount_points(line).next() else {
            continue;
        };
        let path = mount_slot::mount_path(&point);
        ensure!(path != root, "mounted subPath parent");
        if path.starts_with(volume) {
            ensure!(
                is_slot(path.strip_prefix(pods)?)
                    && line.split(|b| *b == b' ').nth(2) == Some(device.as_bytes())
                    && binds.insert(path.to_owned()),
                "unexpected local subPath mount"
            );
        }
    }
    Ok(binds)
}

fn slots(target: &Path) -> Result<(PathBuf, PathBuf)> {
    let dir = target.parent().context("missing media directory")?;
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid media name")?;
    let pod = dir
        .ancestors()
        .nth(2)
        .context("missing Pod")?
        .canonicalize()?;
    let root = pod.join("volume-subpaths");
    let volume = root.join(slot_name(name)?);
    for path in [&root, &volume] {
        match path.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_dir(), "invalid local slot directory"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok((root, volume))
}

impl Publication {
    pub(in crate::kube::agent) fn pin(
        &self,
        container: &str,
        index: usize,
        relative: &str,
    ) -> Result<PathBuf> {
        ensure!(
            registered::component(container),
            "invalid local container name"
        );
        let base = self
            .target
            .ancestors()
            .nth(2)
            .context("missing local directory")?;
        let guard = File::open(base)?;
        guard.try_lock().context("local publication busy")?;
        self.verify(&self.intent.disk.path)?;
        let (root, volume) = slots(&self.target)?;
        check_tree(
            &fs::read(mount_slot::MOUNTINFO)?,
            &root,
            &volume,
            &self.intent.disk.device,
        )?;
        let parent = volume.join(container);
        checked_dir(root.parent().unwrap(), &parent)?;
        let slot = parent.join(index.to_string());
        crate::kube::agent::csi::pin_filesystem_subpath(
            &self.target,
            Path::new(relative),
            &slot,
            self.intent.read_only,
        )?;
        Ok(slot)
    }
}

pub(super) fn detach(target: &Path, table: &[u8]) -> Result<()> {
    let (root, volume) = slots(target)?;
    if !volume.try_exists()? {
        return Ok(());
    }
    let intent = read_intent(target)?;
    let binds = check_tree(table, &root, &volume, &intent.disk.device)?;
    for path in binds {
        ensure!(
            path.parent().unwrap().symlink_metadata()?.is_dir(),
            "invalid local slot parent"
        );
        mount_slot::unmount(&path)?;
        mount_slot::remove_slot(&path)?;
    }
    mount_slot::ensure_unmounted_tree(&volume)
}

#[test]
fn subpath_mounts_require_one_matching_device_per_local_slot() -> Result<()> {
    let root = Path::new("/pods/uid/volume-subpaths");
    let volume = root.join("local~data");
    let line = "11 9 7:2 /sub /pods/uid/volume-subpaths/local~data/app/0 rw - ext4 /dev/loop2 rw";
    let check = |s: &str| check_tree(s.as_bytes(), root, &volume, "7:2");
    assert_eq!(check(line)?.len(), 1);
    assert!(check(&line.replace("local~", "nfs~"))?.is_empty());
    assert!(check(&line.replace("7:2", "7:3")).is_err());
    assert!(check(&format!("{line}\n{line}")).is_err());
    assert!(check(&line.replace("/app/0", "/app")).is_err());
    assert!(check(&line.replace("/app/0", "/app/0/nested")).is_err());
    assert!(check(&line.replace("/local~data/app/0", "")).is_err());
    Ok(())
}
