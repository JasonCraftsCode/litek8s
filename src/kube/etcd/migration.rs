//! Offline migration archives. Import reassigns object revisions and rebases
//! Event mirror references. The local CA, API credentials, service-account
//! keys and join identity live separately from object persistence.
//!
//! Archive version 1 is unchanged: keys stay sorted and the digest covers
//! that order. Import does not follow key order for a same-UID Event pair.
//! The copy with the greater source resourceVersion is imported later, and
//! equal source revisions stay equal. A converted mirror continues to refer
//! to its actual source. A pair coalesced by an offline rewrite keeps its
//! recorded source, preserving the logical payload and finalizer authority.
//! A non-event keeps the revision its key-order index would assign. Pairing
//! Events does not scan the rest of the archive.
//!
//! An older importer wrote every key alone, in key order, and may have
//! stopped between the two copies. Resume repairs a pair whose stored
//! revision order or mirror provenance disagrees with the archive and refuses
//! to clear the import marker until both hold. A completed legacy
//! import can be repaired offline using the original archive. WAL import is one
//! write into a new directory and does not split the pair.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use prost::Message;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::integrations::{ServerIntegrations, StorageBackend};
use crate::kube::encryption::Encryption;
use crate::kube::events;
use crate::kube::store::{
    ObjectKey, Store, parse_wal_line, read_complete_wal_line, resource_version, wal_line,
};

use super::{Backend, Mode, modification, object_range, point, put, stamp, value, version, wire};

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Export a quiesced local WAL or an up-to-date Raft snapshot.
    ExportLocal {
        #[arg(
            long,
            required_unless_present = "raft_snapshot",
            conflicts_with = "raft_snapshot"
        )]
        wal: Option<PathBuf>,
        #[arg(long)]
        raft_snapshot: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
    },
    /// Import an archive into a new standalone WAL data directory.
    ImportWal {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        data_dir: PathBuf,
    },
    /// Import an archive into a fenced etcd prefix, or repair Event ordering.
    ImportEtcd {
        #[arg(long)]
        input: PathBuf,
        /// Verify the original archive against a completed import and repair Event order.
        #[arg(long)]
        repair_event_order: bool,
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, value_name = "FILE")]
        encryption_provider_config: Option<PathBuf>,
        #[command(flatten)]
        etcd: ServerIntegrations,
    },
    /// Export a stopped API server's fenced etcd prefix.
    ExportEtcd {
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, value_name = "FILE")]
        encryption_provider_config: Option<PathBuf>,
        #[command(flatten)]
        etcd: ServerIntegrations,
    },
    /// Rewrite live etcd values with the current encryption providers while the API server is stopped.
    RewriteEtcd {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, value_name = "FILE")]
        encryption_provider_config: PathBuf,
        #[command(flatten)]
        etcd: ServerIntegrations,
    },
}

impl Command {
    pub async fn run(self) -> Result<()> {
        match self {
            Self::ExportLocal {
                wal,
                raft_snapshot,
                output,
            } => {
                let archive = if let Some(wal) = wal {
                    read_local(&wal, false)?
                } else {
                    read_local(&raft_snapshot.context("missing Raft snapshot")?, true)?
                };
                archive.export(&output)?;
                println!("exported {} objects", archive.objects.len());
            }
            Self::ImportWal { input, data_dir } => {
                let archive = Archive::read(&input)?;
                import_wal(&archive, &data_dir)?;
                println!("verified {} objects in the new WAL", archive.objects.len());
            }
            Self::ImportEtcd {
                input,
                repair_event_order,
                data_dir,
                encryption_provider_config,
                mut etcd,
            } => {
                let archive = Archive::read(&input)?;
                etcd.storage_backend = StorageBackend::Etcd;
                let (store, backend) = offline(
                    &etcd,
                    &data_dir,
                    encryption_provider_config.as_deref(),
                    Mode::Import,
                )
                .await?;
                let result = import_etcd(&archive, &store, &backend, repair_event_order).await;
                backend.revoke().await;
                result?;
                println!("verified {} objects in etcd", archive.objects.len());
            }
            Self::ExportEtcd {
                output,
                data_dir,
                encryption_provider_config,
                mut etcd,
            } => {
                etcd.storage_backend = StorageBackend::Etcd;
                let (store, backend) = offline(
                    &etcd,
                    &data_dir,
                    encryption_provider_config.as_deref(),
                    Mode::Export,
                )
                .await?;
                let archive = from_store(&store);
                backend.revoke().await;
                let archive = archive?;
                archive.export(&output)?;
                println!("exported {} objects", archive.objects.len());
            }
            Self::RewriteEtcd {
                data_dir,
                encryption_provider_config,
                mut etcd,
            } => {
                etcd.storage_backend = StorageBackend::Etcd;
                let (_store, backend) = offline(
                    &etcd,
                    &data_dir,
                    Some(&encryption_provider_config),
                    Mode::Rewrite,
                )
                .await?;
                let result = rewrite_etcd(&backend).await;
                backend.revoke().await;
                println!("rewrote {} objects in etcd", result?);
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub(in crate::kube) struct Archive {
    version: u8,
    pub(in crate::kube) revision: u64,
    digest: String,
    pub(in crate::kube) objects: Vec<(ObjectKey, Value)>,
}

impl Archive {
    pub(in crate::kube) fn new(revision: u64, objects: Vec<(ObjectKey, Value)>) -> Result<Self> {
        let mut archive = Self {
            version: 1,
            revision,
            digest: String::new(),
            objects,
        };
        archive.digest = archive.digest()?;
        archive.verify()?;
        Ok(archive)
    }

    fn digest(&self) -> Result<String> {
        let mut digest = Sha256::new();
        digest.update(self.revision.to_be_bytes());
        for entry in &self.objects {
            digest.update(serde_json::to_vec(entry)?);
        }
        Ok(hex::encode(digest.finalize()))
    }

    pub(in crate::kube) fn verify(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.digest == self.digest()?,
            "invalid storage archive version or checksum"
        );
        ensure!(
            self.objects.windows(2).all(|items| items[0].0 < items[1].0),
            "archive keys are duplicated or unsorted"
        );
        for (key, obj) in &self.objects {
            ensure!(
                [&key.group, &key.resource, &key.namespace, &key.name]
                    .iter()
                    .all(|part| !part.contains('/'))
                    && !key.name.is_empty()
                    && !key.resource.is_empty()
                    && obj.pointer("/metadata/name").and_then(Value::as_str)
                        == Some(key.name.as_str())
                    && obj
                        .pointer("/metadata/namespace")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        == key.namespace
                    && obj
                        .pointer("/metadata/uid")
                        .and_then(Value::as_str)
                        .is_some_and(|uid| !uid.is_empty())
                    && resource_version(obj).is_some_and(|rv| rv > 0 && rv <= self.revision),
                "invalid stored object at {key:?}"
            );
        }
        Ok(())
    }

    pub(in crate::kube) fn read(path: &Path) -> Result<Self> {
        let archive: Self = serde_json::from_reader(BufReader::new(File::open(path)?))?;
        archive.verify()?;
        Ok(archive)
    }

    fn export(&self, path: &Path) -> Result<()> {
        write_new(path, |writer| {
            serde_json::to_writer(writer, self)?;
            Ok(())
        })
    }

    fn compare(&self, other: &Self, subset: bool) -> Result<()> {
        ensure!(
            subset || self.objects.len() == other.objects.len(),
            "restored object count differs from the source"
        );
        let source: BTreeMap<_, _> = self
            .objects
            .iter()
            .map(|(key, object)| (key, normalized(key, object)))
            .collect();
        for (key, object) in &other.objects {
            ensure!(
                source.get(key) == Some(&normalized(key, object)),
                "restored object differs from source at {key:?}"
            );
        }
        Ok(())
    }
}

fn normalized(key: &ObjectKey, object: &Value) -> Value {
    let mut object = object.clone();
    object["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("resourceVersion");
    if is_event_key(key) {
        // Event provenance is checked against the restored peer revisions.
        events::strip_provenance(&mut object);
    }
    object
}

fn read_local(path: &Path, raft: bool) -> Result<Archive> {
    let mut file = BufReader::new(File::open(path)?);
    let mut line = Vec::new();
    let mut revision = 0;
    if raft {
        ensure!(
            file.read_until(b'\n', &mut line)? != 0,
            "empty Raft snapshot"
        );
        let header: Value = serde_json::from_slice(&line)?;
        revision = header
            .pointer("/rv")
            .and_then(Value::as_u64)
            .context("Raft snapshot has no resourceVersion")?;
    }
    let mut objects = BTreeMap::new();
    for index in (1 + usize::from(raft)).. {
        let has_record = if raft {
            line.clear();
            file.read_until(b'\n', &mut line)
                .with_context(|| format!("cannot read snapshot record at line {index}"))?
                != 0
        } else {
            read_complete_wal_line(&mut file, &mut line, index)
                .with_context(|| format!("cannot read WAL record at line {index}"))?
        };
        if !has_record {
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let line = std::str::from_utf8(&line).with_context(|| {
            if raft {
                format!("cannot read snapshot record at line {index}")
            } else {
                format!("cannot read object record at line {index}; offline export requires a plaintext WAL")
            }
        })?;
        let (key, rv, object) = parse_wal_line(line)
            .with_context(|| format!("invalid object record at line {index}"))?;
        revision = revision.max(rv);
        match object {
            Some(object) => {
                ensure!(
                    resource_version(&object) == Some(rv),
                    "object metadata revision differs from its WAL record"
                );
                objects.insert(key, object);
            }
            None => {
                objects.remove(&key);
            }
        }
    }
    Archive::new(revision, objects.into_iter().collect())
}

/// Import groups as `(anchor, members)`. `anchor` is the key-order index
/// whose revision the group keeps, so a non-event still receives
/// `archive.revision + index + 1`. An equal-revision Event pair shares the
/// later copy's index instead of collapsing every later key. The newer copy
/// of an unequal pair is written at the later index; the older copy uses the
/// earlier index.
fn event_import_groups(objects: &[(ObjectKey, Value)]) -> Vec<(usize, Vec<usize>)> {
    let n = objects.len();
    let peer = event_peers(objects);
    let mut emitted = vec![false; n];
    let mut deferred: Vec<Option<ImportDefer>> = vec![None; n];
    let mut groups = Vec::new();
    for i in 0..n {
        if !emitted[i] {
            if let Some(j) = peer[i].filter(|&j| j > i && !emitted[j]) {
                let left = resource_version(&objects[i].1).unwrap_or(0);
                let right = resource_version(&objects[j].1).unwrap_or(0);
                match left.cmp(&right) {
                    std::cmp::Ordering::Equal => {
                        // Hold both until the later key so objects between
                        // them keep their key-order revisions.
                        deferred[j] = Some(ImportDefer::Pair(i, j));
                        emitted[i] = true;
                        emitted[j] = true;
                    }
                    std::cmp::Ordering::Greater => {
                        // Key order would make the older copy newer. Write it
                        // in this slot and the authoritative copy in its slot.
                        groups.push((i, vec![j]));
                        emitted[j] = true;
                        deferred[j] = Some(ImportDefer::One(i));
                        emitted[i] = true;
                    }
                    std::cmp::Ordering::Less => {
                        groups.push((i, vec![i]));
                        emitted[i] = true;
                    }
                }
            } else {
                groups.push((i, vec![i]));
                emitted[i] = true;
            }
        }
        if let Some(extra) = deferred[i].take() {
            groups.push((i, extra.members()));
        }
    }
    groups
}

#[derive(Clone)]
enum ImportDefer {
    One(usize),
    Pair(usize, usize),
}

impl ImportDefer {
    fn members(self) -> Vec<usize> {
        match self {
            ImportDefer::One(index) => vec![index],
            ImportDefer::Pair(left, right) => vec![left, right],
        }
    }
}

/// Same-UID Event peers, found from the event keys only.
fn event_peers(objects: &[(ObjectKey, Value)]) -> Vec<Option<usize>> {
    let mut by_name: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    for (index, (key, _)) in objects.iter().enumerate() {
        if is_event_key(key) {
            by_name
                .entry((&key.namespace, &key.name))
                .or_default()
                .push(index);
        }
    }
    let mut peer = vec![None; objects.len()];
    for indices in by_name.values() {
        for (offset, &left) in indices.iter().enumerate() {
            if peer[left].is_some() {
                continue;
            }
            for &right in indices.iter().skip(offset + 1) {
                if peer[right].is_none() && same_event_pair(&objects[left], &objects[right]) {
                    peer[left] = Some(right);
                    peer[right] = Some(left);
                    break;
                }
            }
        }
    }
    peer
}

fn is_event_key(key: &ObjectKey) -> bool {
    key.resource == "events" && (key.group.is_empty() || key.group == "events.k8s.io")
}

fn event_pair_indexes(objects: &[(ObjectKey, Value)]) -> Vec<(usize, usize)> {
    event_peers(objects)
        .into_iter()
        .enumerate()
        .filter_map(|(left, right)| {
            right
                .filter(|right| *right > left)
                .map(|right| (left, right))
        })
        .collect()
}

/// Stored revisions must follow the archive, including an equal tie.
fn stored_pair_matches(
    source_left: u64,
    source_right: u64,
    stored_left: u64,
    stored_right: u64,
) -> bool {
    match source_left.cmp(&source_right) {
        std::cmp::Ordering::Equal => stored_left == stored_right,
        std::cmp::Ordering::Less => stored_left < stored_right,
        std::cmp::Ordering::Greater => stored_left > stored_right,
    }
}

fn same_event_pair(left: &(ObjectKey, Value), right: &(ObjectKey, Value)) -> bool {
    is_event_key(&left.0)
        && is_event_key(&right.0)
        && left.0.group != right.0.group
        && left.0.namespace == right.0.namespace
        && left.0.name == right.0.name
        && crate::kube::server::same_event_identity(&left.1, &right.1)
}

fn import_wal(archive: &Archive, dir: &Path) -> Result<()> {
    ensure!(
        !super::super::ha::is_member(dir) && !dir.join(super::MARKER).exists(),
        "choose a new data directory for the WAL"
    );
    std::fs::create_dir_all(dir)?;
    let path = dir.join("objects.wal");
    let groups = event_import_groups(&archive.objects);
    archive
        .revision
        .checked_add(archive.objects.len() as u64)
        .context("resourceVersion overflow importing WAL")?;
    let mut revisions = vec![0; archive.objects.len()];
    for (anchor, group) in &groups {
        for &index in group {
            revisions[index] = archive.revision + *anchor as u64 + 1;
        }
    }
    let peers = event_peers(&archive.objects);
    write_new(&path, |out| {
        for (_, group) in groups {
            for index in group {
                let (key, archived) = &archive.objects[index];
                let mut object = archived.clone();
                let rv = revisions[index];
                if is_event_key(key) {
                    let peer = peers[index].map(|other| (&archive.objects[other].1, revisions[other]));
                    rebase_event_provenance(&mut object, peer);
                }
                stamp(&mut object, rv)?;
                let bytes = serde_json::to_vec(&object)?;
                out.write_all(&wal_line(rv, key, Some(&bytes)))?;
                out.write_all(b"\n")?;
            }
        }
        if archive.objects.is_empty() && archive.revision > 0 {
            out.write_all(&wal_line(
                archive.revision,
                &ObjectKey::new("", "", "", ""),
                None,
            ))?;
            out.write_all(b"\n")?;
        }
        Ok(())
    })?;
    let restored = read_local(&path, false)?;
    archive.compare(&restored, false)?;
    for (left, right) in event_pair_indexes(&archive.objects) {
        ensure!(
            event_pair_matches(
                &archive.objects[left].0.group,
                (&archive.objects[left].1, &archive.objects[right].1),
                (&restored.objects[left].1, &restored.objects[right].1),
            ),
            "restored WAL Event pair differs from the archive at {:?}", archive.objects[left].0
        );
    }
    Ok(())
}

async fn offline(
    config: &ServerIntegrations,
    dir: &Path,
    policy: Option<&Path>,
    mode: Mode,
) -> Result<(Arc<Store>, Arc<Backend>)> {
    config.validate(Some(dir), super::super::ha::is_member(dir))?;
    super::validate_data_dir(Some(dir), config)?;
    ensure!(
        config.etcd_api_endpoint.is_none(),
        "storage migration does not take --etcd-api-endpoint"
    );
    let encryption = policy.map(Encryption::load).transpose()?.map(Arc::new);
    let store = Arc::new(Store::open(None)?);
    let backend = Backend::open_inner(config, &store, dir, encryption, mode).await?;
    Ok((store, backend))
}

fn from_store(store: &Store) -> Result<Archive> {
    let (objects, rv) = store.export();
    let decoded = objects
        .into_iter()
        .map(|(k, _, json)| Ok((k, serde_json::from_slice(&json)?)))
        .collect::<Result<Vec<_>>>()?;
    Archive::new(rv, decoded)
}

async fn import_etcd(archive: &Archive, store: &Store, backend: &Backend, repair_event_order: bool) -> Result<()> {
    let keys = &backend.keys;
    let fence = || value(&keys.writer, backend.token.clone());
    let snapshot = from_store(store)?;
    // A fresh import sets the base after connecting. Its running read view
    // still uses raw etcd revisions, while the next server will add the base.
    let revision_offset = if backend.revision_base == 0 { archive.revision } else { 0 };
    let pairs = event_pair_indexes(&archive.objects);
    let import_id = if repair_event_order {
        format!("repair-event-order:{}", archive.digest)
    } else {
        archive.digest.clone()
    };
    let progress = backend.client.range(point(&keys.importing)).await?;
    backend.revision(progress.header)?;
    if let Some(marker) = progress.kvs.first() {
        ensure!(
            marker.value == import_id.as_bytes() && backend.revision_base == archive.revision,
            "the incomplete etcd import or repair requires the same archive and mode"
        );
        archive.compare(&snapshot, !repair_event_order)?;
    } else {
        let mut compares = vec![fence(), version(&keys.importing, 0)];
        let mut ops = vec![put(&keys.importing, import_id.as_bytes().to_vec(), 0)];
        if repair_event_order {
            ensure!(
                backend.revision_base == archive.revision,
                "the archive revision does not match the completed etcd import"
            );
            archive.compare(&snapshot, false)?;
            let base = backend.client.range(point(&keys.revision_base)).await?;
            backend.revision(base.header)?;
            let base = base.kvs.first().context("this etcd prefix has no import revision base")?;
            compares.push(modification(&keys.revision_base, base.mod_revision));
            for &(left, right) in &pairs {
                let (left_key, left_object) = &archive.objects[left];
                let (right_key, right_object) = &archive.objects[right];
                let (left_rv, right_rv) = pair_revisions(store, left_key, right_key)?;
                if !store_pair_matches(store, (left_key, left_object), (right_key, right_object), revision_offset)? {
                    verify_legacy_pair(backend, (left_key, left_object, left_rv), (right_key, right_object, right_rv)).await?;
                }
            }
        } else {
            ensure!(
                snapshot.objects.is_empty() && backend.revision_base == 0,
                "etcd prefix must be empty before importing"
            );
            compares.push(version(&keys.revision_base, 0));
            ops.push(put(&keys.revision_base, archive.revision.to_string().into_bytes(), 0));
        }
        let started = backend.client.txn(compares, ops).await?;
        backend.revision(started.header)?;
        ensure!(started.succeeded, "failed to mark the import in progress");
    }
    for (_, group) in event_import_groups(&archive.objects) {
        let pending: Vec<usize> = group
            .into_iter()
            .filter(|index| store.get(&archive.objects[*index].0).is_none())
            .collect();
        if pending.is_empty() {
            continue;
        }
        // One transaction gives an equal-revision pair the same mod_revision.
        // Resume writes whatever is still absent; a pair split by a crash
        // cannot share a revision again.
        let pair = (pending.len() == 2).then(|| &archive.objects[pending[0]].0);
        let mut compares = vec![fence()];
        let mut ops = Vec::with_capacity(pending.len());
        for index in pending {
            let (object_key, archived) = &archive.objects[index];
            let mut object = archived.clone();
            if is_event_key(object_key) {
                // A follow-up fenced pair write installs the exact reference
                // once both new revisions are known.
                events::strip_provenance(&mut object);
            }
            let key = keys.object(object_key);
            compares.push(version(&key, 0));
            ops.push(put_object(backend, object_key, &key, &object)?);
        }
        let response = match pair {
            Some(key) => event_pair_txn(backend, key, "import", compares, ops).await?,
            None => backend.client.txn(compares, ops).await?,
        };
        backend.revision(response.header)?;
        ensure!(response.succeeded, "etcd import write conflicted");
    }
    backend.barrier(None).await?;
    let mut rewrote_event_pair = false;
    for &(left, right) in &pairs {
        let (left_key, left_object) = &archive.objects[left];
        let (right_key, right_object) = &archive.objects[right];
        if !store_pair_matches(store, (left_key, left_object), (right_key, right_object), revision_offset)? {
            let (stored_left, stored_right) = pair_revisions(store, left_key, right_key)?;
            let left = (left_key, left_object, stored_left);
            let right = (right_key, right_object, stored_right);
            if repair_event_order {
                verify_legacy_pair(backend, left, right).await?;
            }
            rewrite_event_pair(backend, left, right, revision_offset).await?;
            rewrote_event_pair = true;
        }
    }
    if backend.encryption.is_some() {
        // A resumed import can contain values written with an older provider.
        // Rebase the Event provenance first, then rewrite the live values
        // before checking the final archive and clearing the import marker.
        rewrite_etcd_with(backend, revision_offset, async |_| Ok(())).await?;
    } else if rewrote_event_pair {
        backend.barrier(None).await?;
    }
    for &(left, right) in &pairs {
        let (left_key, left_object) = &archive.objects[left];
        let (right_key, right_object) = &archive.objects[right];
        ensure!(
            store_pair_matches(store, (left_key, left_object), (right_key, right_object), revision_offset)?,
            "Event revision order or provenance differs from the archive at {left_key:?} and {right_key:?}; the import marker was kept"
        );
    }
    archive.compare(&from_store(store)?, false)?;
    let marker = backend
        .client
        .range(point(&keys.importing))
        .await?
        .kvs
        .into_iter()
        .next()
        .context("import marker disappeared")?;
    ensure!(marker.value == import_id.as_bytes(), "the import marker changed");
    let done = backend
        .client
        .txn(
            vec![fence(), modification(&keys.importing, marker.mod_revision)],
            vec![wire::Op {
                request: Some(wire::op::Request::Delete(wire::Delete {
                    key: keys.importing.clone(),
                })),
            }],
        )
        .await?;
    backend.revision(done.header)?;
    ensure!(done.succeeded, "etcd import finalization conflicted");
    Ok(())
}

/// Retain only provenance verified against the original pair and rebase
/// a converted copy's reference onto the destination source revision.
fn rebase_event_provenance(object: &mut Value, peer: Option<(&Value, u64)>) {
    let rewrite_source = peer.is_some_and(|(peer, _)| events::is_rewrite_source(object, peer));
    let source = peer.filter(|(source, _)| events::is_mirror(object, source));
    events::strip_provenance(object);
    if let Some((_, source_rv)) = source {
        events::mark_mirror(object, source_rv);
    }
    if rewrite_source {
        events::mark_rewrite_source(object);
    }
}

fn store_pair_matches(
    store: &Store,
    left: (&ObjectKey, &Value),
    right: (&ObjectKey, &Value),
    revision_offset: u64,
) -> Result<bool> {
    let read = |key| -> Result<Value> {
        let mut object = store.get(key).context("imported Event is missing")?;
        let revision = resource_version(&object).context("imported Event has no revision")?
            .checked_add(revision_offset).context("Event revision overflow importing etcd")?;
        stamp(&mut object, revision)?;
        Ok(object)
    };
    let stored_left = read(left.0)?;
    let stored_right = read(right.0)?;
    Ok(event_pair_matches(
        &left.0.group,
        (left.1, right.1),
        (&stored_left, &stored_right),
    ))
}

fn event_pair_matches(
    left_group: &str,
    (left, right): (&Value, &Value),
    (stored_left, stored_right): (&Value, &Value),
) -> bool {
    if events::use_peer(left_group, Some(left), Some(right))
        != events::use_peer(left_group, Some(stored_left), Some(stored_right))
    {
        return false;
    }
    if events::is_rewrite_source(stored_left, stored_right)
        || events::is_rewrite_source(stored_right, stored_left)
    {
        // A revision-fenced storage rewrite coalesces the pair without
        // changing which copy supplies the logical Event.
        return true;
    }
    if events::is_rewrite_source(left, right) || events::is_rewrite_source(right, left) {
        return false;
    }
    stored_pair_matches(
        resource_version(left).unwrap_or(0),
        resource_version(right).unwrap_or(0),
        resource_version(stored_left).unwrap_or(0),
        resource_version(stored_right).unwrap_or(0),
    ) && events::is_mirror(left, right) == events::is_mirror(stored_left, stored_right)
        && events::is_mirror(right, left) == events::is_mirror(stored_right, stored_left)
}

fn pair_revisions(store: &Store, left: &ObjectKey, right: &ObjectKey) -> Result<(u64, u64)> {
    Ok((
        store.resource_version_of(left).context("imported core Event is missing")?,
        store.resource_version_of(right).context("imported alternate Event is missing")?,
    ))
}

fn legacy_import_record(
    kv: &wire::KeyValue,
    decoded: &Value,
    object: &Value,
    revision: Option<i64>,
) -> bool {
    kv.version == 1 && revision == Some(kv.mod_revision) && decoded == object
}

async fn verify_legacy_pair(
    backend: &Backend,
    left: (&ObjectKey, &Value, u64),
    right: (&ObjectKey, &Value, u64),
) -> Result<()> {
    for (key, object, rv) in [left, right] {
        let row = backend.client.range(point(&backend.keys.object(key))).await?;
        backend.revision(row.header)?;
        let original = || format!("Event {key:?} is no longer the original import record");
        let kv = row.kvs.first().with_context(original)?;
        let decoded = backend.decode_object(key, kv)?;
        ensure!(
            legacy_import_record(kv, &decoded, object, backend.etcd_rv(rv).ok()),
            "{}",
            original()
        );
    }
    Ok(())
}

async fn rewrite_event_pair(
    backend: &Backend,
    left: (&ObjectKey, &Value, u64),
    right: (&ObjectKey, &Value, u64),
    revision_offset: u64,
) -> Result<()> {
    let (left_key, left_object, left_rv) = left;
    let (right_key, right_object, right_rv) = right;
    let left_path = backend.keys.object(left_key);
    let right_path = backend.keys.object(right_key);
    let mut compares = vec![value(&backend.keys.writer, backend.token.clone())];
    let (pair_compares, ops) = event_repair_transaction(
        (&left_path, left_object, backend.etcd_rv(left_rv)?),
        (&right_path, right_object, backend.etcd_rv(right_rv)?),
        (left_rv, right_rv),
        revision_offset,
        |path, json| backend.object_value(&backend.keys.object_key(path)?, path, json),
    )?;
    compares.extend(pair_compares);
    let response = event_pair_txn(backend, left_key, "import repair", compares, ops).await?;
    backend.revision(response.header)?;
    ensure!(response.succeeded, "etcd import Event pair changed during repair");
    Ok(())
}

fn event_repair_transaction(
    left: (&[u8], &Value, i64),
    right: (&[u8], &Value, i64),
    (stored_left, stored_right): (u64, u64),
    revision_offset: u64,
    encode: impl Fn(&[u8], &[u8]) -> Result<Vec<u8>>,
) -> Result<([wire::Compare; 2], Vec<wire::Op>)> {
    let (left_key, left_object, left_rv) = left;
    let (right_key, right_object, right_rv) = right;
    let rebased_put = |key, object: &Value, peer: &Value, peer_rv: u64| -> Result<_> {
        let mut rebased = object.clone();
        let source_rv = peer_rv.checked_add(revision_offset).context("Event revision overflow importing etcd")?;
        rebase_event_provenance(&mut rebased, Some((peer, source_rv)));
        Ok(put(key, encode(key, &serde_json::to_vec(&rebased)?)?, 0))
    };
    // Rewriting only the newer source copy is enough to restore a strict
    // ordering. A source tie requires both keys in one transaction.
    let ops = match resource_version(left_object).cmp(&resource_version(right_object)) {
        std::cmp::Ordering::Greater => vec![rebased_put(left_key, left_object, right_object, stored_right)?],
        std::cmp::Ordering::Less => vec![rebased_put(right_key, right_object, left_object, stored_left)?],
        std::cmp::Ordering::Equal => vec![
            rebased_put(left_key, left_object, right_object, stored_right)?,
            rebased_put(right_key, right_object, left_object, stored_left)?,
        ],
    };
    Ok(([modification(left_key, left_rv), modification(right_key, right_rv)], ops))
}

async fn rewrite_etcd(backend: &Backend) -> Result<usize> {
    rewrite_etcd_with(backend, 0, async |_| Ok(())).await
}

async fn rewrite_etcd_with(
    backend: &Backend,
    revision_offset: u64,
    mut after_replacement: impl AsyncFnMut(usize) -> Result<()>,
) -> Result<usize> {
    // Opening the backend verified the entire live snapshot before the
    // first rewrite. Page a pinned revision and compare each source revision
    // plus the same writer token before replacing a value.
    let revision = backend.writer_revision().await?;
    let mut request = object_range(backend.keys.objects.clone(), revision);
    let mut rewritten = 0;
    let mut paired = HashSet::new();
    loop {
        let (page, more) = backend.object_page(&mut request).await?;
        for kv in page {
            if paired.remove(&kv.key) {
                continue;
            }
            let key = backend.keys.object_key(&kv.key)?;
            let (json, current) =
                Encryption::open_etcd(backend.encryption.as_deref(), &key, &kv.key, &kv.value)?;
            if current {
                continue;
            }
            let mut compares = vec![
                value(&backend.keys.writer, backend.token.clone()),
                modification(&kv.key, kv.mod_revision),
            ];
            let mut ops = Vec::with_capacity(2);
            if let Some(peer) = events::peer(&key) {
                let peer_path = backend.keys.object(&peer);
                let response = backend
                    .client
                    .range(wire::Range {
                        revision,
                        ..point(&peer_path)
                    })
                    .await?;
                backend.revision(response.header)?;
                if let Some(peer_kv) = response.kvs.first() {
                    let object = serde_json::from_slice(&json)?;
                    let peer_object = backend.decode_object(&peer, peer_kv)?;
                    if let Some((object, peer_object)) = event_rewrite_values(
                        backend,
                        &key,
                        (&kv, object),
                        (peer_kv, peer_object),
                        revision_offset,
                    )? {
                        compares.push(modification(&peer_path, peer_kv.mod_revision));
                        ops.push(put_object(backend, &key, &kv.key, &object)?);
                        ops.push(put_object(backend, &peer, &peer_path, &peer_object)?);
                        if peer_path > kv.key {
                            paired.insert(peer_path);
                        }
                    }
                } else {
                    compares.push(version(&peer_path, 0));
                }
            }
            if ops.is_empty() {
                ops.push(put(&kv.key, backend.object_value(&key, &kv.key, &json)?, 0));
            }
            let replaced = ops.len();
            let result = if replaced == 2 {
                event_pair_txn(backend, &key, "rewrite", compares, ops).await?
            } else {
                backend.client.txn(compares, ops).await?
            };
            backend.revision(result.header)?;
            ensure!(
                result.succeeded,
                "etcd rewrite lost its writer lease or the object changed; rerun the rewrite"
            );
            rewritten += replaced;
            after_replacement(rewritten).await?;
        }
        if !more {
            break;
        }
    }
    backend.barrier(None).await?;
    Ok(rewritten)
}

async fn event_pair_txn(
    backend: &Backend,
    key: &ObjectKey,
    action: &str,
    compare: Vec<wire::Compare>,
    success: Vec<wire::Op>,
) -> Result<wire::TxnResponse> {
    let request = wire::Txn { compare, success };
    let bytes = request.encoded_len();
    backend.client.txn_request(request).await.with_context(|| {
        format!(
            "etcd {action} transaction for Event {}/{} (core/v1 and events.k8s.io/v1, {bytes} protobuf bytes)",
            key.namespace, key.name
        )
    })
}

fn put_object(backend: &Backend, key: &ObjectKey, path: &[u8], object: &Value) -> Result<wire::Op> {
    Ok(put(
        path,
        backend.object_value(key, path, &serde_json::to_vec(object)?)?,
        0,
    ))
}

/// Both replacements acquire one etcd revision. Record the source chosen
/// from the old pair so tying the revisions cannot change logical content.
fn event_rewrite_values(
    backend: &Backend,
    key: &ObjectKey,
    (row, mut object): (&wire::KeyValue, Value),
    (peer_row, mut peer): (&wire::KeyValue, Value),
    revision_offset: u64,
) -> Result<Option<(Value, Value)>> {
    if !events::same_identity(&object, &peer) {
        return Ok(None);
    }
    let offset = |rv: u64| {
        rv.checked_add(revision_offset)
            .context("Event revision overflow rewriting etcd")
    };
    // The legacy importer copied archive values verbatim. A first-version
    // row still carries its source revision in the import's old revision
    // range. API creates remove it, and later writes advance the etcd version.
    let archive_revision = offset(backend.revision_base)?;
    let original = |row: &wire::KeyValue, object: &Value| {
        row.version == 1
            && resource_version(object).is_some_and(|rv| rv > 0 && rv <= archive_revision)
    };
    let archived_source = (original(row, &object) && original(peer_row, &peer))
        .then(|| events::use_peer(&key.group, Some(&object), Some(&peer)));
    stamp(
        &mut object,
        offset(backend.kubernetes_rv(row.mod_revision)?)?,
    )?;
    stamp(
        &mut peer,
        offset(backend.kubernetes_rv(peer_row.mod_revision)?)?,
    )?;
    let use_peer = events::use_peer(&key.group, Some(&object), Some(&peer));
    // Keep both original rows eligible for the archive-verified repair.
    ensure!(
        archived_source.is_none_or(|source| source == use_peer),
        "etcd Event {}/{} has reversed legacy import authority. Retry with the original archive using storage import-etcd --repair-event-order before rewriting this pair",
        key.namespace,
        key.name
    );
    events::strip_provenance(&mut object);
    events::strip_provenance(&mut peer);
    events::mark_rewrite_source(if use_peer { &mut peer } else { &mut object });
    Ok(Some((object, peer)))
}

fn write_new(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<()>) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", super::uuid()));
    let result = (|| {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        let mut out = BufWriter::new(file);
        write(&mut out)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        std::fs::hard_link(&tmp, path).with_context(|| {
            format!(
                "create {} without replacing an existing file",
                path.display()
            )
        })?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    let _ = std::fs::remove_file(tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(litek8s_fixture = "etcd")]
    fn rewrite_fixture(prefix: &str) -> Result<(PathBuf, ServerIntegrations)> {
        let work = PathBuf::from(
            std::env::var_os("LITEK8S_REWRITE_FIXTURE_DIR")
                .context("run bench/etcd-encryption-e2e.sh to provision the disposable prefix")?,
        );
        let port: u16 = std::env::var("LITEK8S_REWRITE_FIXTURE_PORT")?.parse()?;
        let config = ServerIntegrations {
            storage_backend: StorageBackend::Etcd,
            etcd_endpoints: vec![format!("https://127.0.0.1:{port}")],
            etcd_prefix: Some(prefix.into()),
            etcd_ca_file: Some(work.join("ca.crt")),
            etcd_cert_file: Some(work.join("client.crt")),
            etcd_key_file: Some(work.join("client.key")),
            ..Default::default()
        };
        Ok((work, config))
    }

    #[cfg(litek8s_fixture = "etcd")]
    async fn revoke_writer(backend: &Backend) -> Result<()> {
        // Keep the backend's local state intact to exercise the txn compare.
        let id = backend.lease.load(std::sync::atomic::Ordering::Acquire);
        let _: wire::Empty = backend
            .client
            .rpc("/etcdserverpb.Lease/LeaseRevoke", wire::LeaseId { id })
            .await?;
        Ok(())
    }

    #[cfg(litek8s_fixture = "etcd")]
    #[tokio::test]
    async fn rewrite_is_fenced_after_first_replacement() -> Result<()> {
        let (work, config) = rewrite_fixture("/litek8s-spec12-14c-import")?;
        let (_store, backend) = offline(
            &config,
            &work.join("import-identity"),
            Some(&work.join("rotate.yaml")),
            Mode::Rewrite,
        )
        .await?;
        let result = rewrite_etcd_with(&backend, 0, async |rewritten| {
            assert_eq!(
                rewritten, 1,
                "a replacement committed after lease revocation"
            );
            revoke_writer(&backend).await
        })
        .await;
        backend.revoke().await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "etcd rewrite lost its writer lease or the object changed; rerun the rewrite"
        );
        Ok(())
    }

    #[cfg(litek8s_fixture = "etcd")]
    #[tokio::test]
    async fn rewrite_preserves_event_authority_during_fencing_and_archive_import() -> Result<()> {
        use serde_json::json;

        let prefix = format!("/litek8s-event-rewrite-{}", super::super::uuid());
        let (work, config) = rewrite_fixture(&prefix)?;
        let fixture = tempfile::tempdir_in(work)?;
        let policy = |name, keys, read_plaintext| -> Result<PathBuf> {
            let path = fixture.path().join(name);
            let mut providers = vec![json!({"aesgcm": {"keys": keys}})];
            if read_plaintext {
                providers.push(json!({"identity": {}}));
            }
            std::fs::write(
                &path,
                serde_json::to_vec(&json!({
                    "apiVersion": "apiserver.config.k8s.io/v1",
                    "kind": "EncryptionConfiguration",
                    "resources": [{
                        "resources": ["events"],
                        "providers": providers
                    }]
                }))?,
            )?;
            Ok(path)
        };
        let old = json!({"name":"old", "secret":"AAECAwQFBgcICQoLDA0ODw=="});
        let new = json!({"name":"new", "secret":"Dw4NDAsKCQgHBgUEAwIBAA=="});
        let old_policy = policy("old.json", json!([old]), false)?;
        let rotation = policy("rotation.json", json!([new, old]), false)?;
        let new_policy = policy("new.json", json!([new]), false)?;
        let source_dir = fixture.path().join("source");
        let mut rows = Vec::new();
        for (name, verified_mirror) in [("deleting", false), ("mirrored", true)] {
            let core = ObjectKey::new("", "events", "default", name);
            let alternate = events::peer(&core).unwrap();
            let mut source = event_object(name, 4, &["example.dev/hold"]);
            source["metadata"]["name"] = json!(name);
            source["message"] = json!("authoritative");
            if verified_mirror {
                let source = events::convert(&alternate.group, source);
                let mut mirror = events::convert(&core.group, source.clone());
                stamp(&mut mirror, 9)?;
                events::mark_mirror(&mut mirror, 4);
                rows.extend([(core, mirror), (alternate, source)]);
            } else {
                let mut stale = events::convert(&alternate.group, source.clone());
                stamp(&mut source, 9)?;
                stale["note"] = json!("stale");
                stale["metadata"]
                    .as_object_mut()
                    .unwrap()
                    .remove("finalizers");
                stale["metadata"]["deletionTimestamp"] = json!("2099-01-01T00:00:00Z");
                stale["metadata"]["deletionGracePeriodSeconds"] = json!(0);
                rows.extend([(core, source), (alternate, stale)]);
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        let original = Archive::new(9, rows)?;
        let assert_contents = |store: &Store| -> Result<()> {
            original.compare(&from_store(store)?, false)?;
            for name in ["deleting", "mirrored"] {
                let core = store
                    .get(&ObjectKey::new("", "events", "default", name))
                    .unwrap();
                let alternate = store
                    .get(&ObjectKey::new("events.k8s.io", "events", "default", name))
                    .unwrap();
                assert_eq!(
                    events::use_peer("", Some(&core), Some(&alternate)),
                    name == "mirrored"
                );
                for group in events::GROUPS {
                    let (own, peer) = if group.is_empty() {
                        (&core, &alternate)
                    } else {
                        (&alternate, &core)
                    };
                    let logical = events::logical(group, Some(own), Some(peer)).unwrap();
                    let text = if group.is_empty() { "message" } else { "note" };
                    assert_eq!(logical[text], "authoritative");
                    assert_eq!(
                        logical["metadata"]["finalizers"],
                        json!(["example.dev/hold"])
                    );
                    assert_eq!(
                        logical["metadata"]["deletionTimestamp"].is_string(),
                        name == "deleting"
                    );
                    assert!(logical.get("litek8sEventRewriteSource").is_none());
                }
            }
            Ok(())
        };
        let (store, backend) =
            offline(&config, &source_dir, Some(&old_policy), Mode::Import).await?;
        import_etcd(&original, &store, &backend, false).await?;
        backend.revoke().await;
        // Reopening applies the imported revision offset to the physical rows.
        let (store, backend) =
            offline(&config, &source_dir, Some(&rotation), Mode::Rewrite).await?;
        assert_contents(&store)?;
        let deleting = ObjectKey::new("", "events", "default", "deleting");
        let original_revisions =
            pair_revisions(&store, &deleting, &events::peer(&deleting).unwrap())?;
        assert_ne!(original_revisions.0, original_revisions.1);
        let result = rewrite_etcd_with(&backend, 0, async |rewritten| {
            assert_eq!(rewritten, 2);
            revoke_writer(&backend).await
        })
        .await;
        backend.revoke().await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("lost its writer lease")
        );

        let (store, backend) =
            offline(&config, &source_dir, Some(&rotation), Mode::Rewrite).await?;
        assert_contents(&store)?;
        let rewritten_revisions =
            pair_revisions(&store, &deleting, &events::peer(&deleting).unwrap())?;
        assert_eq!(rewritten_revisions.0, rewritten_revisions.1);
        assert!(rewritten_revisions.0 > original_revisions.1);
        assert_eq!(rewrite_etcd(&backend).await?, 2);
        assert_eq!(rewrite_etcd(&backend).await?, 0);
        assert_eq!(
            rewritten_revisions,
            pair_revisions(&store, &deleting, &events::peer(&deleting).unwrap())?
        );
        backend.revoke().await;

        let (store, backend) =
            offline(&config, &source_dir, Some(&new_policy), Mode::Export).await?;
        assert_contents(&store)?;
        let rewritten = from_store(&store)?;
        backend.revoke().await;
        let wal_dir = fixture.path().join("wal");
        import_wal(&rewritten, &wal_dir)?;
        assert_contents(&Store::open(Some(&wal_dir))?)?;

        let target = ServerIntegrations {
            etcd_prefix: Some(format!("{prefix}-target")),
            ..config.clone()
        };
        let target_dir = fixture.path().join("target");
        let (store, backend) =
            offline(&target, &target_dir, Some(&new_policy), Mode::Import).await?;
        import_etcd(&rewritten, &store, &backend, false).await?;
        assert_contents(&store)?;
        backend.revoke().await;
        let (store, backend) =
            offline(&target, &target_dir, Some(&new_policy), Mode::Import).await?;
        import_etcd(&rewritten, &store, &backend, true).await?;
        assert_contents(&store)?;
        backend.revoke().await;

        // Model the legacy importer: copy the archive values verbatim in
        // key order, then leave the revision base as the only import marker.
        let legacy = ServerIntegrations {
            etcd_prefix: Some(format!("{prefix}-legacy")),
            ..config
        };
        let legacy_dir = fixture.path().join("legacy");
        let (_store, backend) = offline(&legacy, &legacy_dir, None, Mode::Import).await?;
        let mut ops = vec![put(
            &backend.keys.revision_base,
            original.revision.to_string().into_bytes(),
            0,
        )];
        ops.extend(
            original
                .objects
                .iter()
                .map(|(key, object)| put_object(&backend, key, &backend.keys.object(key), object))
                .collect::<Result<Vec<_>>>()?,
        );
        for op in ops {
            let fence = value(&backend.keys.writer, backend.token.clone());
            assert!(backend.client.txn(vec![fence], vec![op]).await?.succeeded);
        }
        backend.revoke().await;

        let stale = events::peer(&deleting).unwrap();
        let (store, backend) = offline(&legacy, &legacy_dir, None, Mode::Export).await?;
        let core = store.get(&deleting).unwrap();
        let alternate = store.get(&stale).unwrap();
        assert!(events::use_peer("", Some(&core), Some(&alternate)));
        assert!(events::pending_delete(
            &events::logical("", Some(&core), Some(&alternate)).unwrap()
        ));
        let before = pair_revisions(&store, &deleting, &stale)?;
        backend.revoke().await;
        let archived = |key| {
            original
                .objects
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, object)| object)
                .unwrap()
        };

        let to_new = policy("plaintext-to-new.json", json!([new]), true)?;
        for _ in 0..2 {
            let (store, backend) =
                offline(&legacy, &legacy_dir, Some(&to_new), Mode::Rewrite).await?;
            let error = rewrite_etcd(&backend).await.unwrap_err().to_string();
            assert!(
                error.contains("default/deleting has reversed legacy import authority"),
                "{error}"
            );
            assert!(
                error.contains("storage import-etcd --repair-event-order"),
                "{error}"
            );
            assert_eq!(pair_revisions(&store, &deleting, &stale)?, before);
            // Check the persisted versions and bytes the actual repair will require.
            verify_legacy_pair(
                &backend,
                (&deleting, archived(&deleting), before.0),
                (&stale, archived(&stale), before.1),
            )
            .await?;
            backend.revoke().await;
        }

        let to_old = policy("plaintext-to-old.json", json!([old]), true)?;
        let (store, backend) = offline(&legacy, &legacy_dir, Some(&to_old), Mode::Import).await?;
        import_etcd(&original, &store, &backend, true).await?;
        assert_contents(&store)?;
        backend.revoke().await;
        let (store, backend) =
            offline(&legacy, &legacy_dir, Some(&rotation), Mode::Rewrite).await?;
        assert_eq!(rewrite_etcd(&backend).await?, 4);
        assert_eq!(rewrite_etcd(&backend).await?, 0);
        assert_contents(&store)?;
        backend.revoke().await;
        let (store, backend) =
            offline(&legacy, &legacy_dir, Some(&new_policy), Mode::Export).await?;
        assert_contents(&store)?;
        backend.revoke().await;
        Ok(())
    }

    #[cfg(litek8s_fixture = "etcd")]
    #[tokio::test]
    async fn rewrite_reports_an_oversized_event_pair_without_changing_either_row() -> Result<()> {
        use serde_json::json;

        let prefix = format!("/litek8s-event-size-{}", super::super::uuid());
        let (work, config) = rewrite_fixture(&prefix)?;
        let dir = tempfile::tempdir_in(work)?;
        let policy = dir.path().join("encryption.json");
        std::fs::write(
            &policy,
            serde_json::to_vec(&json!({
                "apiVersion": "apiserver.config.k8s.io/v1",
                "kind": "EncryptionConfiguration",
                "resources": [{
                    "resources": ["events"],
                    "providers": [
                        {"aesgcm": {"keys": [{"name":"new", "secret":"Dw4NDAsKCQgHBgUEAwIBAA=="}]}},
                        {"identity": {}}
                    ]
                }]
            }))?,
        )?;
        let core = ObjectKey::new("", "events", "default", "notice");
        let alternate = events::peer(&core).unwrap();
        let mut object = event_object("same", 1, &["example.dev/hold"]);
        // These Events were created after the import, so their stored values
        // have no archive revision. Each fits etcd's default limit on its own.
        object["metadata"]
            .as_object_mut()
            .unwrap()
            .remove("resourceVersion");
        object["message"] = json!("x".repeat(800 * 1024));
        let peer = events::convert(&alternate.group, object.clone());
        let (store, backend) = offline(&config, dir.path(), None, Mode::Import).await?;
        import_etcd(&Archive::new(9, Vec::new())?, &store, &backend, false).await?;
        for (key, object) in [(&core, object), (&alternate, peer)] {
            let op = put_object(&backend, key, &backend.keys.object(key), &object)?;
            let fence = value(&backend.keys.writer, backend.token.clone());
            assert!(backend.client.txn(vec![fence], vec![op]).await?.succeeded);
        }
        backend.revoke().await;

        let (store, backend) = offline(&config, dir.path(), Some(&policy), Mode::Rewrite).await?;
        let before = pair_revisions(&store, &core, &alternate)?;
        for _ in 0..2 {
            let error = format!("{:#}", rewrite_etcd(&backend).await.unwrap_err());
            assert!(
                error.contains("Event default/notice (core/v1 and events.k8s.io/v1"),
                "{error}"
            );
            assert!(error.contains("protobuf bytes"), "{error}");
            assert!(
                error.contains("request is too large") || error.contains("larger than max"),
                "{error}"
            );
            for (key, revision) in [(&core, before.0), (&alternate, before.1)] {
                let row = backend
                    .client
                    .range(point(&backend.keys.object(key)))
                    .await?;
                let row = row.kvs.first().context("missing Event row")?;
                assert_eq!(row.mod_revision, backend.etcd_rv(revision)?);
                assert_eq!(row.version, 1);
            }
        }
        backend.revoke().await;
        Ok(())
    }

    #[test]
    fn wal_export_and_startup_agree_on_final_record_boundaries() -> Result<()> {
        let key = ObjectKey::new("", "secrets", "default", "test");
        for (delimiter, revision) in [(b"".as_slice(), 1), (b"\n".as_slice(), 2)] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("objects.wal");
            let store = Store::open(Some(dir.path()))?;
            let original = store
                .create(
                    key.clone(),
                    serde_json::json!({
                        "apiVersion": "v1", "kind": "Secret",
                        "metadata": { "name": "test", "namespace": "default", "uid": "uid" }
                    }),
                )
                .unwrap();
            drop(store);
            let mut tail = OpenOptions::new().append(true).open(&path)?;
            tail.write_all(&wal_line(2, &key, None))?;
            tail.write_all(delimiter)?;
            drop(tail);

            let archive = read_local(&path, false)?;
            let restarted = Store::open(Some(dir.path()))?;
            let expected = (revision == 1).then_some(original);
            assert_eq!(archive.revision, revision);
            assert_eq!(restarted.current_rv(), revision);
            assert_eq!(restarted.get(&key), expected);
            assert_eq!(
                archive.objects,
                expected
                    .into_iter()
                    .map(|obj| (key.clone(), obj))
                    .collect::<Vec<_>>()
            );
        }
        Ok(())
    }

    fn event_object(uid: &str, rv: u64, finalizers: &[&str]) -> Value {
        let mut metadata = serde_json::json!({
            "name": "notice",
            "namespace": "default",
            "uid": uid,
            "resourceVersion": rv.to_string(),
        });
        if !finalizers.is_empty() {
            metadata["finalizers"] = serde_json::json!(finalizers);
        }
        serde_json::json!({"apiVersion": "v1", "kind": "Event", "metadata": metadata})
    }

    #[test]
    fn completed_legacy_event_import_repair_requires_original_rows_and_fences_both() -> Result<()> {
        let core_key = ObjectKey::new("", "events", "default", "notice");
        let alternate_key = ObjectKey::new("events.k8s.io", "events", "default", "notice");
        for source_rv in [9, 3] {
            let core = event_object("same", source_rv, &["example.dev/hold"]);
            let alternate = event_object("same", 3, &[]);
            let mut row = wire::KeyValue {
                key: b"core".to_vec(),
                mod_revision: 11,
                version: 1,
                value: serde_json::to_vec(&core)?,
            };
            assert!(legacy_import_record(
                &row,
                &serde_json::from_slice(&row.value)?,
                &core,
                Some(11)
            ));
            assert!(!legacy_import_record(
                &row,
                &serde_json::from_slice(&row.value)?,
                &core,
                Some(10)
            ));
            row.version = 2;
            assert!(!legacy_import_record(
                &row,
                &serde_json::from_slice(&row.value)?,
                &core,
                Some(11)
            ));
            row.version = 1;
            let mut changed = core.clone();
            changed["metadata"]["finalizers"] = serde_json::json!(["example.dev/later"]);
            row.value = serde_json::to_vec(&changed)?;
            assert!(!legacy_import_record(
                &row,
                &serde_json::from_slice(&row.value)?,
                &core,
                Some(11)
            ));

            let archive = Archive::new(9, vec![(core_key.clone(), core.clone()), (alternate_key.clone(), alternate.clone())])?;
            let store = Store::open(None)?;
            store.apply_external(vec![
                (core_key.clone(), Some(core.clone()), 20),
                (alternate_key.clone(), Some(alternate.clone()), 21),
            ]);
            archive.compare(&from_store(&store)?, false)?;
            assert!(!stored_pair_matches(source_rv, 3, 20, 21));

            let (compares, ops) = event_repair_transaction(
                (b"core", &core, 11),
                (b"alternate", &alternate, 12),
                (20, 21),
                0,
                |_, json| Ok(json.to_vec()),
            )?;
            for (compare, key, revision) in [
                (&compares[0], b"core".as_slice(), 11),
                (&compares[1], b"alternate".as_slice(), 12),
            ] {
                assert_eq!(compare.key, key);
                assert!(matches!(compare.value, Some(wire::compare::Value::Modification(rv)) if rv == revision));
            }
            assert_eq!(ops.len(), if source_rv == 3 { 2 } else { 1 });
            let changes = ops.into_iter().map(|operation| {
                let Some(wire::op::Request::Put(put)) = operation.request else { panic!("expected a put") };
                let key = if put.key == b"core" { core_key.clone() } else { alternate_key.clone() };
                Ok((key, Some(serde_json::from_slice(&put.value)?), 22))
            }).collect::<Result<Vec<_>>>()?;
            store.apply_external(changes);
            let (core_rv, alternate_rv) = pair_revisions(&store, &core_key, &alternate_key)?;
            assert!(stored_pair_matches(source_rv, 3, core_rv, alternate_rv));
            assert_eq!(store.get(&core_key).unwrap()["metadata"]["finalizers"], serde_json::json!(["example.dev/hold"]));
            archive.compare(&from_store(&store)?, false)?;
        }
        Ok(())
    }

    #[test]
    fn import_preserves_event_finalizer_authority() -> Result<()> {
        let core = ObjectKey::new("", "events", "default", "notice");
        let between = ObjectKey::new("", "pods", "default", "web");
        let mirror = ObjectKey::new("events.k8s.io", "events", "default", "notice");
        let pod = serde_json::json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": "web", "namespace": "default", "uid": "pod", "resourceVersion": "4"}
        });
        let trailing = ObjectKey::new("z", "widgets", "default", "after");
        let configmap = serde_json::json!({
            "apiVersion": "z/v1", "kind": "Widget",
            "metadata": {"name": "after", "namespace": "default", "uid": "cm", "resourceVersion": "2"}
        });
        for (core_rv, mirror_rv, groups) in [
            (
                9,
                3,
                vec![(0, vec![2]), (1, vec![1]), (2, vec![0]), (3, vec![3])],
            ),
            (
                3,
                9,
                vec![(0, vec![0]), (1, vec![1]), (2, vec![2]), (3, vec![3])],
            ),
            (6, 6, vec![(1, vec![1]), (2, vec![0, 2]), (3, vec![3])]),
        ] {
            let revision = core_rv.max(mirror_rv).max(4);
            let archive = Archive::new(
                revision,
                vec![
                    (
                        core.clone(),
                        event_object("same", core_rv, &["example.dev/keep"]),
                    ),
                    (between.clone(), pod.clone()),
                    (
                        mirror.clone(),
                        event_object(
                            "same",
                            mirror_rv,
                            &["example.dev/keep", "example.dev/stale"],
                        ),
                    ),
                    (trailing.clone(), configmap.clone()),
                ],
            )?;
            assert_eq!(
                event_import_groups(&archive.objects),
                groups,
                "core {core_rv} mirror {mirror_rv}"
            );
            let dir = tempfile::tempdir()?;
            import_wal(&archive, dir.path())?;
            let store = Store::open(Some(dir.path()))?;
            let core_got = resource_version(&store.get(&core).unwrap()).unwrap();
            let mirror_got = resource_version(&store.get(&mirror).unwrap()).unwrap();
            let pod_got = resource_version(&store.get(&between).unwrap()).unwrap();
            let trailing_got = resource_version(&store.get(&trailing).unwrap()).unwrap();
            if core_rv > mirror_rv {
                assert!(core_got > mirror_got, "{core_got} vs {mirror_got}");
            } else if mirror_rv > core_rv {
                assert!(mirror_got > core_got, "{core_got} vs {mirror_got}");
            } else {
                assert_eq!(core_got, mirror_got);
            }
            if core_rv == mirror_rv {
                assert!(
                    pod_got < core_got,
                    "the object between the keys keeps its earlier revision"
                );
            } else {
                assert!(pod_got > core_got.min(mirror_got) && pod_got < core_got.max(mirror_got));
            }
            assert_eq!(
                trailing_got,
                revision + 4,
                "a key after both copies keeps its key-order revision"
            );
            assert_eq!(
                store.get(&core).unwrap()["metadata"]["finalizers"],
                serde_json::json!(["example.dev/keep"])
            );
            assert_eq!(
                store.get(&mirror).unwrap()["metadata"]["finalizers"],
                serde_json::json!(["example.dev/keep", "example.dev/stale"])
            );
        }
        Ok(())
    }

    #[test]
    fn wal_archive_rebases_verified_event_mirrors() -> Result<()> {
        let core = ObjectKey::new("", "events", "default", "notice");
        let alternate = events::peer(&core).unwrap();
        for (source_key, mirror_key) in [(&core, &alternate), (&alternate, &core)] {
            let mut source = events::convert(&source_key.group, event_object("same", 4, &["example.dev/hold"]));
            source["reason"] = serde_json::json!("Source");
            for altered in [false, true] {
                let mut mirror = events::convert(&mirror_key.group, source.clone());
                if altered {
                    // An inherited marker does not turn an independent write into a mirror.
                    mirror["reason"] = serde_json::json!("Independent");
                }
                events::mark_mirror(&mut mirror, 4);
                stamp(&mut mirror, 9)?;
                let mut rows = vec![(source_key.clone(), source.clone()), (mirror_key.clone(), mirror)];
                rows.sort_by(|(a, _), (b, _)| a.cmp(b));
                let archive = Archive::new(9, rows)?;
                let dir = tempfile::tempdir()?;
                import_wal(&archive, dir.path())?;
                let store = Store::open(Some(dir.path()))?;
                let source = store.get(source_key).unwrap();
                let mirror = store.get(mirror_key).unwrap();
                assert_eq!(events::is_mirror(&mirror, &source), !altered);
                let expected = if altered { &mirror } else { &source };
                for group in events::GROUPS {
                    let (items, _) = store.list_events(group, Some("default"));
                    assert_eq!(items, vec![events::convert(group, expected.clone())]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn etcd_import_rebases_mirror_reference_across_fresh_and_resumed_views() -> Result<()> {
        let core = ObjectKey::new("", "events", "default", "notice");
        let alternate = events::peer(&core).unwrap();
        let base = 50;
        for (source_key, mirror_key) in [(&core, &alternate), (&alternate, &core)] {
            let source = events::convert(&source_key.group, event_object("same", 4, &["example.dev/hold"]));
            let mut mirror = events::convert(&mirror_key.group, source.clone());
            events::mark_mirror(&mut mirror, 4);
            stamp(&mut mirror, 9)?;
            for offset in [base, 0] {
                let view_base = base - offset;
                let store = Store::open(None)?;
                // The old import can leave the physical mirror before its source.
                store.apply_external(vec![
                    (mirror_key.clone(), Some(mirror.clone()), 11 + view_base),
                    (source_key.clone(), Some(source.clone()), 12 + view_base),
                ]);
                let pair = ((source_key, &source), (mirror_key, &mirror));
                assert!(!store_pair_matches(&store, pair.0, pair.1, offset)?);

                let (compares, ops) = event_repair_transaction(
                    (b"source", &source, 12),
                    (b"mirror", &mirror, 11),
                    (12 + view_base, 11 + view_base),
                    offset,
                    |_, json| Ok(json.to_vec()),
                )?;
                assert!(matches!(compares[0].value, Some(wire::compare::Value::Modification(12))));
                assert!(matches!(compares[1].value, Some(wire::compare::Value::Modification(11))));
                let [op] = ops.as_slice() else { panic!("expected one mirror rewrite") };
                let Some(wire::op::Request::Put(put)) = &op.request else { panic!("expected mirror put") };
                assert_eq!(put.key, b"mirror");
                let rewritten: Value = serde_json::from_slice(&put.value)?;
                store.apply_external(vec![(mirror_key.clone(), Some(rewritten), 13 + view_base)]);
                assert!(store_pair_matches(&store, pair.0, pair.1, offset)?);

                // Reopening loads each mod_revision with the configured base.
                let mut objects = from_store(&store)?.objects;
                for (_, object) in &mut objects {
                    let actual_rv = resource_version(object).unwrap() + offset;
                    stamp(object, actual_rv)?;
                }
                let reopened = Store::open(None)?;
                reopened.restore(objects, 13 + base);
                assert!(store_pair_matches(&reopened, pair.0, pair.1, 0)?);
                for group in events::GROUPS {
                    let (items, _) = reopened.list_events(group, Some("default"));
                    assert_eq!(resource_version(&items[0]), Some(12 + base));
                    assert_eq!(items[0]["metadata"]["finalizers"], serde_json::json!(["example.dev/hold"]));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn non_events_keep_key_order_without_pairing() {
        let objects: Vec<_> = (0..5)
            .map(|index| {
                (
                    ObjectKey::new("", "configmaps", "default", &format!("cm{index}")),
                    serde_json::json!({"metadata": {"name": format!("cm{index}"), "uid": "u", "resourceVersion": "1"}}),
                )
            })
            .collect();
        let groups = event_import_groups(&objects);
        assert_eq!(
            groups,
            (0..5).map(|index| (index, vec![index])).collect::<Vec<_>>()
        );
    }

    #[test]
    fn stored_event_order_must_match_the_archive_including_ties() {
        assert!(stored_pair_matches(5, 5, 10, 10));
        assert!(
            !stored_pair_matches(5, 5, 10, 11),
            "a tie cannot become a newer copy"
        );
        assert!(stored_pair_matches(3, 9, 4, 8));
        assert!(
            !stored_pair_matches(9, 3, 4, 8),
            "the older archive copy must not be stored later"
        );
        assert!(stored_pair_matches(9, 3, 8, 4));
    }
}
