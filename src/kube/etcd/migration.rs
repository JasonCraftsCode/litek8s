//! Offline migration archives. Only resourceVersions are rewritten. The
//! local CA, API credentials, service-account keys and join identity live
//! separately from object persistence.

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
use crate::kube::encryption::Encryption;
use crate::kube::store::{
    ObjectKey, Store, parse_wal_line, read_complete_wal_line, resource_version, wal_line,
};

use super::{
    Backend, OpenMode, modification, object_range, point, put, stamp, value, version, wire,
};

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
                    OpenMode::Import,
                )
                .await?;
                let result = import_etcd(&archive, &store, &backend).await;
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
                    OpenMode::Offline,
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
                    OpenMode::Offline,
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

fn import_wal(archive: &Archive, dir: &Path) -> Result<()> {
    ensure!(
        !super::super::ha::is_member(dir) && !dir.join(super::MARKER).exists(),
        "choose a new data directory for the WAL"
    );
    std::fs::create_dir_all(dir)?;
    let path = dir.join("objects.wal");
    write_new(&path, |out| {
        for (index, (key, object)) in archive.objects.iter().enumerate() {
            let rv = archive
                .revision
                .checked_add(index as u64 + 1)
                .context("resourceVersion overflow importing WAL")?;
            let mut object = object.clone();
            stamp(&mut object, rv)?;
            let bytes = serde_json::to_vec(&object)?;
            out.write_all(&wal_line(rv, key, Some(&bytes)))?;
            out.write_all(b"\n")?;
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
    policy: Option<&Path>,
    mode: OpenMode,
) -> Result<(Arc<Store>, Arc<Backend>)> {
    config.validate(Some(dir), super::super::ha::is_member(dir))?;
    super::validate_data_dir(Some(dir), config)?;
    let encryption = policy.map(Encryption::load).transpose()?;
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
    for (key, object) in &archive.objects {
        if store.get(key).is_some() {
            continue;
        }
        let path = keys.object(key);
        let bytes = backend.object_value(key, &path, &serde_json::to_vec(object)?)?;
        let response = backend
            .client
            .txn(vec![fence(), version(&path, 0)], vec![put(&path, bytes, 0)])
            .await?;
        backend.revision(response.header)?;
        ensure!(response.succeeded, "etcd import write conflicted");
    }
    if backend.encryption.is_some() {
        // A resumed import may already contain values written with another
        // allowed reader. Finalize only after applying the current writers.
        rewrite_etcd(backend).await?;
    } else {
        backend.barrier(None).await?;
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

async fn rewrite_etcd(backend: &Backend) -> Result<usize> {
    rewrite_etcd_with(backend, async |_| Ok(())).await
}

async fn rewrite_etcd_with(
    backend: &Backend,
    mut after_replacement: impl AsyncFnMut(usize) -> Result<()>,
) -> Result<usize> {
    // Opening the backend verified the entire live snapshot before the
    // first rewrite. Page a pinned revision and compare each source revision
    // plus the same writer token before replacing a value.
    let revision = backend.writer_revision().await?;
    let mut request = object_range(backend.keys.objects.clone(), revision);
    let mut rewritten = 0;
    loop {
        let (page, more) = backend.object_page(&mut request).await?;
        for kv in page {
            let key = backend.keys.object_key(&kv.key)?;
            let (json, current) =
                Encryption::open_etcd(backend.encryption.as_ref(), &key, &kv.key, &kv.value)?;
            if current {
                continue;
            }
            let bytes = backend.object_value(&key, &kv.key, &json)?;
            let result = backend
                .client
                .txn(
                    vec![
                        value(&backend.keys.writer, backend.token.clone()),
                        modification(&kv.key, kv.mod_revision),
                    ],
                    vec![put(&kv.key, bytes, 0)],
                )
                .await?;
            backend.revision(result.header)?;
            ensure!(
                result.succeeded,
                "etcd rewrite lost its writer lease or the object changed; rerun the rewrite"
            );
            rewritten += 1;
            after_replacement(rewritten).await?;
        }
        if !more {
            break;
        }
    }
    backend.barrier(None).await?;
    Ok(rewritten)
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

    #[tokio::test]
    #[ignore = "requires the disposable mTLS etcd from bench/etcd-encryption-e2e.sh"]
    async fn rewrite_is_fenced_after_first_replacement() -> Result<()> {
        let work = PathBuf::from(
            std::env::var_os("LITEK8S_REWRITE_FIXTURE_DIR")
                .context("run bench/etcd-encryption-e2e.sh to provision the disposable prefix")?,
        );
        let port: u16 = std::env::var("LITEK8S_REWRITE_FIXTURE_PORT")?.parse()?;
        let config = ServerIntegrations {
            storage_backend: StorageBackend::Etcd,
            etcd_endpoints: vec![format!("https://127.0.0.1:{port}")],
            etcd_prefix: Some("/litek8s-spec12-14c-import".into()),
            etcd_ca_file: Some(work.join("ca.crt")),
            etcd_cert_file: Some(work.join("client.crt")),
            etcd_key_file: Some(work.join("client.key")),
            ..Default::default()
        };
        let (_store, backend) = offline(
            &config,
            &work.join("import-identity"),
            Some(&work.join("rotate.yaml")),
            OpenMode::Offline,
        )
        .await?;
        let lease = backend.lease.load(std::sync::atomic::Ordering::Acquire);
        let result = rewrite_etcd_with(&backend, async |rewritten| {
            assert_eq!(
                rewritten, 1,
                "a replacement committed after lease revocation"
            );
            // Revoke in etcd without changing the backend's local lease state.
            // The next replacement must fail its transaction's writer compare.
            let _: wire::Empty = backend
                .client
                .rpc(
                    "/etcdserverpb.Lease/LeaseRevoke",
                    wire::LeaseId { id: lease },
                )
                .await?;
            Ok(())
        })
        .await;
        backend.revoke().await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "etcd rewrite lost its writer lease or the object changed; rerun the rewrite"
        );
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
}
