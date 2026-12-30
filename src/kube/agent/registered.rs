//! Node-only authorization and durable intents for dedicated PV mounts.
use super::{mount_slot, volumes::checked_dir};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
pub(super) fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub(super) fn trusted(path: &Path, directory: bool) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.uid() == 0
            && meta.mode() & 0o022 == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file() && meta.len() <= 4096
            },
        "unsafe node volume registration {}",
        path.display()
    );
    Ok(())
}

// Keep the returned directory lock until mounting and verification are complete.
pub(super) fn load<T: DeserializeOwned>(
    pod: &Path,
    registry: &str,
    name: &str,
    pv_uid: &str,
) -> Result<(File, T)> {
    ensure!(
        component(pv_uid) && component(name),
        "invalid PV identity"
    );
    let node = pod
        .parent()
        .and_then(Path::parent)
        .context("missing node directory")?;
    let registry = node.join(registry);
    trusted(&registry, true).context("volume requires node registration")?;
    let lock = File::open(&registry)?;
    lock.lock()?;
    let registration = registry.join(format!("{pv_uid}.json"));
    trusted(&registration, false).context("unregistered PV")?;
    Ok((lock, serde_json::from_slice(&fs::read(registration)?)?))
}

pub(super) fn record<T: DeserializeOwned + Serialize + PartialEq>(
    pod: &Path,
    directory: &str,
    name: &str,
    intent: &T,
) -> Result<PathBuf> {
    let dir = pod.join(directory).join(name);
    let target = dir.join("mount");
    checked_dir(pod, &target)?;
    let record = dir.join("intent.json");
    if record.try_exists()? {
        let old: T = serde_json::from_slice(&fs::read(&record)?)?;
        ensure!(&old == intent, "PV publication identity changed");
    } else {
        mount_slot::ensure_unmounted_tree(&target)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&serde_json::to_vec(&intent)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(record)?;
        File::open(&dir)?.sync_all()?;
    }
    Ok(target)
}
