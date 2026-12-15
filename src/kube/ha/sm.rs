//! The replicated state machine: the object store, fed by the Raft log.
//!
//! Applying an entry applies its [`Mutation`](crate::kube::store::Mutation)
//! to the in-memory [`Store`] (preconditions are checked there, so every
//! server reaches the same result and the same resourceVersion). Proposals
//! carry a (session, seq) id; outcomes are remembered until the proposer
//! acknowledges them, so a proposal retried after a lost answer (the leader
//! died after committing) is applied once.
//!
//! Snapshots replace the single-server store's WAL compaction: a file with a
//! header line (Raft metadata, resourceVersion, sessions, object count)
//! followed by one WAL record per object, in `snapshots/snap-<index>-<term>.snap`.
//! The state machine itself is not persisted: on start it loads the newest
//! snapshot and Raft replays the log after it.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, ensure};
use openraft::storage::{RaftSnapshotBuilder, RaftStateMachine, Snapshot, SnapshotMeta};
use openraft::{ErrorSubject, ErrorVerb, LogId, StorageError, StorageIOError, StoredMembership};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::log::SnapshotNotifier;
use super::types::{Applied, Command, EVENT_GUARD_GENERATION, Entry, EntryPayload, ServerNode, TypeConfig, event_guard_generation};
use crate::kube::encryption::Encryption;
use crate::kube::store::{self, ObjectKey, Store, StoreError};

type NodeId = u64;

/// Forget a session nobody proposed from for this many entries (a
/// restarted server's old session).
const SESSION_TTL: u64 = 1_000_000;

const WRITE_STAGE: &str = "snap-write-";
const RECEIVE_STAGE: &str = "snap-receive-";
const STAGE_SUFFIX: &str = ".tmp";
const STAGE_RANDOM_LEN: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
enum Outcome {
    Ok { key: ObjectKey, rv: u64 },
    Err(StoreError),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
struct Session {
    last_index: u64,
    done: BTreeMap<u64, Outcome>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Sessions(BTreeMap<u64, Session>);

#[derive(Serialize, Deserialize)]
struct Header {
    meta: SnapshotMeta<NodeId, ServerNode>,
    rv: u64,
    sessions: Sessions,
    // Keep the Piece 14a wire field. This tracks Event guards independently
    // of the Scale generations in membership and the retained log.
    #[serde(default)]
    guard_generation: Option<u32>,
    // Snapshots written before object counts were added omit this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    objects: Option<usize>,
}

impl Header {
    fn required_guard_generation(&self) -> u32 {
        // A snapshot from before this field was added can have compacted
        // guarded entries. Without the log we cannot prove otherwise.
        self.guard_generation.unwrap_or(if self.meta.last_log_id.is_some() {
            EVENT_GUARD_GENERATION
        } else {
            0
        })
    }
}

struct RestoredSnapshot {
    header: Header,
    objects: Vec<(ObjectKey, Value)>,
}

fn snap_err(verb: ErrorVerb, e: impl std::error::Error + 'static) -> StorageError<NodeId> {
    StorageIOError::new(ErrorSubject::Snapshot(None), verb, &e).into()
}

pub struct StateMachine {
    store: Arc<Store>,
    dir: PathBuf,
    applied: Option<LogId<NodeId>>,
    membership: StoredMembership<NodeId, ServerNode>,
    sessions: Sessions,
    guard_generation: Arc<AtomicU32>,
    encryption: Option<Arc<Encryption>>,
    snapshot_notifier: Option<SnapshotNotifier>,
}

fn snapshot_name(meta: &SnapshotMeta<NodeId, ServerNode>) -> String {
    let (term, index) = meta.last_log_id.map(|l| (l.leader_id.term, l.index)).unwrap_or_default();
    format!("snap-{index:020}-{term:010}.snap")
}

/// The newest snapshot file in `dir`.
fn newest_snapshot(dir: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut newest = None;
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with("snap-") && name.ends_with(".snap"))
            && newest.as_ref().is_none_or(|previous| name > *previous)
        {
            newest = Some(name);
        }
    }
    Ok(newest.map(|name| dir.join(name)))
}

fn read_header(reader: &mut impl BufRead) -> std::io::Result<Header> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(std::io::Error::other("incomplete Raft snapshot header"));
    }
    serde_json::from_str(&line).map_err(std::io::Error::other)
}

fn read_snapshot(
    file: &mut File,
    encryption: Option<&Encryption>,
    mut record: impl FnMut(ObjectKey, u64, Value),
) -> anyhow::Result<Header> {
    file.rewind()?;
    let mut reader = BufReader::new(file);
    let header = read_header(&mut reader)?;
    let mut line = Vec::new();
    let mut count = 0;
    for i in 2.. {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        ensure!(line.ends_with(b"\n"), "incomplete Raft snapshot at line {i}");
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let (key, rv, obj) = store::decode_wal_line(&line, encryption).with_context(|| format!("read Raft snapshot at line {i}"))?;
        record(key, rv, obj.context("unexpected tombstone in Raft snapshot")?);
        count += 1;
    }
    ensure!(
        header.objects.is_none_or(|expected| expected == count),
        "Raft snapshot object count does not match its header"
    );
    Ok(header)
}

/// Read publication metadata without reloading the snapshot into memory.
/// A restored seed has no log index until the bootstrap barrier commits.
pub(super) fn snapshot_stamp(dir: &Path) -> anyhow::Result<Option<(String, Option<u64>, bool)>> {
    let Some(path) = newest_snapshot(dir)? else { return Ok(None) };
    let header = read_header(&mut BufReader::new(File::open(path)?))?;
    Ok(Some((header.meta.snapshot_id, header.meta.last_log_id.map(|id| id.index), header.objects.is_some())))
}

/// Export only applied state. A seed is not a committed snapshot. The
/// recovery set records its actual index, never the head of the local log.
pub(in crate::kube) fn recovery_snapshot(
    dir: &Path,
    encryption: Option<&Encryption>,
) -> anyhow::Result<(PathBuf, u64, crate::kube::etcd::migration::Archive)> {
    let path = newest_snapshot(dir)?.context("no committed Raft snapshot")?;
    let mut objects = Vec::new();
    let header = read_snapshot(&mut File::open(&path)?, encryption, |key, _, object| objects.push((key, object)))?;
    ensure!(header.objects.is_some(), "recovery requires a counted Raft snapshot");
    ensure!(path.ends_with(snapshot_name(&header.meta)), "Raft snapshot filename does not match its metadata");
    let index = header.meta.last_log_id.context("cannot export an uncommitted Raft seed")?.index;
    objects.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok((path, index, crate::kube::etcd::migration::Archive::new(header.rv, objects)?))
}

/// Check a transferred snapshot before openraft can truncate or purge its log.
pub(super) fn validate_snapshot(
    file: &mut File,
    meta: &SnapshotMeta<NodeId, ServerNode>,
    encryption: Option<&Encryption>,
) -> anyhow::Result<()> {
    let header = read_snapshot(file, encryption, |_, _, _| {})?;
    ensure!(header.meta == *meta, "Raft snapshot header does not match transfer metadata");
    file.rewind()?;
    Ok(())
}

fn staging_file(dir: &Path, prefix: &str) -> std::io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix(prefix)
        .suffix(STAGE_SUFFIX)
        .rand_bytes(STAGE_RANDOM_LEN)
        .tempfile_in(dir)
}

fn is_staging_name(name: &str) -> bool {
    let random_name = |part: &str| part.len() == STAGE_RANDOM_LEN && part.bytes().all(|b| b.is_ascii_alphanumeric());
    [WRITE_STAGE, RECEIVE_STAGE].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(STAGE_SUFFIX))
            .is_some_and(random_name)
    }) || name.strip_prefix(".tmp").is_some_and(random_name)
        || name
            .strip_prefix("incoming-")
            .and_then(|rest| rest.strip_suffix(".snap"))
            .is_some_and(|id| (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
        || name
            .strip_prefix("snap-")
            .and_then(|rest| rest.strip_suffix(".snap.tmp"))
            .and_then(|ids| ids.split_once('-'))
            .is_some_and(|(index, term)| {
                index.len() == 20
                    && (10..=20).contains(&term.len())
                    && index.bytes().chain(term.bytes()).all(|b| b.is_ascii_digit())
            })
}

/// Run after validating durable startup state, before snapshot workers can
/// create another staging file. This directory belongs to one server.
pub(super) fn clean_abandoned_staging(dir: &Path) -> std::io::Result<()> {
    let mut removed = false;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(is_staging_name) && entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
            removed = true;
        }
    }
    if removed {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Write a snapshot file atomically and drop older ones.
fn write_snapshot(dir: &Path, header: &Header, records: impl Iterator<Item = anyhow::Result<Vec<u8>>>) -> anyhow::Result<File> {
    std::fs::create_dir_all(dir)?;
    let name = snapshot_name(&header.meta);
    let tmp = staging_file(dir, WRITE_STAGE)?;
    {
        let mut out = BufWriter::new(tmp.as_file());
        serde_json::to_writer(&mut out, header)?;
        out.write_all(b"\n")?;
        for record in records {
            out.write_all(&record?)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
        out.get_ref().sync_all()?;
    }
    let mut file = tmp.persist(dir.join(&name))?;
    File::open(dir)?.sync_all()?;
    prune(dir, &name);
    file.rewind()?;
    Ok(file)
}

/// Remove snapshots older than `keep`. An open
/// file being sent to a follower stays readable after unlink.
fn prune(dir: &Path, keep: &str) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let old_snap = n.starts_with("snap-") && n.ends_with(".snap") && n.as_str() < keep;
            if old_snap {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

impl StateMachine {
    /// Open the state machine kept in `dir`, loading the newest snapshot into `store`.
    pub fn open(dir: &Path, store: Arc<Store>) -> anyhow::Result<Self> {
        Self::open_with_encryption(dir, store, None)
    }

    pub(super) fn open_with_encryption(dir: &Path, store: Arc<Store>, encryption: Option<Arc<Encryption>>) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let mut sm = Self {
            store,
            dir: dir.to_path_buf(),
            applied: None,
            membership: StoredMembership::default(),
            sessions: Sessions::default(),
            guard_generation: Arc::default(),
            encryption,
            snapshot_notifier: None,
        };
        if let Some(path) = newest_snapshot(dir)? {
            let mut objects = Vec::new();
            let header = read_snapshot(&mut File::open(&path)?, sm.encryption.as_deref(), |key, _, obj| {
                objects.push((key, obj))
            })
            .with_context(|| format!("open {}", path.display()))?;
            ensure!(path.ends_with(snapshot_name(&header.meta)), "Raft snapshot filename does not match its metadata");
            sm.restore_snapshot(RestoredSnapshot { header, objects });
        }
        Ok(sm)
    }

    pub(super) fn guard_generation(&self) -> Arc<AtomicU32> {
        self.guard_generation.clone()
    }

    /// Seed a fresh state machine (a single server becoming the first
    /// member of a cluster): the store's current objects become the
    /// unindexed snapshot in the dir, so they survive restarts.
    pub(in crate::kube) fn seed(
        dir: &Path,
        store: &Store,
        membership: StoredMembership<NodeId, ServerNode>,
        encryption: Option<&Encryption>,
    ) -> anyhow::Result<()> {
        let (objects, rv) = store.export();
        let header = Header {
            meta: SnapshotMeta { last_log_id: None, last_membership: membership, snapshot_id: "seed".into() },
            rv,
            sessions: Sessions::default(),
            guard_generation: Some(0),
            objects: Some(objects.len()),
        };
        write_snapshot(
            dir,
            &header,
            objects
                .iter()
                .map(|(key, rv, json)| store::encode_wal_line(*rv, key, Some(json), encryption)),
        )?;
        Ok(())
    }

    pub(super) fn snapshot_log_id(&self) -> Option<LogId<NodeId>> {
        self.applied
    }

    pub(super) fn set_snapshot_notifier(&mut self, notifier: SnapshotNotifier) {
        self.snapshot_notifier = Some(notifier);
    }

    fn restore_snapshot(&mut self, snapshot: RestoredSnapshot) {
        self.store.restore(snapshot.objects, snapshot.header.rv);
        self.applied = snapshot.header.meta.last_log_id;
        self.guard_generation.store(snapshot.header.required_guard_generation(), Ordering::Release);
        self.membership = snapshot.header.meta.last_membership;
        self.sessions = snapshot.header.sessions;
    }

    fn apply_command(&mut self, index: u64, term: u64, cmd: Command) -> Result<Value, StoreError> {
        // A rejected command still requires compatible replay until the
        // log is compacted, and the Event history floor survives compaction.
        self.guard_generation.fetch_max(event_guard_generation(&cmd.mutation), Ordering::Release);
        let session = self.sessions.0.entry(cmd.session).or_default();
        session.last_index = index;
        // Answered and acknowledged: the proposer stopped waiting long ago.
        session.done = session.done.split_off(&cmd.acked);
        let cached = session.done.get(&cmd.seq).cloned();
        let result = match cached {
            Some(Outcome::Ok { key, rv }) => self
                .store
                .lookup_version(&key, rv)
                .ok_or_else(|| StoreError::Unavailable("applied, but the result is no longer available".into())),
            Some(Outcome::Err(e)) => Err(e),
            None => {
                // A decision captured in one term must not apply after this
                // process commits it in a later term. The check is on the
                // log entry, so every member reaches the same conflict.
                let result = if cmd.mutation.term.is_some_and(|expected| expected != term) {
                    Err(StoreError::Conflict)
                } else {
                    self.store.apply(&cmd.mutation)
                };
                let outcome = match &result {
                    Ok(obj) => Outcome::Ok { key: cmd.mutation.key.clone(), rv: store::resource_version(obj).unwrap_or(0) },
                    Err(e) => Outcome::Err(e.clone()),
                };
                if let Some(session) = self.sessions.0.get_mut(&cmd.session) {
                    session.done.insert(cmd.seq, outcome);
                }
                result
            }
        };
        if index % 4096 == 0 {
            self.sessions.0.retain(|_, s| s.last_index + SESSION_TTL > index);
        }
        result
    }
}

pub struct Builder {
    dir: PathBuf,
    header: Header,
    objects: Vec<(ObjectKey, u64, Arc<[u8]>)>,
    encryption: Option<Arc<Encryption>>,
    snapshot_notifier: Option<SnapshotNotifier>,
}

impl RaftSnapshotBuilder<TypeConfig> for Builder {
    async fn build_snapshot(&mut self) -> Result<Snapshot<TypeConfig>, StorageError<NodeId>> {
        let dir = self.dir.clone();
        let header = Header {
            meta: self.header.meta.clone(),
            rv: self.header.rv,
            sessions: std::mem::take(&mut self.header.sessions),
            guard_generation: self.header.guard_generation,
            objects: self.header.objects,
        };
        let objects = std::mem::take(&mut self.objects);
        let meta = header.meta.clone();
        let encryption = self.encryption.clone();
        let file = tokio::task::spawn_blocking(move || {
            write_snapshot(
                &dir,
                &header,
                objects
                    .iter()
                    .map(|(key, rv, json)| store::encode_wal_line(*rv, key, Some(json), encryption.as_deref())),
            )
        })
        .await
        .map_err(|e| snap_err(ErrorVerb::Write, std::io::Error::other(e.to_string())))?
        .map_err(|e| snap_err(ErrorVerb::Write, std::io::Error::other(format!("{e:#}"))))?;
        if let (Some(notifier), Some(id)) = (&self.snapshot_notifier, meta.last_log_id) {
            notifier.saved(id.index);
        }
        Ok(Snapshot {
            meta,
            snapshot: Box::new(tokio::fs::File::from_std(file)),
        })
    }
}

impl RaftStateMachine<TypeConfig> for StateMachine {
    type SnapshotBuilder = Builder;

    async fn applied_state(&mut self) -> Result<(Option<LogId<NodeId>>, StoredMembership<NodeId, ServerNode>), StorageError<NodeId>> {
        Ok((self.applied, self.membership.clone()))
    }

    async fn apply<I>(&mut self, entries: I) -> Result<Vec<Applied>, StorageError<NodeId>>
    where
        I: IntoIterator<Item = Entry> + Send,
        I::IntoIter: Send,
    {
        let mut out = Vec::new();
        for entry in entries {
            self.applied = Some(entry.log_id);
            match entry.payload {
                EntryPayload::Blank => out.push(Applied(None)),
                EntryPayload::Membership(m) => {
                    self.membership = StoredMembership::new(Some(entry.log_id), m);
                    out.push(Applied(None));
                }
                EntryPayload::Normal(command) => {
                    let result = self.apply_command(entry.log_id.index, entry.log_id.leader_id.term, *command);
                    out.push(Applied(Some(result)));
                }
            }
        }
        Ok(out)
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        let (objects, rv) = self.store.export();
        let id = format!(
            "{}-{}-{:x}",
            self.applied.map(|l| l.leader_id.term).unwrap_or_default(),
            self.applied.map(|l| l.index).unwrap_or_default(),
            rand_u64()
        );
        Builder {
            dir: self.dir.clone(),
            header: Header {
                meta: SnapshotMeta { last_log_id: self.applied, last_membership: self.membership.clone(), snapshot_id: id },
                rv,
                sessions: self.sessions.clone(),
                guard_generation: Some(self.guard_generation.load(Ordering::Acquire)),
                objects: Some(objects.len()),
            },
            objects,
            encryption: self.encryption.clone(),
            snapshot_notifier: self.snapshot_notifier.clone(),
        }
    }

    async fn begin_receiving_snapshot(&mut self) -> Result<Box<tokio::fs::File>, StorageError<NodeId>> {
        let dir = self.dir.clone();
        // Unlink before receiving any bytes. The recognizable name covers
        // the brief window between creating the file and unlinking it.
        let file = tokio::task::spawn_blocking(move || {
            let (file, path) = staging_file(&dir, RECEIVE_STAGE)?.into_parts();
            path.close()?;
            Ok::<_, std::io::Error>(file)
        })
        .await
        .map_err(|e| snap_err(ErrorVerb::Write, e))?
        .map_err(|e| snap_err(ErrorVerb::Write, e))?;
        Ok(Box::new(tokio::fs::File::from_std(file)))
    }

    async fn install_snapshot(&mut self, meta: &SnapshotMeta<NodeId, ServerNode>, snapshot: Box<tokio::fs::File>) -> Result<(), StorageError<NodeId>> {
        let file = snapshot.into_std().await;
        let dir = self.dir.clone();
        let expected = meta.clone();
        let encryption = self.encryption.clone();
        let guard_generation = self.guard_generation.load(Ordering::Acquire);
        let restored = tokio::task::spawn_blocking(move || {
            persist_received_snapshot(file, &dir, &expected, encryption.as_deref(), guard_generation)
        })
        .await
        .map_err(|e| snap_err(ErrorVerb::Write, e))?
        .map_err(|e| snap_err(ErrorVerb::Write, std::io::Error::other(format!("{e:#}"))))?;
        self.restore_snapshot(restored);
        if let (Some(notifier), Some(id)) = (&self.snapshot_notifier, self.applied) {
            notifier.saved(id.index);
        }
        Ok(())
    }

    async fn get_current_snapshot(&mut self) -> Result<Option<Snapshot<TypeConfig>>, StorageError<NodeId>> {
        let dir = self.dir.clone();
        let found = tokio::task::spawn_blocking(move || -> std::io::Result<Option<(File, Header)>> {
            let Some(path) = newest_snapshot(&dir)? else { return Ok(None) };
            let mut file = File::open(path)?;
            let header = read_header(&mut BufReader::new(&mut file))?;
            file.rewind()?;
            Ok(Some((file, header)))
        })
        .await
        .map_err(|e| snap_err(ErrorVerb::Read, std::io::Error::other(e.to_string())))?
        .map_err(|e| snap_err(ErrorVerb::Read, e))?;
        let Some((file, header)) = found else { return Ok(None) };
        // The seed is not a Raft snapshot (no log id); Raft never asks for it.
        if header.meta.last_log_id.is_none() {
            return Ok(None);
        }
        Ok(Some(Snapshot {
            meta: header.meta,
            snapshot: Box::new(tokio::fs::File::from_std(file)),
        }))
    }
}

fn persist_received_snapshot(
    mut file: File,
    dir: &Path,
    meta: &SnapshotMeta<NodeId, ServerNode>,
    encryption: Option<&Encryption>,
    guard_generation: u32,
) -> anyhow::Result<RestoredSnapshot> {
    let mut records = Vec::new();
    let mut header = read_snapshot(&mut file, encryption, |key, rv, obj| records.push((key, rv, obj)))?;
    ensure!(header.meta == *meta, "Raft snapshot header does not match transfer metadata");
    header.objects = Some(records.len());
    // A snapshot from another member cannot erase a local Event history requirement.
    let incoming_generation = header.required_guard_generation();
    if guard_generation > incoming_generation {
        header.guard_generation = Some(guard_generation);
    }
    // Apply this member's write policy, even when the sender uses a
    // different first key during rotation or is still writing plaintext.
    write_snapshot(
        dir,
        &header,
        records
            .iter()
            .map(|(key, rv, obj)| store::encode_wal_line(*rv, key, Some(&serde_json::to_vec(obj)?), encryption)),
    )?;
    Ok(RestoredSnapshot { header, objects: records.into_iter().map(|(key, _, obj)| (key, obj)).collect() })
}

pub(crate) fn rand_u64() -> u64 {
    use rand_core::RngCore;
    rand_core::OsRng.next_u64()
}

#[cfg(test)]
mod tests {
    use super::super::test_encryption;
    use super::*;
    use crate::kube::store::{Mutation, MutationKind};
    use openraft::CommittedLeaderId;
    use serde_json::json;

    fn cmd(session: u64, seq: u64, kind: MutationKind, name: &str, expected: Option<u64>, value: Option<i64>) -> Command {
        let object = value.map(|v| {
            serde_json::value::to_raw_value(&json!({"metadata": {"name": name, "namespace": "default"}, "data": {"v": v.to_string()}})).unwrap()
        });
        Command {
            session,
            seq,
            acked: 0,
            mutation: Mutation {
                kind,
                key: ObjectKey::new("", "configmaps", "default", name),
                expected_rv: expected,
                precondition: None,
                absent: None,
                object,
                guard: None,
                guards: Vec::new(),
                term: None,
            },
        }
    }

    #[tokio::test]
    async fn rejected_guard_generation_survives_snapshot_install_and_restart() -> anyhow::Result<()> {
        let leader_dir = tempfile::tempdir()?;
        let store = Arc::new(Store::open(None)?);
        let mut leader = StateMachine::open(leader_dir.path(), store)?;
        let mut create = cmd(1, 1, MutationKind::Create, "candidate", None, Some(1));
        create.mutation.precondition = Some((ObjectKey::new("", "configmaps", "default", "absent"), 1));
        let result = leader.apply(entries(vec![create], 1)).await?;
        assert_eq!(result[0].0, Some(Err(StoreError::Conflict)));
        let snapshot = leader.get_snapshot_builder().await.build_snapshot().await?;

        let follower_dir = tempfile::tempdir()?;
        let store = Arc::new(Store::open(None)?);
        let mut follower = StateMachine::open(follower_dir.path(), store.clone())?;
        assert_eq!(follower.guard_generation().load(Ordering::Acquire), 0);
        follower.install_snapshot(&snapshot.meta, snapshot.snapshot).await?;
        assert_eq!(follower.guard_generation().load(Ordering::Acquire), EVENT_GUARD_GENERATION);

        // A newer snapshot with a lower reported requirement cannot erase
        // a guarded command this member already applied.
        let legacy_dir = tempfile::tempdir()?;
        let mut legacy = StateMachine::open(legacy_dir.path(), Arc::new(Store::open(None)?))?;
        legacy.apply(entries(vec![cmd(2, 1, MutationKind::Create, "ordinary", None, Some(1))], 2)).await?;
        let snapshot = legacy.get_snapshot_builder().await.build_snapshot().await?;
        follower.install_snapshot(&snapshot.meta, snapshot.snapshot).await?;
        drop(follower);
        let restarted = StateMachine::open(follower_dir.path(), store)?;
        assert_eq!(restarted.guard_generation().load(Ordering::Acquire), EVENT_GUARD_GENERATION);
        Ok(())
    }

    fn entries(cmds: Vec<Command>, from: u64) -> Vec<Entry> {
        cmds.into_iter()
            .enumerate()
            .map(|(i, c)| Entry::new(LogId::new(CommittedLeaderId::new(1, 1), from + i as u64), EntryPayload::Normal(Box::new(c))))
            .collect()
    }

    fn fingerprint(store: &Store) -> (Vec<(ObjectKey, u64, Vec<u8>)>, u64) {
        let (objs, rv) = store.export();
        (objs.into_iter().map(|(k, r, j)| (k, r, j.to_vec())).collect(), rv)
    }

    #[tokio::test]
    async fn replay_preserves_legacy_services_with_overlapping_node_ports() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(None).unwrap());
        let mut sm = StateMachine::open(dir.path(), store.clone()).unwrap();
        let service = |seq, name| {
            let mut command = cmd(1, seq, MutationKind::Create, name, None, None);
            command.mutation.key = ObjectKey::new("", "services", "default", name);
            command.mutation.object = Some(serde_json::value::to_raw_value(&json!({
                "metadata": {"name": name, "namespace": "default"},
                "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": 32080}]}
            })).unwrap());
            command
        };
        let first = service(1, "first");
        let second = service(2, "second");
        let cm = cmd(1, 3, MutationKind::Create, "after", None, Some(1));
        let replies = sm.apply(entries(vec![first, second, cm], 1)).await.unwrap();
        for (reply, expected) in replies.into_iter().zip(1..=3) {
            let object = reply.0.unwrap().unwrap();
            assert_eq!(store::resource_version(&object), Some(expected));
        }
        assert_eq!(store.current_rv(), 3);
        assert!(store.get(&ObjectKey::new("", "services", "default", "second")).is_some());
    }

    /// A deterministic pseudo-random workload.
    fn workload(seed: u64, n: usize) -> Vec<Command> {
        let mut x = seed;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        (0..n)
            .map(|i| {
                let r = next();
                let name = format!("k{}", r % 5);
                let session = r % 3;
                let seq = (i as u64) / 2; // duplicates on purpose
                match (r >> 8) % 4 {
                    0 => cmd(session, seq, MutationKind::Create, &name, None, Some(i as i64)),
                    1 => cmd(session, seq, MutationKind::Update, &name, None, Some(i as i64)),
                    2 => cmd(session, seq, MutationKind::Update, &name, Some((r >> 16) % 8), Some(i as i64)),
                    _ => cmd(session, seq, MutationKind::Delete, &name, None, None),
                }
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replicas_agree_and_snapshots_roundtrip() {
        for seed in 1..20u64 {
            let cmds = workload(seed, 300);
            let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let (sa, sb) = (Arc::new(Store::open(None).unwrap()), Arc::new(Store::open(None).unwrap()));
            let mut a = StateMachine::open(da.path(), sa.clone()).unwrap();
            let mut b = StateMachine::open(db.path(), sb.clone()).unwrap();
            // A applies everything in one go; B in batches with a snapshot
            // install from A in the middle.
            let all = entries(cmds.clone(), 1);
            let ra = a.apply(all.clone()).await.unwrap();
            let rb1 = b.apply(all[..150].to_vec()).await.unwrap();
            assert_eq!(format!("{:?}", &ra[..150]), format!("{:?}", rb1), "seed {seed}");
            let mut builder = {
                let mut mid = StateMachine::open(tempfile::tempdir().unwrap().path(), Arc::new(Store::open(None).unwrap())).unwrap();
                mid.apply(all[..200].to_vec()).await.unwrap();
                mid.get_snapshot_builder().await
            };
            let snap = builder.build_snapshot().await.unwrap();
            let mut incoming = b.begin_receiving_snapshot().await.unwrap();
            let mut src = snap.snapshot;
            tokio::io::copy(&mut *src, &mut *incoming).await.unwrap();
            b.install_snapshot(&snap.meta, incoming).await.unwrap();
            let rb2 = b.apply(all[200..].to_vec()).await.unwrap();
            assert_eq!(format!("{:?}", &ra[200..]), format!("{:?}", rb2), "seed {seed}");
            assert_eq!(fingerprint(&sa), fingerprint(&sb), "seed {seed}");
            assert_eq!(a.sessions, b.sessions);
            // Reopening from the installed snapshot and replaying the rest
            // gives the same state again.
            drop(b);
            let sc = Arc::new(Store::open(None).unwrap());
            let mut c = StateMachine::open(db.path(), sc.clone()).unwrap();
            assert_eq!(c.applied.map(|l| l.index), Some(200));
            c.apply(all[200..].to_vec()).await.unwrap();
            assert_eq!(fingerprint(&sa), fingerprint(&sc), "seed {seed}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn raft_encryption_snapshot_install_rekeys_and_preserves_replay() {
        let leader = tempfile::tempdir().unwrap();
        let follower = tempfile::tempdir().unwrap();
        let old = test_encryption(&[("old", 1)], false);
        let new = test_encryption(&[("new", 2), ("old", 1)], false);
        let source = Arc::new(Store::open(None).unwrap());
        let replica = Arc::new(Store::open(None).unwrap());
        let mut a = StateMachine::open_with_encryption(leader.path(), source.clone(), Some(old.clone())).unwrap();
        let mut b = StateMachine::open_with_encryption(follower.path(), replica.clone(), Some(new.clone())).unwrap();
        let mut secret = cmd(7, 1, MutationKind::Create, "private", None, Some(1234567));
        secret.mutation.key.resource = "secrets".into();
        secret.mutation.precondition = Some((ObjectKey::new("", "configmaps", "default", "public"), 1));
        let all = entries(
            vec![cmd(7, 0, MutationKind::Create, "public", None, Some(7654321)), secret.clone()],
            1,
        );
        let applied = a.apply(all.clone()).await.unwrap();
        assert!(matches!(applied[1].0, Some(Ok(_))));
        b.apply(all[..1].to_vec()).await.unwrap();
        b.get_snapshot_builder().await.build_snapshot().await.unwrap();
        let snapshot = a.get_snapshot_builder().await.build_snapshot().await.unwrap();
        let original = newest_snapshot(follower.path()).unwrap().unwrap();
        let original_bytes = std::fs::read(&original).unwrap();
        let sent_bytes = std::fs::read(leader.path().join(snapshot_name(&snapshot.meta))).unwrap();
        let mut received = tempfile::tempfile().unwrap();
        received.write_all(&sent_bytes).unwrap();
        for (policy, text) in [
            (None, "requires --encryption-provider-config"),
            (Some(test_encryption(&[("new", 2)], false)), "missing decryption key"),
            (Some(test_encryption(&[("old", 3)], false)), "failed authentication"),
        ] {
            let failed = validate_snapshot(&mut received, &snapshot.meta, policy.as_deref()).unwrap_err();
            assert!(format!("{failed:#}").contains(text), "{failed:#}");
            assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        }
        let mut mismatched = snapshot.meta.clone();
        mismatched.snapshot_id.push_str("-incorrect");
        assert!(validate_snapshot(&mut received, &mismatched, Some(&new)).is_err());
        let final_line = sent_bytes[..sent_bytes.len() - 1].iter().rposition(|b| *b == b'\n').unwrap() + 1;
        let mut shortened = tempfile::tempfile().unwrap();
        shortened.write_all(&sent_bytes[..final_line]).unwrap();
        assert!(
            validate_snapshot(&mut shortened, &snapshot.meta, Some(&new))
                .unwrap_err()
                .to_string()
                .contains("object count")
        );

        validate_snapshot(&mut received, &snapshot.meta, Some(&new)).unwrap();
        b.install_snapshot(&snapshot.meta, Box::new(tokio::fs::File::from_std(received)))
            .await
            .unwrap();
        assert_eq!(b.guard_generation().load(Ordering::Acquire), EVENT_GUARD_GENERATION);
        assert_eq!(a.sessions, b.sessions);
        assert_eq!(fingerprint(&source), fingerprint(&replica));
        let path = follower.path().join(snapshot_name(&snapshot.meta));
        let bytes = std::fs::read(&path).unwrap();
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
        assert!(has(b"litek8s:wal:aesgcm:v1:"));
        assert!(has(b"\"name\":\"new\""));
        assert!(has(b"7654321"));
        assert!(!has(b"\"v\":\"1234567\""));
        assert!(!original.exists());

        let reopened = Arc::new(Store::open(None).unwrap());
        assert!(StateMachine::open(follower.path(), reopened.clone()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        let mut c = StateMachine::open_with_encryption(follower.path(), reopened.clone(), Some(test_encryption(&[("new", 2)], false)))
            .unwrap();
        assert_eq!(c.guard_generation().load(Ordering::Acquire), EVENT_GUARD_GENERATION);
        assert_eq!(c.applied_state().await.unwrap(), b.applied_state().await.unwrap());
        let retry = entries(vec![secret], 3);
        a.apply(retry.clone()).await.unwrap();
        c.apply(retry).await.unwrap();
        assert_eq!(a.sessions, c.sessions);
        assert_eq!(fingerprint(&source), fingerprint(&reopened));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn raft_encryption_plaintext_snapshot_rejects_missing_object_before_install() {
        let leader = tempfile::tempdir().unwrap();
        let follower = tempfile::tempdir().unwrap();
        let source = Arc::new(Store::open(None).unwrap());
        let replica = Arc::new(Store::open(None).unwrap());
        let policy = test_encryption(&[("local", 1)], true);
        let mut a = StateMachine::open(leader.path(), source.clone()).unwrap();
        let mut b = StateMachine::open_with_encryption(follower.path(), replica.clone(), Some(policy.clone())).unwrap();
        let mut secret = cmd(7, 1, MutationKind::Create, "private", None, Some(1234567));
        secret.mutation.key.resource = "secrets".into();
        let all = entries(vec![cmd(7, 0, MutationKind::Create, "public", None, Some(7654321)), secret], 1);
        a.apply(all.clone()).await.unwrap();
        b.apply(all[..1].to_vec()).await.unwrap();
        let old = b.get_snapshot_builder().await.build_snapshot().await.unwrap();
        let before = fingerprint(&replica);
        let before_state = b.applied_state().await.unwrap();
        let before_sessions = b.sessions.clone();
        let old_path = follower.path().join(snapshot_name(&old.meta));
        let old_bytes = std::fs::read(&old_path).unwrap();

        let snapshot = a.get_snapshot_builder().await.build_snapshot().await.unwrap();
        let path = leader.path().join(snapshot_name(&snapshot.meta));
        let sent = std::fs::read(path).unwrap();
        let mut header = read_header(&mut BufReader::new(sent.as_slice())).unwrap();
        assert_eq!(header.objects, Some(2));
        header.objects = None;
        let header_end = sent.iter().position(|&byte| byte == b'\n').unwrap();
        let mut legacy = tempfile::tempfile().unwrap();
        serde_json::to_writer(&mut legacy, &header).unwrap();
        legacy.write_all(&sent[header_end..]).unwrap();
        validate_snapshot(&mut legacy, &snapshot.meta, Some(&policy)).unwrap();
        assert!(sent.windows(b"1234567".len()).any(|window| window == b"1234567"));
        let last_line = sent[..sent.len() - 1].iter().rposition(|&byte| byte == b'\n').unwrap() + 1;
        let mut incoming = tempfile::tempfile().unwrap();
        incoming.write_all(&sent[..last_line]).unwrap();
        let invalid = validate_snapshot(&mut incoming, &snapshot.meta, Some(&policy)).unwrap_err();
        assert!(invalid.to_string().contains("object count"));
        let invalid = b.install_snapshot(&snapshot.meta, Box::new(tokio::fs::File::from_std(incoming))).await.unwrap_err();
        assert!(invalid.to_string().contains("object count"));
        assert_eq!(newest_snapshot(follower.path()).unwrap(), Some(old_path.clone()));
        assert_eq!(std::fs::read(&old_path).unwrap(), old_bytes);
        assert_eq!(fingerprint(&replica), before);
        assert_eq!(b.applied_state().await.unwrap(), before_state);
        assert_eq!(b.sessions, before_sessions);

        let mut incoming = tempfile::tempfile().unwrap();
        incoming.write_all(&sent).unwrap();
        validate_snapshot(&mut incoming, &snapshot.meta, Some(&policy)).unwrap();
        b.install_snapshot(&snapshot.meta, Box::new(tokio::fs::File::from_std(incoming))).await.unwrap();
        assert!(!old_path.exists());
        let installed = std::fs::read(follower.path().join(snapshot_name(&snapshot.meta))).unwrap();
        assert!(installed.windows(b"\"name\":\"local\"".len()).any(|window| window == b"\"name\":\"local\""));
        assert!(!installed.windows(b"1234567".len()).any(|window| window == b"1234567"));
        let reopened = Arc::new(Store::open(None).unwrap());
        let mut c = StateMachine::open_with_encryption(follower.path(), reopened.clone(), Some(test_encryption(&[("local", 1)], false))).unwrap();
        assert_eq!(c.applied_state().await.unwrap(), a.applied_state().await.unwrap());
        assert_eq!(fingerprint(&reopened), fingerprint(&source));
        assert_eq!(c.sessions, a.sessions);
    }

    #[test]
    fn raft_encryption_startup_removes_only_recognized_snapshot_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let valid = [
            "snap-write-A1b2C3.tmp",
            "snap-receive-x1Yz90.tmp",
            ".tmpABC123",
            "incoming-12abc.snap",
            "snap-00000000000000000001-0000000001.snap.tmp",
        ];
        let other = [
            "snap-00000000000000000001-0000000001.snap",
            "incoming-backup.snap",
            ".tmp-backup",
            "snap-write-copy.tmp",
        ];
        for name in valid.into_iter().chain(other) {
            std::fs::write(dir.path().join(name), b"fixture").unwrap();
        }
        let staging_dir = dir.path().join("snap-write-DIRECT.tmp");
        std::fs::create_dir(&staging_dir).unwrap();
        let symlink = dir.path().join("snap-write-SYMLNK.tmp");
        std::os::unix::fs::symlink(dir.path().join(other[0]), &symlink).unwrap();

        clean_abandoned_staging(dir.path()).unwrap();
        assert!(valid.iter().all(|name| !dir.path().join(name).exists()));
        assert!(other.iter().all(|name| dir.path().join(name).is_file()));
        assert!(staging_dir.is_dir());
        assert!(symlink.is_symlink());
    }

    struct SuiteBuilder;

    impl openraft::testing::StoreBuilder<TypeConfig, crate::kube::ha::log::LogStore, StateMachine, tempfile::TempDir> for SuiteBuilder {
        async fn build(&self) -> Result<(tempfile::TempDir, crate::kube::ha::log::LogStore, StateMachine), StorageError<NodeId>> {
            let dir = tempfile::tempdir().unwrap();
            let log = crate::kube::ha::log::LogStore::open(&dir.path().join("log")).unwrap();
            let sm = StateMachine::open(&dir.path().join("snapshots"), Arc::new(Store::open(None).unwrap())).unwrap();
            Ok((dir, log, sm))
        }
    }

    /// openraft's own conformance suite for log and state machine storage.
    #[test]
    fn openraft_storage_suite() {
        openraft::testing::Suite::test_all(SuiteBuilder).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn retried_proposals_apply_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(None).unwrap());
        let mut sm = StateMachine::open(dir.path(), store.clone()).unwrap();
        let create = cmd(7, 1, MutationKind::Create, "a", None, Some(1));
        let update = cmd(7, 2, MutationKind::Update, "a", None, Some(2));
        let r = sm.apply(entries(vec![create.clone(), update.clone(), update.clone(), create.clone()], 1)).await.unwrap();
        let rvs: Vec<_> = r.iter().map(|a| a.0.clone().unwrap().map(|v| store::resource_version(&v))).collect();
        assert_eq!(rvs, vec![Ok(Some(1)), Ok(Some(2)), Ok(Some(2)), Ok(Some(1))]);
        assert_eq!(store.current_rv(), 2);
        // Once acknowledged, the outcome is forgotten.
        let mut later = cmd(7, 3, MutationKind::Delete, "a", None, None);
        later.acked = 3;
        sm.apply(entries(vec![later], 5)).await.unwrap();
        assert_eq!(sm.sessions.0[&7].done.keys().copied().collect::<Vec<_>>(), vec![3]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_fenced_decision_conflicts_in_a_later_term() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(None).unwrap());
        let mut sm = StateMachine::open(dir.path(), store.clone()).unwrap();
        sm.apply(entries(vec![cmd(1, 1, MutationKind::Create, "a", None, Some(1))], 1)).await.unwrap();
        let mut same_term = cmd(1, 2, MutationKind::Update, "a", Some(1), Some(2));
        same_term.mutation.term = Some(1);
        let ok = sm.apply(vec![Entry::new(LogId::new(CommittedLeaderId::new(1, 1), 2), EntryPayload::Normal(Box::new(same_term)))]).await.unwrap();
        assert!(ok[0].0.as_ref().unwrap().is_ok());
        let mut later = cmd(1, 3, MutationKind::Update, "a", None, Some(3));
        later.mutation.term = Some(1);
        let conflict = sm.apply(vec![Entry::new(LogId::new(CommittedLeaderId::new(9, 9), 3), EntryPayload::Normal(Box::new(later)))]).await.unwrap();
        assert!(matches!(conflict[0].0, Some(Err(StoreError::Conflict))));
        assert_eq!(store.get(&ObjectKey::new("", "configmaps", "default", "a")).unwrap()["data"]["v"], "2");
    }
}
