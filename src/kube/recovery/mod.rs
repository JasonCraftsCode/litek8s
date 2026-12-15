//! Offline recovery. No API client, driver or workload runs during restore.
//! Volume and application exports remain detached until a fenced drill
//! verifies their contents and an operator authorizes cutover.

mod set;

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::encryption::Encryption;
use super::etcd::migration::Archive;
use super::ha::sm;
use super::join::{Token, sha256_hex};
use super::sa_token::TokenSigner;
use super::store::{self, ObjectKey, Store};
use super::tls::ServerTls;
use crate::compatibility::{self, FORMAT_VERSION, Storage, check_data_dir, check_upgrade};
use set::{Content, Set};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Args)]
pub(crate) struct Source {
    /// Stopped server identity and object store.
    #[arg(long)]
    data_dir: PathBuf,
    /// Select the newest counted, committed Raft snapshot.
    #[arg(long, conflicts_with = "etcd_archive")]
    raft: bool,
    /// Verified logical snapshot from 'storage export-etcd'.
    #[arg(long)]
    etcd_archive: Option<PathBuf>,
    #[arg(long)]
    encryption_provider_config: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct Target {
    /// Recovery set on a mounted backup store.
    #[arg(long)]
    set: PathBuf,
    /// Owner-only file containing 32 random bytes, stored separately.
    #[arg(long)]
    key_file: PathBuf,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Inspect a stopped store and list required persistent volume exports.
    Inventory {
        #[command(flatten)]
        source: Source,
    },
    /// Export a complete set, resuming any previously uploaded chunks.
    Export {
        #[command(flatten)]
        source: Source,
        #[command(flatten)]
        target: Target,
        /// JSON inventory of quiesced volume and application backups.
        #[arg(long)]
        plan: PathBuf,
        /// Confirm the server and all writers have been stopped.
        #[arg(long, required = true)]
        quiesced: bool,
    },
    /// Authenticate every byte and print the recovery manifest.
    Verify {
        #[command(flatten)]
        target: Target,
    },
    /// Stage a verified set in a new directory without starting services.
    Restore {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        encryption_provider_config: Option<PathBuf>,
        /// Confirm that the target cannot join the source or write externally.
        #[arg(long, required = true)]
        fenced: bool,
    },
}

impl Command {
    pub(crate) fn run(self) -> Result<()> {
        let start = Instant::now();
        let manifest = match self {
            Self::Inventory { source } => {
                let snapshot = source.read()?;
                println!("{}", serde_json::to_string_pretty(&snapshot.inventory)?);
                return Ok(());
            }
            Self::Export {
                source,
                target,
                plan,
                quiesced,
            } => {
                ensure!(quiesced, "stop writers before export");
                let plan = serde_json::from_reader(File::open(plan)?).context("read recovery plan")?;
                export(&source, &target, plan)?
            }
            Self::Verify { target } => verify(&target.open()?, None)?,
            Self::Restore {
                target,
                output,
                encryption_provider_config,
                fenced,
            } => {
                ensure!(fenced, "fence the destination first");
                restore(&target.open()?, &output, encryption_provider_config.as_deref())?
            }
        };
        eprintln!("offline recovery operation took {} ms", start.elapsed().as_millis());
        println!("{}", serde_json::to_string_pretty(&manifest)?);
        Ok(())
    }
}

impl Target {
    fn open(&self) -> Result<Set<'_>> {
        Set::open(&self.set, &self.key_file)
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Backend {
    Wal,
    Raft,
    Etcd,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Volume {
    uid: String,
    claim: Option<String>,
    claim_uid: Option<String>,
    driver: Option<String>,
    handle: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Inventory {
    backend: Backend,
    ca_sha256: String,
    revision: u64,
    raft_index: Option<u64>,
    snapshot_unix: u64,
    encryption_policy_sha256: Option<String>,
    volumes: BTreeMap<String, Volume>,
}

struct Snapshot {
    inventory: Inventory,
    archive: Archive,
    _wal_lock: Option<File>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    // Require an explicit inventory even when either category is empty.
    revision: u64,
    ca_sha256: String,
    configuration: PathBuf,
    last_write: u64,
    volumes: BTreeMap<String, Input>,
    applications: BTreeMap<String, Input>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: PathBuf,
    point: String,
    reader: String,
    format: String,
    volume_uid: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Component {
    point: String,
    reader: String,
    format: String,
    content: Content,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    build: String,
    required_reader: u32,
    key_id: String,
    inventory: Inventory,
    last_write: u64,
    // The order is the offline restore order. External data stays detached.
    components: Vec<(String, Component)>,
}

fn policy(path: Option<&Path>) -> Result<(Option<Encryption>, Option<String>)> {
    let Some(path) = path else { return Ok((None, None)) };
    let bytes = fs::read(path).context("read external storage encryption policy")?;
    Ok((
        Some(Encryption::parse(&bytes)?),
        Some(hex::encode(Sha256::digest(bytes))),
    ))
}

fn identity(dir: &Path) -> Result<String> {
    let signer = TokenSigner::from_key(&fs::read(dir.join("sa.key"))?)?;
    let identity = fs::read(dir.join("tls.json"))?;
    let tls = ServerTls::from_identity(&identity, &signer)?;
    super::tls::client_ca_rotation::seed_shared(dir, &identity, &signer)?;
    let ca = sha256_hex(tls.ca_pem());
    let token = Token::parse(&fs::read_to_string(dir.join("join-token"))?)?;
    ensure!(
        token.ca_hash.is_none_or(|hash| hash == ca),
        "join token belongs to a different CA"
    );
    Ok(ca)
}

fn volume_map(archive: &Archive) -> Result<BTreeMap<String, Volume>> {
    let mut volumes = BTreeMap::new();
    for (key, obj) in &archive.objects {
        if !key.group.is_empty() || key.resource != "persistentvolumes" {
            continue;
        }
        let field = |p| obj.pointer(p).and_then(|s| s.as_str()).map(String::from);
        let claim = match (field("/spec/claimRef/namespace"), field("/spec/claimRef/name")) {
            (Some(ns), Some(name)) => Some(format!("{ns}/{name}")),
            (None, None) => None,
            _ => anyhow::bail!("incomplete claimRef on {}", key.name),
        };
        volumes.insert(
            key.name.clone(),
            Volume {
                uid: field("/metadata/uid").context("missing PV UID")?,
                claim,
                claim_uid: field("/spec/claimRef/uid"),
                driver: field("/spec/csi/driver"),
                handle: field("/spec/csi/volumeHandle"),
            },
        );
    }
    for (key, obj) in &archive.objects {
        if key.group.is_empty()
            && key.resource == "persistentvolumeclaims"
            && let Some(name) = obj
                .pointer("/spec/volumeName")
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
        {
            let pv = volumes.get(name).with_context(|| format!("missing bound PV {name}"))?;
            ensure!(
                pv.claim.as_deref() == Some(&format!("{}/{}", key.namespace, key.name))
                    && pv.claim_uid.as_deref() == obj.pointer("/metadata/uid").and_then(|s| s.as_str()),
                "claim identity mismatch for {name}"
            );
        }
    }
    Ok(volumes)
}

/// Older and newly restored WALs may have no sidecar lock. Never create
/// one for a missing store, special file or symlink.
pub(super) fn lock_stopped_wal(path: &Path) -> Result<File> {
    ensure!(path.symlink_metadata()?.is_file(), "expected a regular WAL");
    let guard = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.with_extension("wal.lock"))?;
    ensure!(guard.metadata()?.is_file(), "expected a regular WAL lock");
    guard
        .try_lock()
        .context("stop the WAL server before export or conversion")?;
    Ok(guard)
}

impl Source {
    fn read(&self) -> Result<Snapshot> {
        check_data_dir(&self.data_dir)?;
        let ca_sha256 = identity(&self.data_dir).context("validate server identity")?;
        let (encryption, encryption_policy_sha256) = policy(self.encryption_provider_config.as_deref())?;
        let mut lock = None;
        let (backend, file, raft_index, archive) = if self.raft {
            let (file, index, archive) =
                sm::recovery_snapshot(&self.data_dir.join("raft/snapshots"), encryption.as_ref())?;
            (Backend::Raft, file, Some(index), archive)
        } else if let Some(file) = &self.etcd_archive {
            ensure!(
                !self.data_dir.join("raft").try_exists()? && !self.data_dir.join("objects.wal").try_exists()?,
                "use the external etcd identity directory"
            );
            (Backend::Etcd, file.clone(), None, Archive::read(file)?)
        } else {
            ensure!(
                !self.data_dir.join("raft").try_exists()?,
                "select --raft for an HA data directory"
            );
            let file = self.data_dir.join("objects.wal");
            lock = Some(lock_stopped_wal(&file)?);
            let mut reader = BufReader::new(File::open(&file)?);
            let mut objects = BTreeMap::new();
            let mut revision = 0;
            let mut line = Vec::new();
            loop {
                line.clear();
                if reader.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                ensure!(line.ends_with(b"\n"), "incomplete WAL record");
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let (key, rv, obj) = store::decode_wal_line(&line, encryption.as_ref())?;
                revision = revision.max(rv);
                match obj {
                    Some(obj) => {
                        ensure!(store::resource_version(&obj) == Some(rv), "WAL revision mismatch");
                        objects.insert(key, obj);
                    }
                    None => {
                        objects.remove(&key);
                    }
                }
            }
            (
                Backend::Wal,
                file,
                None,
                Archive::new(revision, objects.into_iter().collect())?,
            )
        };
        ensure!(!archive.objects.is_empty(), "empty store");
        let inventory = Inventory {
            backend,
            ca_sha256,
            revision: archive.revision,
            raft_index,
            encryption_policy_sha256,
            snapshot_unix: file.metadata()?.modified()?.duration_since(UNIX_EPOCH)?.as_secs(),
            volumes: volume_map(&archive)?,
        };
        Ok(Snapshot {
            inventory,
            archive,
            _wal_lock: lock,
        })
    }
}

fn safe_name(name: &str) -> Result<()> {
    ensure!(
        !matches!(name, "" | "." | "..")
            && name.len() <= 253
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
        "invalid recovery component name"
    );
    Ok(())
}

fn export(source: &Source, target: &Target, plan: Plan) -> Result<Manifest> {
    let snapshot = source.read()?;
    let inventory = snapshot.inventory;
    ensure!(
        plan.ca_sha256 == inventory.ca_sha256 && plan.revision == inventory.revision,
        "stale recovery inventory"
    );
    ensure!(
        inventory.volumes.keys().eq(plan.volumes.keys()),
        "volume list differs from inventory"
    );
    if !target.set.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(&target.set)?;
    }
    let set = target.open()?;
    let _lock = set.lock_upload()?;
    let mut components = Vec::new();
    let mut add = |name: &str, format: &str, content| {
        components.push((
            name.to_owned(),
            Component {
                point: format!("revision {}", inventory.revision),
                reader: format!("litek8s {VERSION}"),
                format: format.to_owned(),
                content,
            },
        ));
    };
    for name in ["tls.json", "sa.key", "join-token", "client-ca-state.json"] {
        let path = source.data_dir.join(name);
        if name == "client-ca-state.json" && !path.try_exists()? {
            continue;
        }
        add(&format!("server/{name}"), name, set.upload(&path)?);
    }
    add(
        "configuration",
        "server configuration",
        set.upload(&plan.configuration)?,
    );
    add(
        "objects.json",
        "litek8s storage archive v1",
        set.put(serde_json::to_vec(&snapshot.archive)?.as_slice())?,
    );
    for (category, inputs) in [("volumes", plan.volumes), ("applications", plan.applications)] {
        for (name, input) in inputs {
            safe_name(&name)?;
            if category == "volumes" {
                ensure!(
                    input.volume_uid.as_ref() == Some(&inventory.volumes[&name].uid),
                    "wrong volume UID for {name}"
                );
            }
            ensure!(
                [&input.point, &input.format, &input.reader]
                    .iter()
                    .all(|s| !s.trim().is_empty()),
                "missing backup metadata for {name}"
            );
            components.push((
                format!("{category}/{name}"),
                Component {
                    point: input.point,
                    reader: input.reader,
                    format: input.format,
                    content: set.upload(&input.path)?,
                },
            ));
        }
    }
    let manifest = Manifest {
        version: 1,
        build: VERSION.into(),
        required_reader: FORMAT_VERSION,
        key_id: set.key_id.clone(),
        inventory,
        last_write: plan.last_write,
        components,
    };
    set.publish(&manifest)?;
    Ok(manifest)
}

fn create(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().create_new(true).write(true).mode(0o600).open(path)?)
}

/// Authenticate and checksum the entire set even when only inspecting it.
/// Never extract a pathname from a volume archive or run a supplied command.
fn verify(set: &Set<'_>, destination: Option<(&Path, Option<&Path>)>) -> Result<Manifest> {
    let manifest = set.manifest()?;
    ensure!(manifest.version == 1, "unsupported recovery manifest");
    check_upgrade(&manifest.build, VERSION, manifest.required_reader)?;
    let inventory = &manifest.inventory;
    let mut archive = None;
    let mut volumes = std::collections::BTreeSet::new();
    for (path, component) in &manifest.components {
        match path.as_str() {
            "objects.json" => {
                let mut data = Vec::new();
                set.copy(&component.content, &mut data)?;
                let decoded: Archive = serde_json::from_slice(&data)?;
                decoded.verify()?;
                ensure!(
                    decoded.revision == inventory.revision && volume_map(&decoded)? == inventory.volumes,
                    "snapshot and inventory disagree"
                );
                archive = Some(decoded);
                continue;
            }
            "configuration" => {}
            _ => {
                let (category, name) = path.split_once('/').context("invalid component path")?;
                safe_name(name)?;
                ensure!(
                    matches!(category, "server" | "volumes" | "applications"),
                    "unknown component category"
                );
                if category == "volumes" {
                    volumes.insert(name.to_owned());
                }
            }
        }
        if let Some((dir, _)) = destination {
            let file = create(&dir.join(path))?;
            set.copy(&component.content, &file)?;
            file.sync_all()?;
        } else {
            set.copy(&component.content, io::sink())?;
        }
    }
    ensure!(volumes.iter().eq(inventory.volumes.keys()), "incomplete volume set");
    for required in ["server/tls.json", "server/sa.key", "server/join-token", "configuration"] {
        ensure!(
            manifest.components.iter().any(|(name, _)| name == required),
            "missing {required}"
        );
    }
    let archive = archive.context("missing object store")?;
    if let Some((dir, policy_path)) = destination {
        let server = dir.join("server");
        ensure!(identity(&server)? == inventory.ca_sha256, "restored CA mismatch");
        check_data_dir(&server)?;
        let (encryption, digest) = policy(policy_path)?;
        ensure!(
            digest == inventory.encryption_policy_sha256,
            "supply the original storage encryption policy"
        );
        // Reserve the backend before first boot. In particular a recovered
        // Raft seed has no member ID and must never boot as an empty WAL.
        let storage = match inventory.backend {
            Backend::Wal if encryption.is_some() => Storage::WalPolicy,
            Backend::Wal => Storage::Wal,
            Backend::Raft => Storage::Raft,
            Backend::Etcd => Storage::Etcd,
        };
        compatibility::record(&server, storage, false)?;
        match inventory.backend {
            Backend::Wal => {
                let mut wal = BufWriter::new(create(&server.join("objects.wal"))?);
                for (key, object) in archive.objects {
                    let rv = store::resource_version(&object).context("missing object revision")?;
                    wal.write_all(&store::encode_wal_line(
                        rv,
                        &key,
                        Some(&serde_json::to_vec(&object)?),
                        encryption.as_ref(),
                    )?)?;
                    wal.write_all(b"\n")?;
                }
                // Preserve the high-water mark even if the last change was a delete.
                wal.write_all(&store::wal_line(
                    archive.revision,
                    &ObjectKey::new("", "", "", ""),
                    None,
                ))?;
                wal.write_all(b"\n")?;
                wal.flush()?;
                wal.get_ref().sync_all()?;
            }
            Backend::Raft => {
                let store = Store::open(None)?;
                store.restore(archive.objects, archive.revision);
                sm::StateMachine::seed(
                    &server.join("raft/snapshots"),
                    &store,
                    Default::default(),
                    encryption.as_ref(),
                )?;
                File::open(server.join("raft"))?.sync_all()?;
            }
            Backend::Etcd => {
                let file = create(&dir.join("etcd.json"))?;
                serde_json::to_writer(&file, &archive)?;
                file.sync_all()?;
            }
        }
    }
    Ok(manifest)
}

fn restore(set: &Set<'_>, output: &Path, policy: Option<&Path>) -> Result<Manifest> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(!output.try_exists()?, "restore target must be new");
    let tmp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    for name in ["server", "volumes", "applications"] {
        fs::create_dir(tmp.path().join(name))?;
    }
    let manifest = verify(set, Some((tmp.path(), policy)))?;
    for name in ["server", "volumes", "applications", ""] {
        File::open(tmp.path().join(name))?.sync_all()?;
    }
    // Claim the name exclusively. Never merge with an existing installation.
    fs::DirBuilder::new().mode(0o700).create(output)?;
    fs::rename(tmp.path(), output)?;
    File::open(parent)?.sync_all()?;
    Ok(manifest)
}

pub(crate) fn verify_for_upgrade(set: &Path, key_file: &Path, expected_ca_pem: &str, max_age: Duration) -> Result<()> {
    let manifest = verify(&Set::open(set, key_file)?, None)?;
    ensure!(
        manifest.inventory.backend == Backend::Raft && manifest.inventory.raft_index.is_some(),
        "HA upgrades require a committed Raft recovery set"
    );
    ensure!(
        manifest.inventory.ca_sha256 == sha256_hex(expected_ca_pem),
        "backup belongs to another cluster"
    );
    let time = UNIX_EPOCH
        .checked_add(Duration::from_secs(manifest.inventory.snapshot_unix))
        .context("invalid backup timestamp")?;
    ensure!(
        time.elapsed().context("backup timestamp in the future")? <= max_age,
        "backup exceeds maximum age"
    );
    Ok(())
}

#[cfg(test)]
mod tests;
