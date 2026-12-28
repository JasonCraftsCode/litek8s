//! Release compatibility checks shared by startup and maintenance tools.
//! The storage generation is independent of the package and Kubernetes versions.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::Path};

pub const FORMAT_VERSION: u32 = 1;
const RELEASE: &str = env!("CARGO_PKG_VERSION");
const PREVIOUS: &str = "0.2.28";
const MARKER: &str = "compatibility.json";

fn version(build: &str) -> &str {
    build.strip_prefix('v').unwrap_or(build)
}

/// Only one adjacent pair is a candidate. A new Cargo version needs a new
/// compatibility decision, even if none of the serialization code changed.
pub fn check_upgrade(source: &str, target: &str, format: u32) -> Result<()> {
    ensure!(
        format == FORMAT_VERSION,
        "unsupported storage format {format} (reader {FORMAT_VERSION})"
    );
    ensure!(
        [source, target]
            .iter()
            .all(|v| matches!(version(v), PREVIOUS | "0.2.29")),
        "unverified release transition {source} -> {target}"
    );
    Ok(())
}

/// Omission on the old wire means only the original base protocol. Additional
/// operations still require Hello features or the Raft membership write gate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reader {
    release: String,
    min: u32,
    max: u32,
    writer: u32,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            release: PREVIOUS.into(),
            min: 1,
            max: 1,
            writer: 1,
        }
    }
}

impl Reader {
    pub(crate) fn local() -> Self {
        Self {
            release: RELEASE.into(),
            min: 1,
            max: FORMAT_VERSION,
            writer: FORMAT_VERSION,
        }
    }

    pub(crate) fn negotiate(&self) -> Result<()> {
        check_upgrade(&self.release, RELEASE, self.writer)?;
        ensure!(
            self.min > 0 && (self.min..=self.max).contains(&FORMAT_VERSION),
            "peer reader {}..{} cannot read writer {FORMAT_VERSION}",
            self.min,
            self.max
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Storage {
    Wal,
    WalPolicy,
    Raft,
    Etcd,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Staged,
    Active,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: u32,
    release: String,
    storage: Storage,
    phase: Phase,
}

fn read(dir: &Path) -> Result<Option<Record>> {
    let path = dir.join(MARKER);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound && !path.is_symlink() => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let record: Record =
        serde_json::from_slice(&bytes).with_context(|| format!("invalid {}", path.display()))?;
    check_upgrade(&record.release, RELEASE, record.format)?;
    Ok(Some(record))
}

pub fn check_data_dir(dir: &Path) -> Result<()> {
    read(dir).map(|_| ())
}

/// Check the destination before replacing the installed binary. Legacy
/// directories can be read by this build but have no proof of downgrade safety.
pub fn preflight(dir: &Path, target: &str) -> Result<serde_json::Value> {
    ensure!(
        dir.is_dir(),
        "missing server data directory {}",
        dir.display()
    );
    let record = read(dir)?;
    check_upgrade(RELEASE, target, FORMAT_VERSION)?;
    if version(target) == PREVIOUS {
        let r = record
            .as_ref()
            .context("unmarked data cannot establish rollback compatibility")?;
        ensure!(
            r.phase == Phase::Active
                && r.storage == Storage::Wal
                && dir.join("objects.wal").is_file()
                && !dir.join("raft").exists(),
            "downgrade requires a completed standalone plaintext WAL rewrite"
        );
        crate::kube::store::Store::read_wal(&dir.join("objects.wal"))
            .context("cannot roll back an unreadable WAL")?;
    }
    Ok(serde_json::json!({"reader":Reader::local(),"target":target,"storage":record}))
}

/// Publish the intent before a rewrite and the result after the backend syncs.
/// A crash at either rename re-enters the backend's idempotent replay path.
pub(crate) fn record(dir: &Path, storage: Storage, complete: bool) -> Result<()> {
    let phase = if complete {
        Phase::Active
    } else {
        Phase::Staged
    };
    if let Some(old) = read(dir)? {
        ensure!(
            old.phase == Phase::Active || old.storage == storage,
            "interrupted {:?} migration must finish before changing storage",
            old.storage
        );
        if old.release == RELEASE
            && old.storage == storage
            && (old.phase == Phase::Active || !complete)
        {
            return Ok(());
        }
    }
    let record = Record {
        format: FORMAT_VERSION,
        release: RELEASE.into(),
        storage,
        phase,
    };
    crate::kube::server::write_private(&dir.join(MARKER), &serde_json::to_vec(&record)?)?;
    fs::File::open(dir)?
        .sync_all()
        .context("sync compatibility record")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::Store;
    use serde_json::json;

    #[test]
    fn release_pair_and_bidirectional_readers() {
        assert!(check_upgrade("v0.2.28", "0.2.29", 1).is_ok());
        assert!(check_upgrade("0.2.27", "0.2.29", 1).is_err());
        assert!(check_upgrade("0.2.29", "0.2.30", 1).is_err());
        assert!(Reader::default().negotiate().is_ok());
        for peer in [
            Reader {
                min: 2,
                max: 2,
                ..Reader::local()
            },
            Reader {
                writer: 2,
                ..Reader::local()
            },
            Reader {
                max: 0,
                ..Reader::local()
            },
        ] {
            assert!(peer.negotiate().is_err());
        }
    }

    #[test]
    fn released_wal_resumes_conversion_and_preserves_secret_identity() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let fixture = include_bytes!("../tests/fixtures/compatibility/0.2.28.wal");
        let key = crate::kube::store::ObjectKey::new("", "secrets", "default", "release-fixture");
        fs::write(dir.join("objects.wal"), fixture)?;
        let expected = serde_json::from_slice::<serde_json::Value>(fixture)?["obj"].clone();
        assert_eq!(Store::open(Some(dir))?.get(&key), Some(expected.clone()));
        preflight(dir, PREVIOUS)?;
        let policy = dir.join("policy");
        fs::write(
            &policy,
            serde_json::to_vec(&json!({
                "apiVersion":"apiserver.config.k8s.io/v1", "kind":"EncryptionConfiguration",
                "resources":[{"resources":["secrets"],"providers":[
                    {"aesgcm":{"keys":[{"name":"fixture","secret":"MDEyMzQ1Njc4OWFiY2RlZg=="}]}},
                    {"identity":{}}
                ]}]
            }))?,
        )?;
        // Interrupt before the WAL rename. Retrying resumes the same migration.
        record(dir, Storage::WalPolicy, false)?;
        assert!(preflight(dir, PREVIOUS).is_err());
        assert!(Store::open(Some(dir)).is_err());
        drop(Store::open_encrypted(dir, &policy)?);
        assert!(preflight(dir, PREVIOUS).is_err());
        let encrypted = fs::read(dir.join("objects.wal"))?;
        assert!(Store::open(Some(dir)).is_err());
        assert_eq!(encrypted, fs::read(dir.join("objects.wal"))?);
        // Restore the post-rename, pre-completion marker and replay the converted file.
        let mut pending = read(dir)?.unwrap();
        pending.phase = Phase::Staged;
        fs::write(dir.join(MARKER), serde_json::to_vec(&pending)?)?;
        let restored = Store::open_encrypted(dir, &policy)?;
        assert_eq!(restored.stats().objects, 1);
        assert_eq!(restored.stats().resource_version, 56);
        assert_eq!(restored.get(&key), Some(expected));
        assert_eq!(read(dir)?.unwrap().phase, Phase::Active);
        Ok(())
    }

    #[test]
    fn future_or_damaged_markers_stop_before_wal_mutation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let wal = dir.path().join("objects.wal");
        fs::write(&wal, b"unfinished")?;
        for value in [
            json!({"release":RELEASE,"format":2,"storage":"wal","phase":"active"}),
            json!({}),
        ] {
            fs::write(dir.path().join(MARKER), value.to_string())?;
            assert!(Store::open(Some(dir.path())).is_err());
            assert_eq!(fs::read(&wal)?, b"unfinished");
            assert!(!dir.path().join("objects.wal.lock").exists());
        }
        Ok(())
    }
}
