//! Offline migration archives. Only resourceVersions are rewritten. The
//! local CA, API credentials, service-account keys and join identity live
//! separately from object persistence.
//!
//! Archive version 1 is unchanged: keys stay sorted and the digest covers
//! that order. Import does not follow key order for a same-UID Event pair.
//! The copy with the greater source resourceVersion is imported later, and
//! equal source revisions stay equal, so finalizer authority is not reversed.
//! A non-event keeps the revision it would get from key order.
//!
//! An interrupted etcd import can commit one copy of an equal-revision pair
//! before the process stops. Resume writes the other copy alone, so that
//! copy becomes newer. WAL import is a single write into a new directory and
//! does not split the pair.

use std::collections::BTreeMap;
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

/// Import groups. Each group shares one resourceVersion and later groups
/// receive later revisions. Same-UID Event copies are grouped so the
/// authoritative copy stays newer; every other object stays in key order.
fn event_import_groups(objects: &[(ObjectKey, Value)]) -> Vec<Vec<usize>> {
    let n = objects.len();
    let mut peer = vec![None; n];
    for i in 0..n {
        if peer[i].is_some() {
            continue;
        }
        for j in (i + 1)..n {
            if same_event_pair(&objects[i], &objects[j]) {
                peer[i] = Some(j);
                peer[j] = Some(i);
                break;
            }
        }
    }
    let mut emitted = vec![false; n];
    let mut deferred = vec![None; n];
    let mut groups = Vec::new();
    for i in 0..n {
        if !emitted[i] {
            if let Some(j) = peer[i].filter(|&j| j > i && !emitted[j]) {
                let left = resource_version(&objects[i].1).unwrap_or(0);
                let right = resource_version(&objects[j].1).unwrap_or(0);
                match left.cmp(&right) {
                    std::cmp::Ordering::Equal => {
                        groups.push(vec![i, j]);
                        emitted[i] = true;
                        emitted[j] = true;
                    }
                    std::cmp::Ordering::Greater => {
                        // Key order would make the older copy newer. Write it
                        // in this slot and the authoritative copy in its slot.
                        groups.push(vec![j]);
                        emitted[j] = true;
                        deferred[j] = Some(i);
                        emitted[i] = true;
                    }
                    std::cmp::Ordering::Less => {
                        groups.push(vec![i]);
                        emitted[i] = true;
                    }
                }
            } else {
                groups.push(vec![i]);
                emitted[i] = true;
            }
        }
        if let Some(extra) = deferred[i].take() {
            groups.push(vec![extra]);
        }
    }
    groups
}

fn same_event_pair(left: &(ObjectKey, Value), right: &(ObjectKey, Value)) -> bool {
    let event = |key: &ObjectKey| key.resource == "events" && (key.group.is_empty() || key.group == "events.k8s.io");
    event(&left.0)
        && event(&right.0)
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
        for (index, group) in event_import_groups(&archive.objects).iter().enumerate() {
            let rv = archive
                .revision
                .checked_add(index as u64 + 1)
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
    for group in event_import_groups(&archive.objects) {
        let pending: Vec<usize> = group.into_iter().filter(|index| store.get(&archive.objects[*index].0).is_none()).collect();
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
        for (core_rv, mirror_rv, groups) in [
            (9, 3, vec![vec![2], vec![1], vec![0]]),
            (3, 9, vec![vec![0], vec![1], vec![2]]),
            (6, 6, vec![vec![0, 2], vec![1]]),
        ] {
            let revision = core_rv.max(mirror_rv).max(4);
            let archive = Archive::new(revision, vec![
                (core.clone(), event_object("same", core_rv, &["example.dev/keep"])),
                (between.clone(), pod.clone()),
                (mirror.clone(), event_object("same", mirror_rv, &["example.dev/keep", "example.dev/stale"])),
            ])?;
            assert_eq!(event_import_groups(&archive.objects), groups, "core {core_rv} mirror {mirror_rv}");
            let dir = tempfile::tempdir()?;
            import_wal(&archive, dir.path())?;
            let store = Store::open(Some(dir.path()))?;
            let core_got = resource_version(&store.get(&core).unwrap()).unwrap();
            let mirror_got = resource_version(&store.get(&mirror).unwrap()).unwrap();
            let pod_got = resource_version(&store.get(&between).unwrap()).unwrap();
            if core_rv > mirror_rv {
                assert!(core_got > mirror_got, "{core_got} vs {mirror_got}");
            } else if mirror_rv > core_rv {
                assert!(mirror_got > core_got, "{core_got} vs {mirror_got}");
            } else {
                assert_eq!(core_got, mirror_got);
            }
            if core_rv == mirror_rv {
                assert!(pod_got > core_got);
            } else {
                assert!(pod_got > core_got.min(mirror_got) && pod_got < core_got.max(mirror_got));
            }
            assert_eq!(store.get(&core).unwrap()["metadata"]["finalizers"], serde_json::json!(["example.dev/keep"]));
            assert_eq!(
                store.get(&mirror).unwrap()["metadata"]["finalizers"],
                serde_json::json!(["example.dev/keep", "example.dev/stale"])
            );
        }
        Ok(())
    }
}
