//! Offline operator commands. Never open an absent source as a fresh site,
//! overwrite a backup, or rely on the rollback image for live authority.
use super::*;
use crate::identity;
use rusqlite::OpenFlags;
use std::{fs, path::PathBuf};

#[derive(clap::Subcommand)]
pub enum Action {
    /// Copy a consistent SQLite snapshot into a new file with all tenants locked.
    Snapshot {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Retire the drained writer and seal the final history under independent custody.
    Seal {
        #[arg(long)]
        journal: PathBuf,
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        generation: i64,
        #[arg(long)]
        inventory: PathBuf,
        #[arg(long)]
        custody: PathBuf,
        #[arg(long)]
        signing_key: PathBuf,
    },
    /// Verify a locked backup, current directory state and sealed provider history.
    Recover {
        #[arg(long)]
        backup: PathBuf,
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        inventory: PathBuf,
        #[arg(long)]
        custody: PathBuf,
        #[arg(long)]
        public_key: PathBuf,
        #[arg(long)]
        live_authority: PathBuf,
    },
}

fn existing(paths: &[&Path]) -> Result<()> {
    let mut distinct = BTreeSet::new();
    for p in paths {
        let m = fs::symlink_metadata(p).context("missing offline input")?;
        ensure!(
            m.is_file() && m.len() > 0 && distinct.insert(p.canonicalize()?),
            "invalid or aliased input"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(m.nlink() == 1, "hard-linked recovery input");
        }
    }
    Ok(())
}
fn readonly(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
fn key(path: &Path) -> Result<[u8; 32]> {
    let mut raw = [0; 32];
    hex::decode_to_slice(fs::read_to_string(path)?.trim(), &mut raw)?;
    Ok(raw)
}
fn validate_inventory(path: &Path, tenant: &str, generation: Option<i64>) -> Result<()> {
    let db = readonly(path)?;
    let value: i64 = db
        .query_row(
            "SELECT generation FROM inventory_accounts WHERE tenant=?1 AND account=?2",
            params![tenant, format!("inventory/{tenant}")],
            |r| r.get(0),
        )
        .context("missing provider generation")?;
    ensure!(
        value > 0 && generation.is_none_or(|g| g == value),
        "unexpected provider generation"
    );
    Ok(())
}
fn state(path: &Path, tenant: &str) -> Result<(i64, bool)> {
    let db = readonly(path)?;
    check_schema(&db)?;
    Ok(db.query_row(
        "SELECT generation,locked FROM sites WHERE tenant=?1",
        [tenant],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}
fn snapshot(journal: &Path, output: &Path) -> Result<Value> {
    existing(&[journal])?;
    ensure!(!output.try_exists()?, "backup destination exists");
    let source = readonly(journal)?;
    check_schema(&source)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    source.backup("main", temp.path(), None::<fn(rusqlite::backup::Progress)>)?;
    let count = {
        let db = Connection::open(temp.path())?;
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;")?;
        let count = db.execute("UPDATE sites SET locked=1", [])?;
        ensure!(
            count > 0
                && db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok",
            "backup integrity failure"
        );
        count
    };
    temp.as_file().sync_all()?;
    temp.persist_noclobber(output)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(json!({"lockedTenants":count}))
}

impl Action {
    pub fn run(self) -> Result<Value> {
        let now = i64::try_from(identity::now()?)?;
        match self {
            Self::Snapshot { journal, output } => snapshot(&journal, &output),
            Self::Seal {
                journal,
                tenant,
                generation,
                inventory,
                custody,
                signing_key,
            } => {
                let mut files = vec![journal.as_path(), &inventory, &signing_key];
                if custody.try_exists()? {
                    files.push(&custody);
                }
                existing(&files)?;
                ensure!(
                    generation > 0 && state(&journal, &tenant)? == (generation, false),
                    "unexpected source writer"
                );
                validate_inventory(&inventory, &tenant, Some(generation))?;
                let signer = SigningKey::from_bytes(&key(&signing_key)?);
                let cp = Custody::open(&custody)?.seal(
                    &mut Journal::open(&journal)?,
                    &tenant,
                    now,
                    &Inventory::open(&inventory)?,
                    &signer,
                )?;
                Ok(json!(cp))
            }
            Self::Recover {
                backup,
                tenant,
                inventory,
                custody,
                public_key,
                live_authority,
            } => {
                existing(&[&backup, &inventory, &custody, &public_key, &live_authority])?;
                ensure!(state(&backup, &tenant)?.1, "restore requires a locked copy");
                validate_inventory(&inventory, &tenant, None)?;
                let verifier = VerifyingKey::from_bytes(&key(&public_key)?)?;
                ensure!(!verifier.is_weak(), "invalid custodian key");
                let facts = crate::api::parse_object(&fs::read(&live_authority)?)?;
                let live: Authority = serde_json::from_value(facts)?;
                let generation = Custody::open(&custody)?.recover(
                    &mut Journal::open(&backup)?,
                    &tenant,
                    now,
                    &Inventory::open(&inventory)?,
                    &verifier,
                    &live,
                )?;
                Ok(json!({"tenant":tenant,"writerGeneration":generation,"dispatchEnabled":false}))
            }
        }
    }
}
