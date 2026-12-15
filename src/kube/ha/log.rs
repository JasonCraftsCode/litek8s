//! The Raft log on disk.
//!
//! Entries are appended to segment files (`log-<first index>.seg`, a new one
//! every [`SEGMENT_BYTES`]), each record `[len: u32][crc32: u32][entry]`.
//! Entries are JSON, or a versioned envelope for selected mutations.
//! Nothing is rewritten in place: a conflict truncates the tail, a purge
//! (after a snapshot) deletes whole segments. An append returns once the
//! bytes are written; a flusher thread makes them durable (one `fdatasync`
//! for every append that queued up meanwhile: group commit) and only then
//! tells Raft, which acknowledges nothing before that.
//!
//! The vote is kept in `vote.json` (fsynced), the committed index in
//! `committed.json` (not fsynced: it only saves replaying on restart) and
//! the last purged log id in `purged.json`.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::ops::{Bound, RangeBounds};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use anyhow::{Context, ensure};
use openraft::storage::{LogFlushed, LogState, RaftLogReader, RaftLogStorage};
use openraft::{ErrorSubject, ErrorVerb, LogId, StorageError, StorageIOError, Vote};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::types::{Command, Entry, EntryPayload, TypeConfig};
use crate::kube::encryption::{self, Encryption};

/// Start a new segment once the current one is this large.
const SEGMENT_BYTES: u64 = 16 << 20;
const HEADER: usize = 8;
const SEALED_ENTRY_V1: &[u8] = b"\xfflitek8s:raft:entry:v1:";

type NodeId = u64;

fn io_err(subject: ErrorSubject<NodeId>, verb: ErrorVerb, e: impl std::error::Error + 'static) -> StorageError<NodeId> {
    StorageIOError::new(subject, verb, &e).into()
}

fn log_err(e: impl std::error::Error + 'static) -> StorageError<NodeId> {
    io_err(ErrorSubject::Logs, ErrorVerb::Write, e)
}

fn encode_entry(entry: &Entry, encryption: Option<&Encryption>) -> anyhow::Result<Vec<u8>> {
    if let (Some(encryption), EntryPayload::Normal(command)) = (encryption, &entry.payload)
        && encryption.encrypts(&command.mutation.key)
    {
        let mut payload = SEALED_ENTRY_V1.to_vec();
        serde_json::to_writer(&mut payload, &entry.log_id)?;
        let record = encryption
            .seal_in_context(entry.log_id.index, &command.mutation.key, &serde_json::to_vec(command)?, &payload)?
            .context("selected Raft entry was not encrypted")?;
        payload.push(b'\n');
        payload.extend_from_slice(&record);
        return Ok(payload);
    }
    Ok(serde_json::to_vec(entry)?)
}

fn decode_entry(payload: &[u8], encryption: Option<&Encryption>) -> anyhow::Result<Entry> {
    if payload.first() == Some(&encryption::MARKER) {
        let versioned = payload
            .strip_prefix(SEALED_ENTRY_V1)
            .context("unsupported Raft encryption entry version")?;
        let end = versioned
            .iter()
            .position(|b| *b == b'\n')
            .context("missing encrypted Raft entry delimiter")?;
        let log_id: LogId<NodeId> = serde_json::from_slice(&versioned[..end])?;
        let (key, index, command): (_, _, Command) =
            Encryption::open_in_context(encryption, &versioned[end + 1..], &payload[..SEALED_ENTRY_V1.len() + end])?;
        ensure!(
            key == command.mutation.key && index == log_id.index,
            "encrypted Raft entry metadata does not match its command"
        );
        return Ok(Entry::new(log_id, EntryPayload::Normal(Box::new(command))));
    }
    let entry: Entry = serde_json::from_slice(payload)?;
    if let (Some(encryption), EntryPayload::Normal(command)) = (encryption, &entry.payload) {
        encryption.check_plaintext(&command.mutation.key)?;
    }
    Ok(entry)
}

/// A torn append leaves a recognized, incomplete JSON payload followed by
/// EOF or the segment's zero fill. A complete payload with a bad CRC, an
/// unrecognizable prefix, or any bytes beyond the frame are ambiguous.
fn is_torn_frame(tail: &[u8], offset: usize, expected_index: u64) -> bool {
    let Some((header, payload)) = tail.split_at_checked(HEADER) else {
        return false;
    };
    let len = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    if offset != 0 && offset as u64 + HEADER as u64 + len as u64 > SEGMENT_BYTES {
        return false;
    }
    let Some(last_byte) = payload.iter().rposition(|&b| b != 0) else {
        return false;
    };
    let written = &payload[..=last_byte];
    // JSON has no raw NULs. In particular, a corrupt length cannot hide a
    // later frame inside this prefix: a following frame's length is smaller
    // than a segment and contains a NUL byte.
    if written.len() >= len || written.contains(&0) {
        return false;
    }
    match written.first() {
        Some(b'{') => {
            let Some(fields) = written.strip_prefix(b"{\"log_id\":") else {
                return false;
            };
            let mut ids = serde_json::Deserializer::from_slice(fields).into_iter::<LogId<NodeId>>();
            ids.next().is_some_and(|id| id.is_ok_and(|id| id.index == expected_index))
                && fields[ids.byte_offset()..].starts_with(b",\"payload\":")
                && serde_json::from_slice::<Entry>(written).is_err_and(|e| e.is_eof())
        }
        Some(&encryption::MARKER) => {
            let Some((id, envelope)) = written
                .strip_prefix(SEALED_ENTRY_V1)
                .and_then(|bytes| bytes.iter().position(|&b| b == b'\n').map(|end| (&bytes[..end], &bytes[end + 1..])))
            else {
                return false;
            };
            let Some(json) = envelope.strip_prefix(encryption::V1) else {
                return false;
            };
            serde_json::from_slice::<LogId<NodeId>>(id).is_ok_and(|id| id.index == expected_index)
                && json.starts_with(b"{")
                && serde_json::from_slice::<serde::de::IgnoredAny>(json).is_err_and(|e| e.is_eof())
        }
        _ => false,
    }
}

/// CRC-32 (IEEE), for torn or corrupt records.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *slot = c;
        }
        t
    });
    let mut crc = !0u32;
    for b in data {
        crc = table[((crc ^ u32::from(*b)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Write `value` as JSON to `path` atomically (temp file, fsync, rename).
pub(crate) fn write_json_atomic(path: &Path, value: &impl Serialize, sync: bool) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let file = File::create(&tmp)?;
        serde_json::to_writer(&file, value).map_err(io::Error::other)?;
        if sync {
            file.sync_all()?;
        }
    }
    std::fs::rename(&tmp, path)?;
    if sync {
        if let Some(dir) = path.parent() {
            File::open(dir)?.sync_all()?;
        }
    }
    Ok(())
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

struct Segment {
    path: PathBuf,
    /// Opened by the flusher on the segment's first write.
    file: Option<Arc<File>>,
    /// Bytes appended so far (written or still queued).
    len: u64,
}

#[derive(Clone, Copy)]
struct Loc {
    /// First index of the segment.
    segment: u64,
    offset: u64,
    len: u32,
    log_id: LogId<NodeId>,
    generation: u32,
}

/// An appended entry the flusher has not written yet: reads take it from here.
struct Pending {
    /// Tells a re-append of the same index (after a truncate) apart.
    seq: u64,
    payload: Arc<[u8]>,
}

struct Inner {
    dir: PathBuf,
    segments: BTreeMap<u64, Segment>,
    index: BTreeMap<u64, Loc>,
    pending: BTreeMap<u64, Pending>,
    seq: u64,
    last_purged: Option<LogId<NodeId>>,
    vote: Option<Vote<NodeId>>,
    committed: Option<LogId<NodeId>>,
    /// When `committed.json` was last queued.
    committed_saved: Option<std::time::Instant>,
}

enum Done {
    Raft(LogFlushed<TypeConfig>),
    #[cfg(test)]
    Test(mpsc::Sender<io::Result<()>>),
}

impl Done {
    fn complete(self, result: io::Result<()>) {
        match self {
            Done::Raft(cb) => cb.log_io_completed(result),
            #[cfg(test)]
            Done::Test(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}

struct Record {
    segment: u64,
    offset: u64,
    bytes: Vec<u8>,
    index: u64,
    seq: u64,
}

/// The disk work, done in order by the flusher thread: the Raft core never
/// waits on a write, an fsync or an unlink (with the disk busy unpacking
/// image layers they can take seconds, and a Raft core stuck that long
/// misses heartbeats and votes).
enum Job {
    Write { records: Vec<Record>, done: Done },
    Truncate { segment: u64, offset: u64, remove: Vec<PathBuf> },
    Purge { purged: LogId<NodeId>, remove: Vec<PathBuf> },
    SnapshotSaved(u64),
    Committed(Option<LogId<NodeId>>),
}

/// The log storage handed to openraft.
pub struct LogStore {
    inner: Arc<Mutex<Inner>>,
    flusher: mpsc::Sender<Job>,
    /// The Raft this log belongs to, once started: its ticks pause while
    /// a vote is saved (see `save_vote`).
    raft: Arc<std::sync::OnceLock<openraft::Raft<TypeConfig>>>,
    encryption: Option<Arc<Encryption>>,
}

#[derive(Clone)]
pub(super) struct SnapshotNotifier(mpsc::Sender<Job>);

impl SnapshotNotifier {
    pub(super) fn saved(&self, index: u64) {
        let _ = self.0.send(Job::SnapshotSaved(index));
    }
}

/// A reader sharing the log (replication tasks read concurrently).
#[derive(Clone)]
pub struct LogReader {
    inner: Arc<Mutex<Inner>>,
    encryption: Option<Arc<Encryption>>,
}

impl LogReader {
    pub(super) fn last_index(&self) -> Option<u64> {
        let inner = self.inner.lock().unwrap();
        inner.index.keys().next_back().copied().or_else(|| inner.last_purged.map(|id| id.index))
    }

    /// The last retained entry an older learner cannot replay.
    pub fn last_incompatible(&self, generation: u32) -> Option<u64> {
        self.inner.lock().unwrap().index.iter().rev()
            .find_map(|(index, loc)| (loc.generation > generation).then_some(*index))
    }
}

fn segment_path(dir: &Path, first: u64) -> PathBuf {
    dir.join(format!("log-{first:020}.seg"))
}

pub(super) struct RecoveredLog {
    inner: Inner,
    encryption: Option<Arc<Encryption>>,
    durable_snapshot: Option<u64>,
}

fn validate_committed_replay(
    index: &BTreeMap<u64, Loc>,
    committed: Option<LogId<NodeId>>,
    snapshot: Option<LogId<NodeId>>,
) -> anyhow::Result<()> {
    let Some(committed) = committed else { return Ok(()) };
    if let Some(snapshot) = snapshot {
        let coverage = snapshot.index.cmp(&committed.index);
        ensure!(
            snapshot.cmp(&committed) == coverage,
            "Raft snapshot {snapshot} conflicts with stored commit {committed}"
        );
        if !coverage.is_lt() {
            return Ok(());
        }
    }

    let start = snapshot.map_or(0, |id| id.index + 1);
    let mut entries = index.range(start..=committed.index);
    for expected in start..=committed.index {
        let (_, loc) = entries.next().filter(|(i, _)| **i == expected).with_context(|| {
            format!("Raft log is missing committed entry at index {expected} (stored commit {committed})")
        })?;
        if expected == committed.index {
            ensure!(
                loc.log_id == committed,
                "Raft log entry {} conflicts with stored commit {committed}",
                loc.log_id
            );
        }
    }
    Ok(())
}

impl LogStore {
    /// Open (or create) the log in `dir`, dropping a torn tail.
    /// The caller coordinates snapshot durability before purging.
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        Self::recover(dir, None, None, || Ok(()))?.start_flusher(false)
    }

    #[cfg(test)]
    fn open_with_encryption(
        dir: &Path,
        encryption: Option<Arc<Encryption>>,
        durable_snapshot: Option<LogId<NodeId>>,
    ) -> anyhow::Result<Self> {
        Self::recover(dir, encryption, durable_snapshot, || Ok(()))?.start()
    }

    pub(super) fn recover(
        dir: &Path,
        encryption: Option<Arc<Encryption>>,
        durable_snapshot: Option<LogId<NodeId>>,
        before_repair: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<RecoveredLog> {
        std::fs::create_dir_all(dir)?;
        let last_purged: Option<LogId<NodeId>> = read_json(&dir.join("purged.json"))?;
        let vote: Option<Vote<NodeId>> = read_json(&dir.join("vote.json"))?;
        let committed: Option<LogId<NodeId>> = read_json(&dir.join("committed.json"))?;
        let mut firsts: Vec<u64> = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name();
            if let Some(first) = name.to_str().and_then(|name| {
                name.strip_prefix("log-")?.strip_suffix(".seg")?.parse().ok()
            }) {
                firsts.push(first);
            }
        }
        firsts.sort_unstable();
        let mut segments = BTreeMap::new();
        let mut index = BTreeMap::new();
        let mut torn_tail = None;
        for (segment_number, &first) in firsts.iter().enumerate() {
            let path = segment_path(dir, first);
            let file = OpenOptions::new().read(true).write(true).open(&path)?;
            let mut data = Vec::new();
            (&file).read_to_end(&mut data)?;
            let mut pos = 0usize;
            let mut next_index = first;
            while pos + HEADER <= data.len() {
                let len = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
                let crc = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap());
                // The zero-filled, preallocated rest of the segment.
                if len == 0 && crc == 0 {
                    break;
                }
                let Some(payload) = data[pos + HEADER..].get(..len) else { break };
                if crc32(payload) != crc {
                    break;
                }
                // A complete, CRC-checked entry that cannot be decoded is
                // a startup failure, including when the policy or key is wrong.
                let entry = decode_entry(payload, encryption.as_deref())
                    .with_context(|| format!("read Raft log {} at byte {pos}", path.display()))?;
                next_index = entry.log_id.index.saturating_add(1);
                index.insert(entry.log_id.index, Loc {
                    segment: first,
                    offset: pos as u64,
                    len: len as u32,
                    log_id: entry.log_id,
                    generation: super::types::entry_generation(&entry),
                });
                pos += HEADER + len;
            }
            if !data[pos..].iter().all(|b| *b == 0) {
                ensure!(
                    segment_number + 1 == firsts.len() && is_torn_frame(&data[pos..], pos, next_index),
                    "Raft log damage at byte {pos} of {} falls outside automatic torn-tail repair",
                    path.display()
                );
                torn_tail = Some((first, data.len() as u64));
            }
            segments.insert(first, Segment { path, file: Some(Arc::new(file)), len: pos as u64 });
        }
        if let Some(purged) = last_purged {
            index.retain(|i, _| *i > purged.index);
        }
        // Validate the range Raft will replay before changing any log bytes.
        validate_committed_replay(&index, committed, durable_snapshot)?;
        // Report missing committed data even for an unindexed seed, but
        // never repair the tail when this startup mode cannot use it.
        before_repair()?;
        if let Some((first, end)) = torn_tail {
            let segment = &segments[&first];
            let file = segment.file.as_ref().unwrap();
            eprintln!(
                "apiserver: raft log: cutting {} at byte {} of {end} (torn tail)",
                segment.path.display(),
                segment.len
            );
            zero_tail(file, segment.len, end)?;
            file.sync_all()?;
        }
        let inner = Inner {
            dir: dir.to_path_buf(),
            segments,
            index,
            pending: BTreeMap::new(),
            seq: 0,
            last_purged,
            vote,
            committed,
            committed_saved: None,
        };
        Ok(RecoveredLog { inner, encryption, durable_snapshot: durable_snapshot.map(|id| id.index) })
    }

    pub(super) fn snapshot_notifier(&self) -> SnapshotNotifier {
        SnapshotNotifier(self.flusher.clone())
    }

    pub fn reader(&self) -> LogReader {
        LogReader {
            inner: self.inner.clone(),
            encryption: self.encryption.clone(),
        }
    }

    /// Where to put the Raft this log is given to, once it is started.
    pub fn raft_slot(&self) -> Arc<std::sync::OnceLock<openraft::Raft<TypeConfig>>> {
        self.raft.clone()
    }

    /// Lay out `entries` in the log (in memory) and queue their write.
    fn queue_entries(&self, entries: impl IntoIterator<Item = Entry>, done: Done) -> Result<(), StorageError<NodeId>> {
        // Encode the whole batch before changing the index or active offsets.
        let entries = entries
            .into_iter()
            .map(|entry| -> anyhow::Result<_> {
                let payload = encode_entry(&entry, self.encryption.as_deref())?;
                let len = u32::try_from(payload.len()).context("Raft entry is too large")?;
                Ok((entry.log_id, super::types::entry_generation(&entry), payload, len))
            })
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(|e| log_err(io::Error::other(format!("{e:#}"))))?;
        let mut records = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            for (log_id, generation, payload, len) in entries {
                let first = inner.active(log_id.index, HEADER as u64 + u64::from(len));
                let seg = inner.segments.get_mut(&first).unwrap();
                let mut bytes = Vec::with_capacity(HEADER + payload.len());
                bytes.extend_from_slice(&len.to_le_bytes());
                bytes.extend_from_slice(&crc32(&payload).to_le_bytes());
                bytes.extend_from_slice(&payload);
                let loc = Loc {
                    segment: first,
                    offset: seg.len,
                    len,
                    log_id,
                    generation,
                };
                seg.len += bytes.len() as u64;
                inner.seq += 1;
                let seq = inner.seq;
                inner.index.insert(log_id.index, loc);
                inner.pending.insert(
                    log_id.index,
                    Pending {
                        seq,
                        payload: payload.into(),
                    },
                );
                records.push(Record {
                    segment: first,
                    offset: loc.offset,
                    bytes,
                    index: log_id.index,
                    seq,
                });
            }
        }
        self.send(Job::Write { records, done })
    }

    fn send(&self, job: Job) -> Result<(), StorageError<NodeId>> {
        self.flusher.send(job).map_err(|_| log_err(io::Error::other("raft log flusher stopped")))
    }
}

impl RecoveredLog {
    pub(super) fn start(self) -> anyhow::Result<LogStore> {
        self.start_flusher(true)
    }

    fn start_flusher(self, require_snapshot: bool) -> anyhow::Result<LogStore> {
        let Self { inner, encryption, durable_snapshot } = self;
        let inner = Arc::new(Mutex::new(inner));
        let (tx, rx) = mpsc::channel::<Job>();
        let shared = inner.clone();
        std::thread::Builder::new()
            .name("raft-log-flush".into())
            .spawn(move || flusher(rx, shared, durable_snapshot, require_snapshot))?;
        Ok(LogStore {
            inner,
            flusher: tx,
            raft: Arc::default(),
            encryption,
        })
    }
}

/// Overwrite `[from, to)` with zeros (and make the file at least `to`
/// long): a cut-off tail reads as the end of the log, and the blocks stay
/// allocated, so later appends are overwrites.
fn zero_tail(file: &File, from: u64, to: u64) -> io::Result<()> {
    let zeros = vec![0u8; 1 << 20];
    let mut at = from;
    while at < to {
        let n = (to - at).min(zeros.len() as u64) as usize;
        file.write_all_at(&zeros[..n], at)?;
        at += n as u64;
    }
    Ok(())
}

/// A new segment, written full of zeros up front (as etcd preallocates its
/// WAL): appends then overwrite allocated blocks, so their `fdatasync` has
/// no file size or extent change to journal. On ext4 a journal commit waits
/// for every other dirty file of the disk (image layers being unpacked), and
/// followers could not acknowledge anything for tens of seconds.
fn create_segment(path: &Path) -> io::Result<File> {
    let tmp = path.with_extension("seg.tmp");
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&tmp)?;
    zero_tail(&file, 0, SEGMENT_BYTES)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(file)
}

/// The file of `segment`, opened (created) on first use.
fn segment_file(inner: &Arc<Mutex<Inner>>, segment: u64) -> io::Result<Option<Arc<File>>> {
    let (path, existing) = {
        let guard = inner.lock().unwrap();
        match guard.segments.get(&segment) {
            Some(seg) => (seg.path.clone(), seg.file.clone()),
            // Truncated or purged away since: nothing to write.
            None => return Ok(None),
        }
    };
    if let Some(file) = existing {
        return Ok(Some(file));
    }
    let file = Arc::new(create_segment(&path)?);
    let mut guard = inner.lock().unwrap();
    match guard.segments.get_mut(&segment) {
        Some(seg) => {
            seg.file = Some(file.clone());
            Ok(Some(file))
        }
        None => Ok(None),
    }
}

/// Do the disk work in order, syncing every write that queued up together
/// with one `fdatasync` per file (group commit) before acknowledging them.
fn flusher(
    rx: mpsc::Receiver<Job>,
    inner: Arc<Mutex<Inner>>,
    mut durable_snapshot: Option<u64>,
    require_snapshot: bool,
) {
    let mut deferred_purge: Option<(LogId<NodeId>, Vec<PathBuf>)> = None;
    while let Ok(first) = rx.recv() {
        let mut jobs = vec![first];
        while let Ok(more) = rx.try_recv() {
            jobs.push(more);
        }
        let started = std::time::Instant::now();
        let count = jobs.len();
        let mut touched: Vec<Arc<File>> = Vec::new();
        let mut written: Vec<(u64, u64)> = Vec::new();
        let mut waiting: Vec<Done> = Vec::new();
        let mut result: io::Result<()> = Ok(());
        for job in jobs {
            match job {
                Job::Write { records, done } => {
                    if result.is_ok() {
                        for r in &records {
                            let write = segment_file(&inner, r.segment).and_then(|f| match f {
                                Some(f) => {
                                    f.write_all_at(&r.bytes, r.offset)?;
                                    if !touched.iter().any(|t| Arc::ptr_eq(t, &f)) {
                                        touched.push(f);
                                    }
                                    Ok(())
                                }
                                None => Ok(()),
                            });
                            if let Err(e) = write {
                                result = Err(e);
                                break;
                            }
                            written.push((r.index, r.seq));
                        }
                    }
                    waiting.push(done);
                }
                Job::Truncate { segment, offset, remove } => {
                    if let Ok(Some(f)) = segment_file(&inner, segment) {
                        let end = f.metadata().map(|m| m.len()).unwrap_or(offset).max(SEGMENT_BYTES);
                        if let Err(e) = zero_tail(&f, offset, end).and_then(|_| f.sync_all()) {
                            result = Err(e);
                        }
                    }
                    for path in remove {
                        let _ = std::fs::remove_file(path);
                    }
                }
                Job::Purge { purged, mut remove } => {
                    if let Some((_, paths)) = deferred_purge.take() {
                        remove.extend(paths);
                    }
                    deferred_purge = Some((purged, remove));
                }
                Job::SnapshotSaved(index) => {
                    durable_snapshot = Some(durable_snapshot.map_or(index, |saved| saved.max(index)));
                }
                Job::Committed(committed) => {
                    let dir = inner.lock().unwrap().dir.clone();
                    let _ = write_json_atomic(&dir.join("committed.json"), &committed, false);
                }
            }
            // OpenRaft can queue a purge while the state machine is still
            // installing the snapshot. Keep the log on disk until its
            // replacement has been synced and published.
            if let Some((purged, remove)) = &deferred_purge
                && (!require_snapshot || durable_snapshot.is_some_and(|saved| saved >= purged.index))
            {
                let dir = inner.lock().unwrap().dir.clone();
                if let Err(e) = write_json_atomic(&dir.join("purged.json"), purged, true) {
                    eprintln!("apiserver: raft log: saving the purge point: {e}");
                } else {
                    for path in remove {
                        let _ = std::fs::remove_file(path);
                    }
                    deferred_purge = None;
                }
            }
        }
        if result.is_ok() {
            for f in &touched {
                if let Err(e) = f.sync_data() {
                    result = Err(e);
                    break;
                }
            }
        }
        if result.is_ok() {
            let mut guard = inner.lock().unwrap();
            for (index, seq) in written {
                if guard.pending.get(&index).is_some_and(|p| p.seq == seq) {
                    guard.pending.remove(&index);
                }
            }
        }
        let took = started.elapsed();
        if took > std::time::Duration::from_millis(500) {
            eprintln!("apiserver: raft log: slow flush ({count} jobs) took {took:?}");
        }
        for done in waiting {
            let r = match &result {
                Ok(()) => Ok(()),
                Err(e) => Err(io::Error::new(e.kind(), e.to_string())),
            };
            done.complete(r);
        }
    }
}

/// Where to read an entry: still in memory, or in its segment file.
enum Source {
    Memory(Arc<[u8]>, LogId<NodeId>),
    File(Option<Arc<File>>, Loc),
}

impl Inner {
    fn read_range(&self, start: Bound<u64>, end: Bound<u64>) -> Vec<Source> {
        self.index
            .range((start, end))
            .map(|(i, loc)| match self.pending.get(i) {
                Some(p) => Source::Memory(p.payload.clone(), loc.log_id),
                None => Source::File(self.segments.get(&loc.segment).and_then(|s| s.file.clone()), *loc),
            })
            .collect()
    }

    /// The segment to append to, a new one (opened by the flusher) when
    /// the last is full.
    fn active(&mut self, next_index: u64, record_len: u64) -> u64 {
        let rotate = match self.segments.iter().next_back() {
            None => true,
            // A record that does not fit the preallocated space goes to a
            // new segment (unless it is bigger than a whole one).
            Some((_, seg)) => seg.len > 0 && seg.len + record_len > SEGMENT_BYTES,
        };
        if rotate {
            let path = segment_path(&self.dir, next_index);
            self.segments.insert(next_index, Segment { path, file: None, len: 0 });
        }
        *self.segments.keys().next_back().unwrap()
    }
}

fn read_entries(sources: Vec<Source>, encryption: Option<&Encryption>) -> Result<Vec<Entry>, StorageError<NodeId>> {
    let mut out = Vec::with_capacity(sources.len());
    for source in sources {
        let (bytes, log_id): (std::borrow::Cow<'_, [u8]>, _) = match source {
            Source::Memory(payload, log_id) => (std::borrow::Cow::Owned(payload.to_vec()), log_id),
            Source::File(file, loc) => {
                let file = file.ok_or_else(|| io_err(ErrorSubject::Log(loc.log_id), ErrorVerb::Read, io::Error::other("segment not written")))?;
                let mut buf = vec![0u8; loc.len as usize];
                file.read_exact_at(&mut buf, loc.offset + HEADER as u64)
                    .map_err(|e| io_err(ErrorSubject::Log(loc.log_id), ErrorVerb::Read, e))?;
                (std::borrow::Cow::Owned(buf), loc.log_id)
            }
        };
        let entry = decode_entry(&bytes, encryption)
            .map_err(|e| io_err(ErrorSubject::Log(log_id), ErrorVerb::Read, io::Error::other(format!("{e:#}"))))?;
        out.push(entry);
    }
    Ok(out)
}

fn bounds<RB: RangeBounds<u64>>(range: &RB) -> (Bound<u64>, Bound<u64>) {
    (range.start_bound().cloned(), range.end_bound().cloned())
}

impl RaftLogReader<TypeConfig> for LogReader {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + Send>(&mut self, range: RB) -> Result<Vec<Entry>, StorageError<NodeId>> {
        let (s, e) = bounds(&range);
        let sources = self.inner.lock().unwrap().read_range(s, e);
        read_entries(sources, self.encryption.as_deref())
    }
}

impl RaftLogReader<TypeConfig> for LogStore {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + Send>(&mut self, range: RB) -> Result<Vec<Entry>, StorageError<NodeId>> {
        let (s, e) = bounds(&range);
        let sources = self.inner.lock().unwrap().read_range(s, e);
        read_entries(sources, self.encryption.as_deref())
    }
}

impl RaftLogStorage<TypeConfig> for LogStore {
    type LogReader = LogReader;

    async fn get_log_state(&mut self) -> Result<LogState<TypeConfig>, StorageError<NodeId>> {
        let inner = self.inner.lock().unwrap();
        let last = inner.index.values().next_back().map(|l| l.log_id).or(inner.last_purged);
        Ok(LogState { last_purged_log_id: inner.last_purged, last_log_id: last })
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.reader()
    }

    async fn save_vote(&mut self, vote: &Vote<NodeId>) -> Result<(), StorageError<NodeId>> {
        // Durable before Raft answers, but off the Raft threads.
        let path = self.inner.lock().unwrap().dir.join("vote.json");
        let v = *vote;
        // openraft 0.9 ticks every 1.5 heartbeats and its core waits for
        // this save; ticks that queue up meanwhile are handled before the
        // vote's answers. A lone voter starts an election on every tick, so
        // with a disk slower than a tick each new election superseded the
        // last one before it could be counted, and a one-server cluster
        // never elected itself (seen on loaded CI runners). No ticks while
        // the vote is being made durable.
        struct Paused(Option<openraft::Raft<TypeConfig>>);
        impl Drop for Paused {
            fn drop(&mut self) {
                if let Some(raft) = &self.0 {
                    raft.runtime_config().tick(true);
                }
            }
        }
        let paused = Paused(self.raft.get().cloned());
        if let Some(raft) = &paused.0 {
            raft.runtime_config().tick(false);
        }
        tokio::task::spawn_blocking(move || {
            // Fault injection for tests: a disk slower than a tick.
            if std::env::var_os("LITEK8S_HA_FAULTS").is_some() {
                if let Some(ms) = std::env::var("LITEK8S_HA_SLOW_VOTE_MS").ok().and_then(|v| v.parse().ok()) {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
            }
            write_json_atomic(&path, &v, true)
        })
        .await
        .map_err(|e| io_err(ErrorSubject::Vote, ErrorVerb::Write, io::Error::other(e.to_string())))?
        .map_err(|e| io_err(ErrorSubject::Vote, ErrorVerb::Write, e))?;
        drop(paused);
        self.inner.lock().unwrap().vote = Some(v);
        Ok(())
    }

    async fn read_vote(&mut self) -> Result<Option<Vote<NodeId>>, StorageError<NodeId>> {
        Ok(self.inner.lock().unwrap().vote)
    }

    async fn save_committed(&mut self, committed: Option<LogId<NodeId>>) -> Result<(), StorageError<NodeId>> {
        let queue = {
            let mut inner = self.inner.lock().unwrap();
            inner.committed = committed;
            // Best effort, once a second: on restart it only saves waiting for
            // the leader (a stale value is a smaller one, which is safe).
            let due = inner.committed_saved.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
            if due {
                inner.committed_saved = Some(std::time::Instant::now());
            }
            due
        };
        if queue {
            self.send(Job::Committed(committed))?;
        }
        Ok(())
    }

    async fn read_committed(&mut self) -> Result<Option<LogId<NodeId>>, StorageError<NodeId>> {
        Ok(self.inner.lock().unwrap().committed)
    }

    async fn append<I>(&mut self, entries: I, callback: LogFlushed<TypeConfig>) -> Result<(), StorageError<NodeId>>
    where
        I: IntoIterator<Item = Entry> + Send,
        I::IntoIter: Send,
    {
        self.queue_entries(entries, Done::Raft(callback))
    }

    async fn truncate(&mut self, log_id: LogId<NodeId>) -> Result<(), StorageError<NodeId>> {
        let job = {
            let mut inner = self.inner.lock().unwrap();
            let Some(first_loc) = inner.index.range(log_id.index..).next().map(|(_, l)| *l) else { return Ok(()) };
            inner.index.retain(|i, _| *i < log_id.index);
            inner.pending.retain(|i, _| *i < log_id.index);
            let doomed: Vec<u64> = inner.segments.range(first_loc.segment + 1..).map(|(k, _)| *k).collect();
            let remove = doomed.into_iter().filter_map(|first| inner.segments.remove(&first)).map(|seg| seg.path).collect();
            inner.segments.get_mut(&first_loc.segment).unwrap().len = first_loc.offset;
            Job::Truncate { segment: first_loc.segment, offset: first_loc.offset, remove }
        };
        self.send(job)
    }

    async fn purge(&mut self, log_id: LogId<NodeId>) -> Result<(), StorageError<NodeId>> {
        let job = {
            let mut inner = self.inner.lock().unwrap();
            inner.last_purged = Some(log_id);
            inner.index.retain(|i, _| *i > log_id.index);
            inner.pending.retain(|i, _| *i > log_id.index);
            // A segment goes once the next one starts at or before the first
            // entry still needed. Retire the active segment too if the snapshot
            // covers the entire local log (a lagging member installing one).
            let firsts: Vec<u64> = inner.segments.keys().copied().collect();
            let mut remove = Vec::new();
            for pair in firsts.windows(2) {
                if pair[1] <= log_id.index + 1 {
                    if let Some(seg) = inner.segments.remove(&pair[0]) {
                        remove.push(seg.path);
                    }
                }
            }
            if inner.index.is_empty()
                && let Some(&first) = firsts.last()
                && first <= log_id.index
                && let Some(seg) = inner.segments.remove(&first)
            {
                remove.push(seg.path);
            }
            Job::Purge { purged: log_id, remove }
        };
        self.send(job)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Cluster, Options, sm::StateMachine, test_encryption};
    use super::*;
    use crate::kube::store::{Mutation, MutationKind, ObjectKey, Store};
    use crate::kube::tls::ServerTls;
    use openraft::CommittedLeaderId;
    use openraft::storage::{RaftSnapshotBuilder, RaftStateMachine};
    use serde_json::json;

    fn entry(term: u64, index: u64) -> Entry {
        Entry::new(LogId::new(CommittedLeaderId::new(term, 1), index), EntryPayload::Blank)
    }

    async fn append(log: &mut LogStore, entries: Vec<Entry>) {
        let (tx, rx) = mpsc::channel();
        log.queue_entries(entries, Done::Test(tx)).unwrap();
        rx.recv().unwrap().unwrap();
    }

    /// Wait until the flusher has done everything queued so far.
    fn settle(log: &LogStore) {
        let (tx, rx) = mpsc::channel();
        log.send(Job::Write { records: Vec::new(), done: Done::Test(tx) }).unwrap();
        rx.recv().unwrap().unwrap();
    }

    /// Where the records of a segment end (the rest is zeros).
    fn log_end(path: &Path) -> u64 {
        let data = std::fs::read(path).unwrap();
        let mut pos = 0;
        loop {
            let len = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
            if len == 0 {
                return pos as u64;
            }
            pos += HEADER + len;
        }
    }

    #[test]
    fn crc_matches_reference() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn raft_encryption_reopens_mixed_entries_and_rejects_bad_keys_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        let old = test_encryption(&[("old", 1)], true);
        let rotated = test_encryption(&[("new", 2), ("old", 1)], true);
        let cmd = |index, resource, marker| Entry::new(
            LogId::new(CommittedLeaderId::new(2, 1), index),
            EntryPayload::Normal(Box::new(Command {
                session: 6,
                seq: index,
                acked: 1,
                mutation: Mutation::new(
                    MutationKind::Update,
                    ObjectKey::new("", resource, "default", "fixture"),
                    Some(json!({"marker": marker})),
                    Some(11),
                )
                .unwrap(),
            })),
        );
        let mut expected: Vec<Entry> = vec![
            cmd(1, "secrets", "legacy-visible"),
            cmd(2, "secrets", "old-confidential"),
            cmd(3, "secrets", "new-confidential"),
            cmd(4, "configmaps", "public-visible"),
        ];
        let EntryPayload::Normal(command) = &mut expected[2].payload else { unreachable!() };
        command.mutation.term = Some(2);
        for (policy, range) in [(None, 0..1), (Some(old.clone()), 1..2), (Some(rotated.clone()), 2..4)] {
            let mut log = LogStore::open_with_encryption(dir.path(), policy, None).unwrap();
            append(&mut log, expected[range].to_vec()).await;
        }
        let segment = segment_path(dir.path(), 1);
        let bytes = std::fs::read(&segment).unwrap();
        let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
        for needle in [b"old-confidential".as_slice(), b"new-confidential"] {
            assert!(!contains(needle));
        }
        for needle in [
            b"legacy-visible".as_slice(),
            b"public-visible",
            SEALED_ENTRY_V1,
            b"\"name\":\"old\"",
            b"\"name\":\"new\"",
        ] {
            assert!(contains(needle));
        }
        for (policy, error) in [
            (None, "requires --encryption-provider-config"),
            (Some(test_encryption(&[("new", 2)], true)), "missing decryption key"),
            (Some(test_encryption(&[("old", 3)], true)), "failed authentication"),
            (
                Some(test_encryption(&[("new", 2), ("old", 1)], false)),
                "requires an identity provider",
            ),
        ] {
            let failed = LogStore::open_with_encryption(dir.path(), policy, None).err().expect(error);
            assert!(format!("{failed:#}").contains(error), "{failed:#}");
            assert_eq!(std::fs::read(&segment).unwrap(), bytes);
        }
        let mut log = LogStore::open_with_encryption(dir.path(), Some(rotated), None).unwrap();
        let mut reader = log.get_log_reader().await;
        assert_eq!(reader.last_incompatible(super::super::types::SINGLE_MUTATION_GUARD), Some(3));
        let got = reader.try_get_log_entries(..).await.unwrap();
        assert_eq!(serde_json::to_value(got).unwrap(), serde_json::to_value(expected).unwrap());

        let mut encoded = encode_entry(&cmd(5, "secrets", "test"), Some(&old)).unwrap();
        let end = encoded.iter().position(|b| *b == b'\n').unwrap();
        let mut id: LogId<NodeId> = serde_json::from_slice(&encoded[SEALED_ENTRY_V1.len()..end]).unwrap();
        id.leader_id = CommittedLeaderId::new(3, 1);
        encoded.splice(SEALED_ENTRY_V1.len()..end, serde_json::to_vec(&id).unwrap());
        assert!(format!("{:#}", decode_entry(&encoded, Some(&old)).unwrap_err()).contains("failed authentication"));

        // A future-version record with a valid CRC is complete. It must not
        // be silently erased as part of torn-tail repair.
        drop(reader);
        drop(log);
        let end = log_end(&segment);
        let future = b"\xfflitek8s:raft:entry:v2:future";
        let file = OpenOptions::new().write(true).open(&segment).unwrap();
        file.write_all_at(&(future.len() as u32).to_le_bytes(), end).unwrap();
        file.write_all_at(&crc32(future).to_le_bytes(), end + 4).unwrap();
        file.write_all_at(future, end + HEADER as u64).unwrap();
        let before = std::fs::read(&segment).unwrap();
        let policy = test_encryption(&[("new", 2), ("old", 1)], true);
        let error = LogStore::open_with_encryption(dir.path(), Some(policy), None).err().unwrap();
        assert!(format!("{error:#}").contains("unsupported Raft encryption entry version"));
        assert_eq!(std::fs::read(&segment).unwrap(), before);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn raft_encryption_defers_disk_purge_until_snapshot_is_durable() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = LogStore::open_with_encryption(dir.path(), None, None).unwrap();
        append(&mut log, vec![entry(1, 1)]).await;
        log.inner.lock().unwrap().segments.get_mut(&1).unwrap().len = SEGMENT_BYTES - 10;
        append(&mut log, vec![entry(1, 2)]).await;
        let purged = LogId::new(CommittedLeaderId::new(1, 1), 1);
        log.purge(purged).await.unwrap();
        settle(&log);
        let path = dir.path().join("purged.json");
        assert!(!path.exists());
        assert!(segment_path(dir.path(), 1).exists());
        log.snapshot_notifier().saved(1);
        settle(&log);
        assert_eq!(read_json::<LogId<NodeId>>(&path).unwrap(), Some(purged));
        assert!(!segment_path(dir.path(), 1).exists());

        // Installation on a lagging member can cover its last segment too.
        log.purge(LogId::new(CommittedLeaderId::new(1, 1), 2)).await.unwrap();
        settle(&log);
        assert!(segment_path(dir.path(), 2).exists());
        log.snapshot_notifier().saved(2);
        settle(&log);
        assert!(!segment_path(dir.path(), 2).exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn append_truncate_purge_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut log = LogStore::open(dir.path()).unwrap();
            append(&mut log, (1..=10).map(|i| entry(1, i)).collect()).await;
            log.truncate(LogId::new(CommittedLeaderId::new(1, 1), 8)).await.unwrap();
            append(&mut log, (8..=12).map(|i| entry(2, i)).collect()).await;
            log.save_vote(&Vote::new(2, 1)).await.unwrap();
            settle(&log);
            let got = log.try_get_log_entries(5..=9).await.unwrap();
            assert_eq!(got.iter().map(|e| (e.log_id.leader_id.term, e.log_id.index)).collect::<Vec<_>>(), vec![(1, 5), (1, 6), (1, 7), (2, 8), (2, 9)]);
        }
        let mut log = LogStore::open(dir.path()).unwrap();
        let state = log.get_log_state().await.unwrap();
        assert_eq!(state.last_log_id.map(|l| (l.leader_id.term, l.index)), Some((2, 12)));
        assert_eq!(log.read_vote().await.unwrap(), Some(Vote::new(2, 1)));
        log.purge(LogId::new(CommittedLeaderId::new(1, 1), 6)).await.unwrap();
        assert_eq!(log.try_get_log_entries(..).await.unwrap().first().map(|e| e.log_id.index), Some(7));
        settle(&log);
        drop(log);
        let mut log = LogStore::open(dir.path()).unwrap();
        let state = log.get_log_state().await.unwrap();
        assert_eq!(state.last_purged_log_id.map(|l| l.index), Some(6));
        assert_eq!(log.try_get_log_entries(..).await.unwrap().len(), 6);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn queued_entries_read_from_memory() {
        let dir = tempfile::tempdir().unwrap();
        let log = LogStore::open(dir.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        log.queue_entries((1..=5).map(|i| entry(1, i)), Done::Test(tx)).unwrap();
        // Before or after the flusher got to them, they read the same.
        let mut reader = LogReader {
            inner: log.inner.clone(),
            encryption: log.encryption.clone(),
        };
        assert_eq!(reader.try_get_log_entries(..).await.unwrap().len(), 5);
        rx.recv().unwrap().unwrap();
        assert!(log.inner.lock().unwrap().pending.is_empty());
        assert_eq!(reader.try_get_log_entries(2..4).await.unwrap().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn torn_tail_is_dropped() {
        let mut third = entry(1, 3);
        third.payload = EntryPayload::Normal(Box::new(Command {
            session: 1,
            seq: 1,
            acked: 0,
            mutation: Mutation::new(
                MutationKind::Create,
                ObjectKey::new("", "secrets", "default", "fixture"),
                Some(json!({"data": {"value": "test"}})),
                None,
            )
            .unwrap(),
        }));
        for policy in [None, Some(test_encryption(&[("local", 1)], false))] {
            let dir = tempfile::tempdir().unwrap();
            let open = || LogStore::open_with_encryption(dir.path(), policy.clone(), None);
            {
                let mut log = open().unwrap();
                append(&mut log, vec![entry(1, 1), entry(1, 2), third.clone()]).await;
            }
            // Simulate a short write of the third frame over the zero fill.
            let segment = segment_path(dir.path(), 1);
            let end = log_end(&segment);
            let file = OpenOptions::new().write(true).open(&segment).unwrap();
            file.write_all_at(&[0; 3], end - 3).unwrap();
            let before = std::fs::read(&segment).unwrap();
            let committed = dir.path().join("committed.json");
            write_json_atomic(&committed, &third.log_id, true).unwrap();
            assert!(open().is_err());
            assert_eq!(std::fs::read(&segment).unwrap(), before);
            std::fs::remove_file(committed).unwrap();
            let mut log = open().unwrap();
            assert_eq!(log.get_log_state().await.unwrap().last_log_id.map(|l| l.index), Some(2));
            append(&mut log, vec![third.clone()]).await;
            drop(log);
            let mut log = open().unwrap();
            assert_eq!(log.try_get_log_entries(..).await.unwrap().len(), 3);
        }
    }

    async fn restart_cluster(dir: &Path) -> anyhow::Result<Arc<Cluster>> {
        let opts = Options {
            data_dir: dir.to_path_buf(),
            name: "recovery".into(),
            advertise: "127.0.0.1:6443".into(),
            advertise_raft: "127.0.0.1:6444".into(),
            cluster_init: false,
            join: None,
            peer_tls: None,
        };
        let signer = crate::kube::sa_token::TokenSigner::load_or_create(None)?;
        let tls = ServerTls::load_or_create(None, &signer)?;
        Cluster::start(&opts, Arc::new(Store::open(None)?), tls.ca_pem(), "fixture", None).await
    }

    async fn snapshot_at_zero(dir: &Path) {
        let mut sm = StateMachine::open(dir, Arc::new(Store::open(None).unwrap())).unwrap();
        sm.apply([entry(1, 0)]).await.unwrap();
        sm.get_snapshot_builder().await.build_snapshot().await.unwrap();
    }

    async fn assert_replayed_through(cluster: &Cluster, expected: LogId<NodeId>) {
        // The Raft core publishes its first metrics after startup returns.
        let metrics = cluster
            .raft
            .wait(Some(std::time::Duration::from_secs(5)))
            .applied_index(Some(expected.index), "publish recovered applied log ID")
            .await
            .unwrap();
        assert_eq!(metrics.last_applied, Some(expected));
    }

    #[tokio::test]
    async fn raft_recovery_requires_verified_coverage_of_committed_index_zero() {
        let dir = tempfile::tempdir().unwrap();
        let raft = dir.path().join("raft");
        let log_dir = raft.join("log");
        let snap_dir = raft.join("snapshots");
        let mut log = LogStore::open(&log_dir).unwrap();
        append(&mut log, vec![entry(1, 0)]).await;
        drop(log);
        let segment = segment_path(&log_dir, 0);
        let file = OpenOptions::new().write(true).open(&segment).unwrap();
        file.set_len(log_end(&segment) - 1).unwrap();
        file.sync_all().unwrap();
        let before = std::fs::read(&segment).unwrap();
        let committed = log_dir.join("committed.json");
        write_json_atomic(&committed, &entry(1, 0).log_id, true).unwrap();
        let commit_bytes = std::fs::read(&committed).unwrap();

        for seed in [false, true] {
            if seed {
                StateMachine::seed(&snap_dir, &Store::open(None).unwrap(), Default::default(), None).unwrap();
            }
            let error = restart_cluster(dir.path()).await.err().expect("uncovered commit at index zero");
            assert!(format!("{error:#}").contains("missing committed entry at index 0"), "{error:#}");
            assert_eq!(std::fs::read(&segment).unwrap(), before);
            assert_eq!(std::fs::read(&committed).unwrap(), commit_bytes);
        }

        snapshot_at_zero(&snap_dir).await;
        let cluster = restart_cluster(dir.path()).await.unwrap();
        assert_replayed_through(&cluster, entry(1, 0).log_id).await;
        match std::fs::read(&segment) {
            Ok(repaired) => assert_eq!(repaired, vec![0; before.len()]),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
        }
        assert_eq!(std::fs::read(&committed).unwrap(), commit_bytes);
    }

    #[tokio::test]
    async fn raft_recovery_preserves_staging_until_committed_replay_is_contiguous() {
        let dir = tempfile::tempdir().unwrap();
        let raft = dir.path().join("raft");
        let log_dir = raft.join("log");
        let snap_dir = raft.join("snapshots");
        snapshot_at_zero(&snap_dir).await;
        let snapshot = std::fs::read_dir(&snap_dir).unwrap().next().unwrap().unwrap().path();
        let snapshot_bytes = std::fs::read(&snapshot).unwrap();
        let staged = [snap_dir.join("snap-write-A1b2C3.tmp"), snap_dir.join("snap-receive-D4e5F6.tmp")];
        for path in &staged {
            std::fs::write(path, b"staged recovery fixture").unwrap();
        }

        let mut log = LogStore::open(&log_dir).unwrap();
        append(&mut log, (1..=3).map(|i| entry(1, i)).collect()).await;
        let second = log.inner.lock().unwrap().index[&2].offset as usize;
        let third = log.inner.lock().unwrap().index[&3].offset as usize;
        drop(log);
        write_json_atomic(&log_dir.join("purged.json"), &entry(1, 0).log_id, true).unwrap();
        let segment = segment_path(&log_dir, 1);
        let complete = std::fs::read(&segment).unwrap();
        let committed = log_dir.join("committed.json");
        write_json_atomic(&committed, &entry(1, 3).log_id, true).unwrap();
        let commit_bytes = std::fs::read(&committed).unwrap();

        for (missing, bytes) in [(3, complete[..third].to_vec()), (2, [&complete[..second], &complete[third..]].concat())] {
            std::fs::write(&segment, &bytes).unwrap();
            let error = restart_cluster(dir.path()).await.err().expect("incomplete committed replay");
            assert!(format!("{error:#}").contains(&format!("missing committed entry at index {missing}")), "{error:#}");
            assert_eq!(std::fs::read(&segment).unwrap(), bytes);
            assert_eq!(std::fs::read(&committed).unwrap(), commit_bytes);
            assert_eq!(std::fs::read(&snapshot).unwrap(), snapshot_bytes);
            for path in &staged {
                assert_eq!(std::fs::read(path).unwrap(), b"staged recovery fixture");
            }
        }

        std::fs::write(&segment, &complete).unwrap();
        let cluster = restart_cluster(dir.path()).await.unwrap();
        assert_replayed_through(&cluster, entry(1, 3).log_id).await;
        assert!(staged.iter().all(|path| !path.exists()));
        assert_eq!(std::fs::read(&segment).unwrap(), complete);
        assert_eq!(std::fs::read(&snapshot).unwrap(), snapshot_bytes);
        assert_eq!(std::fs::read(&committed).unwrap(), commit_bytes);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn raft_encryption_log_preserves_ambiguous_damage_with_stale_committed_hint() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = LogStore::open(dir.path()).unwrap();
        append(&mut log, (1..=3).map(|i| entry(1, i)).collect()).await;
        let locations = log.inner.lock().unwrap().index.clone();
        drop(log);
        write_json_atomic(&dir.path().join("committed.json"), &entry(1, 1).log_id, true).unwrap();

        let segment = segment_path(dir.path(), 1);
        let original = std::fs::read(&segment).unwrap();
        let second = locations[&2];
        let third = locations[&3];
        let file = OpenOptions::new().write(true).open(&segment).unwrap();
        let crc_fault = |loc: Loc| {
            let at = (loc.offset + 4) as usize;
            (at as u64, vec![original[at] ^ 1])
        };
        for (offset, replacement) in [
            crc_fault(second),
            // A corrupt length can also make the damaged frame appear to
            // cover the later intact frame.
            (second.offset, (second.len + HEADER as u32 + third.len + 10).to_le_bytes().to_vec()),
            crc_fault(third),
        ] {
            std::fs::write(&segment, &original).unwrap();
            file.write_all_at(&replacement, offset).unwrap();
            let damaged = std::fs::read(&segment).unwrap();
            let error = LogStore::open(dir.path()).err().unwrap();
            assert!(error.to_string().contains("torn-tail repair"), "{error:#}");
            assert_eq!(std::fs::read(&segment).unwrap(), damaged);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn segments_rotate_and_purge_whole_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = LogStore::open(dir.path()).unwrap();
        append(&mut log, vec![entry(1, 1)]).await;
        // Pretend the first segment is full so the next append rotates.
        log.inner.lock().unwrap().segments.get_mut(&1).unwrap().len = SEGMENT_BYTES - 10;
        append(&mut log, vec![entry(1, 2), entry(1, 3)]).await;
        assert_eq!(log.inner.lock().unwrap().segments.len(), 2);
        log.purge(LogId::new(CommittedLeaderId::new(1, 1), 1)).await.unwrap();
        settle(&log);
        assert_eq!(log.inner.lock().unwrap().segments.keys().copied().collect::<Vec<_>>(), vec![2]);
        assert!(!segment_path(dir.path(), 1).exists());
    }
}
