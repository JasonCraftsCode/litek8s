//! Offline migration archives. Only resourceVersions are rewritten. The
//! local CA, API credentials, service-account keys and join identity live
//! separately from object persistence.
//!
//! Archive version 1 is unchanged: keys stay sorted and the digest covers
//! that order. Import does not follow key order for a same-UID Event pair.
//! The copy with the greater source resourceVersion is imported later, and
//! equal source revisions stay equal, so finalizer authority is not reversed.
//! A non-event keeps the revision its key-order index would assign. Pairing
//! Events does not scan the rest of the archive.
//!
//! An older importer wrote every key alone, in key order, and may have
//! stopped between the two copies. Resume repairs a pair whose stored
//! revision order disagrees with the archive, including a tie, and refuses
//! to clear the import marker until that order holds. WAL import is one
//! write into a new directory and does not split the pair.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::integrations::{ServerIntegrations, StorageBackend};
use crate::kube::store::{
    ObjectKey, Store, parse_wal_line, read_complete_wal_line, resource_version, wal_line,
};

use super::{Backend, modification, point, put, stamp, value, version, wire};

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
    /// Import an archive into an empty, fenced etcd prefix.
    ImportEtcd {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        data_dir: PathBuf,
        #[command(flatten)]
        etcd: ServerIntegrations,
    },
    /// Export a stopped API server's fenced etcd prefix.
    ExportEtcd {
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        data_dir: PathBuf,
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
                data_dir,
                mut etcd,
            } => {
                let archive = Archive::read(&input)?;
                etcd.storage_backend = StorageBackend::Etcd;
                let (store, backend) = offline(&etcd, &data_dir, true).await?;
                let result = import_etcd(&archive, &store, &backend).await;
                backend.revoke().await;
                result?;
                println!("verified {} objects in etcd", archive.objects.len());
            }
            Self::ExportEtcd {
                output,
                data_dir,
                mut etcd,
            } => {
                etcd.storage_backend = StorageBackend::Etcd;
                let (store, backend) = offline(&etcd, &data_dir, false).await?;
                let archive = from_store(&store);
                backend.revoke().await;
                let archive = archive?;
                archive.export(&output)?;
                println!("exported {} objects", archive.objects.len());
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Archive {
    version: u8,
    revision: u64,
    digest: String,
    objects: Vec<(ObjectKey, Value)>,
}

impl Archive {
    fn new(revision: u64, objects: Vec<(ObjectKey, Value)>) -> Result<Self> {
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

    fn verify(&self) -> Result<()> {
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

    fn read(path: &Path) -> Result<Self> {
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
            .map(|(key, object)| (key, normalized(object)))
            .collect();
        for (key, object) in &other.objects {
            ensure!(
                source.get(key) == Some(&normalized(object)),
                "restored object differs from source at {key:?}"
            );
        }
        Ok(())
    }
}

fn normalized(object: &Value) -> Value {
    let mut object = object.clone();
    object["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("resourceVersion");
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
    write_new(&path, |out| {
        for (anchor, group) in &event_import_groups(&archive.objects) {
            let rv = archive
                .revision
                .checked_add(*anchor as u64 + 1)
                .context("resourceVersion overflow importing WAL")?;
            for &object_index in group {
                let (key, object) = &archive.objects[object_index];
                let mut object = object.clone();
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
    archive.compare(&read_local(&path, false)?, false)
}

async fn offline(
    config: &ServerIntegrations,
    dir: &Path,
    import: bool,
) -> Result<(Arc<Store>, Arc<Backend>)> {
    config.validate(Some(dir), super::super::ha::is_member(dir))?;
    super::validate_data_dir(Some(dir), config)?;
    let store = Arc::new(Store::open(None)?);
    let backend = Backend::open_inner(config, &store, dir, import).await?;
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

async fn import_etcd(archive: &Archive, store: &Store, backend: &Backend) -> Result<()> {
    let keys = &backend.keys;
    let fence = || value(&keys.writer, backend.token.clone());
    let snapshot = from_store(store)?;
    let progress = backend.client.range(point(&keys.importing)).await?;
    backend.revision(progress.header)?;
    if let Some(marker) = progress.kvs.first() {
        ensure!(
            marker.value == archive.digest.as_bytes(),
            "the incomplete etcd import is for a different archive"
        );
        archive.compare(&snapshot, true)?;
    } else {
        ensure!(
            snapshot.objects.is_empty() && backend.revision_base == 0,
            "etcd prefix must be empty before importing"
        );
        let started = backend
            .client
            .txn(
                vec![
                    fence(),
                    version(&keys.importing, 0),
                    version(&keys.revision_base, 0),
                ],
                vec![
                    put(&keys.importing, archive.digest.as_bytes().to_vec(), 0),
                    put(
                        &keys.revision_base,
                        archive.revision.to_string().into_bytes(),
                        0,
                    ),
                ],
            )
            .await?;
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
        let mut compares = vec![fence()];
        let mut ops = Vec::with_capacity(pending.len());
        for index in pending {
            let (object_key, object) = &archive.objects[index];
            let key = keys.object(object_key);
            compares.push(version(&key, 0));
            ops.push(put(&key, serde_json::to_vec(object)?, 0));
        }
        let response = backend.client.txn(compares, ops).await?;
        backend.revision(response.header)?;
        ensure!(response.succeeded, "etcd import write conflicted");
    }
    backend.barrier(None).await?;
    let mut rewrote_event_pair = false;
    for (left, right) in event_pair_indexes(&archive.objects) {
        let (left_key, left_object) = &archive.objects[left];
        let (right_key, right_object) = &archive.objects[right];
        let source_left = resource_version(left_object).unwrap_or(0);
        let source_right = resource_version(right_object).unwrap_or(0);
        let stored_left = store.resource_version_of(left_key);
        let stored_right = store.resource_version_of(right_key);
        let matched = match (stored_left, stored_right) {
            (Some(stored_left), Some(stored_right)) => {
                stored_pair_matches(source_left, source_right, stored_left, stored_right)
            }
            _ => false,
        };
        if !matched {
            rewrite_event_pair(
                backend,
                left_key,
                left_object,
                right_key,
                right_object,
                source_left == source_right,
            )
            .await?;
            rewrote_event_pair = true;
        }
    }
    if rewrote_event_pair {
        backend.barrier(None).await?;
    }
    for (left, right) in event_pair_indexes(&archive.objects) {
        let (left_key, left_object) = &archive.objects[left];
        let (right_key, right_object) = &archive.objects[right];
        let source_left = resource_version(left_object).unwrap_or(0);
        let source_right = resource_version(right_object).unwrap_or(0);
        let stored_left = store.resource_version_of(left_key);
        let stored_right = store.resource_version_of(right_key);
        ensure!(
            matches!((stored_left, stored_right), (Some(a), Some(b)) if stored_pair_matches(source_left, source_right, a, b)),
            "event pair revision order does not match the archive at {left_key:?} and {right_key:?}; the import marker was kept"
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

async fn rewrite_event_pair(
    backend: &Backend,
    left_key: &ObjectKey,
    left_object: &Value,
    right_key: &ObjectKey,
    right_object: &Value,
    equal: bool,
) -> Result<()> {
    let keys = &backend.keys;
    let fence = || value(&keys.writer, backend.token.clone());
    let left = keys.object(left_key);
    let right = keys.object(right_key);
    let (first_key, first_object, second_key, second_object) = if equal
        || resource_version(left_object).unwrap_or(0) <= resource_version(right_object).unwrap_or(0)
    {
        (&left, left_object, &right, right_object)
    } else {
        (&right, right_object, &left, left_object)
    };
    // etcd rejects modifying the same key twice in one transaction, so update
    // each key directly with Put. One transaction gives an equal pair the same
    // mod_revision; two sequential transactions order an unequal pair without
    // leaving either copy absent mid-repair.
    if equal {
        let response = backend
            .client
            .txn(
                vec![fence()],
                vec![
                    put(left.as_slice(), serde_json::to_vec(left_object)?, 0),
                    put(right.as_slice(), serde_json::to_vec(right_object)?, 0),
                ],
            )
            .await?;
        backend.revision(response.header)?;
        ensure!(
            response.succeeded,
            "etcd import could not rewrite an equal-revision event pair"
        );
        return Ok(());
    }
    let first = backend
        .client
        .txn(
            vec![fence()],
            vec![put(first_key, serde_json::to_vec(first_object)?, 0)],
        )
        .await?;
    backend.revision(first.header)?;
    ensure!(
        first.succeeded,
        "etcd import could not rewrite the older event copy"
    );
    let second = backend
        .client
        .txn(
            vec![fence()],
            vec![put(second_key, serde_json::to_vec(second_object)?, 0)],
        )
        .await?;
    backend.revision(second.header)?;
    ensure!(
        second.succeeded,
        "etcd import could not rewrite the newer event copy"
    );
    Ok(())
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
