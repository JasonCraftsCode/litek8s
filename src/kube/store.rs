//! Generic object store behind the Kubernetes API.
//!
//! Every object is kept in memory as compact JSON bytes (parsed on read: a
//! parsed `serde_json::Value` takes ~10x the space, which on a 1 GiB node is
//! the difference between 15 and 150 MB for a few charts' CRDs), keyed by
//! (group, resource, namespace, name), with one cluster-wide
//! `resourceVersion` counter. Each
//! mutation appends a record to an event history (for watches that resume from
//! a resourceVersion) and is broadcast to live watchers. With a data directory
//! the store is durable through an append-only write-ahead log that is
//! compacted to one record per object on startup and when it grows large;
//! nothing is rewritten in place, which matters on SD cards and slow disks.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::broadcast;

use super::encryption::{self, Encryption};

/// How many past events a watch can resume from before getting `410 Gone`
/// (clients then relist). History keeps each version as compact JSON bytes,
/// a quarter of the size of the parsed form.
const HISTORY_CAPACITY: usize = 4096;
/// ... and at most this many bytes: a burst of large objects (a chart's
/// CRDs are up to ~1 MB each) must not pin hundreds of MB.
const HISTORY_MAX_BYTES: usize = 16 << 20;
/// Live change-feed buffer. Every consumer drains it right away; one that
/// falls this far behind resyncs. Kept small because each slot pins a parsed
/// object version until it is overwritten.
const FEED_CAPACITY: usize = 256;
/// Compact the WAL once it holds this many records beyond one per object.
const WAL_COMPACT_SLACK: usize = 20_000;
/// ... or once it is this much larger than right after the last compaction
/// (records of big objects add up long before the record count does).
const WAL_COMPACT_BYTES: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ObjectKey {
    pub group: String,
    pub resource: String,
    /// Empty for cluster-scoped objects.
    pub namespace: String,
    pub name: String,
}

impl ObjectKey {
    pub fn new(group: &str, resource: &str, namespace: &str, name: &str) -> Self {
        Self {
            group: group.to_string(),
            resource: resource.to_string(),
            namespace: namespace.to_string(),
            name: name.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventType {
    Added,
    Modified,
    Deleted,
    /// A logical Event identity changed without two usable watch cursors.
    Invalidated,
}

impl EventType {
    pub fn as_str(self) -> &'static str {
        match self {
            EventType::Added => "ADDED",
            EventType::Modified => "MODIFIED",
            EventType::Deleted => "DELETED",
            EventType::Invalidated => "ERROR",
        }
    }
}

#[derive(Debug)]
pub struct WatchEvent {
    pub rv: u64,
    pub key: ObjectKey,
    pub event: EventType,
    /// An Invalidated entry carries the old and new logical objects as an
    /// array. They are serialized and charged to history like other entries.
    pub object: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreError {
    NotFound,
    AlreadyExists,
    /// The caller's resourceVersion precondition did not match.
    Conflict,
    /// A watch asked to resume from a resourceVersion older than the history.
    Gone,
    /// The etcd writer term changed before this mutation could commit.
    Fenced,
    /// A Service NodePort or healthCheckNodePort is already reserved.
    /// `None` selects `spec.healthCheckNodePort`. The same tuple is Piece 11's
    /// `StoreError::ServicePortInUse` (`spec12/11-loadbalancer-review-fixes`).
    ServicePortInUse(i64, Option<usize>),
    /// A replicated store could not commit the change (no leader, no
    /// quorum, timed out); it may or may not have been applied.
    Unavailable(String),
}

/// What a mutation does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutationKind {
    Create,
    Update,
    Delete,
}

/// Another object's resourceVersion that must still match when this
/// mutation is applied. A Scale write carries the CRD revision it read the
/// replica path from, and may carry the deciding HPA revision in
/// [`Mutation::guards`], so neither can commit underneath the write.
///
/// Older voters deserialize the log with these fields absent and ignore
/// them. They would commit the object at an index where a current voter
/// returns conflict. The leader proposes a fenced write only when every
/// member has advertised support for the checks that write uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionGuard {
    pub key: ObjectKey,
    pub rv: u64,
}

/// Revisions and the captured writer term checked with the target's own
/// resourceVersion when the mutation is applied.
#[derive(Debug, Clone, Default)]
pub struct CommitFence {
    pub guard: Option<RevisionGuard>,
    pub guards: Vec<RevisionGuard>,
    pub term: Option<u64>,
}

impl CommitFence {
    pub(crate) fn revisions(&self) -> impl Iterator<Item = &RevisionGuard> {
        self.guard.iter().chain(self.guards.iter())
    }
}

struct LocalPreconditions<'a> {
    expected_rv: Option<u64>,
    peer_revision: Option<&'a (ObjectKey, u64)>,
    absent: Option<&'a ObjectKey>,
}

/// One store mutation, self-contained: its preconditions are checked when
/// it is applied. In HA mode this is what the Raft log carries, so every
/// server applies the same mutations in the same order and assigns the same
/// resourceVersions.
///
/// Piece 14a encrypts selected object bytes. This envelope is the contract
/// that encryption has to keep:
/// - The operation, target, revision and absence checks, and writer term
///   stay outside ciphertext. Encryption wraps only `object`. WAL records
///   and snapshots describe state. A fence is checked once, at apply.
/// - A field that changes that decision is written only after every member
///   advertises a generation that applies it. An older decoder drops unknown
///   fields and would commit a different object at the same index.
/// - Encryption is a later generation with the same rule. A member that
///   cannot decrypt fails the apply. It does not store the ciphertext as the
///   object and it does not drop the wrapper.
/// - Fence checks compare resourceVersions. They do not decrypt the guarded
///   object, so a missing key does not change their outcome.
/// - `term` identifies the writer. Raft compares it with the log entry's
///   term and multi-server etcd with the writer key's modification revision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mutation {
    pub kind: MutationKind,
    pub key: ObjectKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_rv: Option<u64>,
    /// A second object must remain at this revision when the mutation commits.
    /// Baseline `9957e58` ignores this field. Propose it only when every Raft
    /// member publishes that it enforces the field. Members that
    /// understand it can reject the entry while a baseline member applies it
    /// and advances the store revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precondition: Option<(ObjectKey, u64)>,
    /// This key must be absent when the mutation commits. Same compatibility
    /// rule as `precondition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absent: Option<ObjectKey>,
    /// The object to store (create/update), as compact JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<Box<serde_json::value::RawValue>>,
    /// Checked under the same lock as `expected_rv`, before the write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<RevisionGuard>,
    /// Further revisions checked with `guard`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<RevisionGuard>,
    /// Writer term captured with the decision. Older Raft decoders ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<u64>,
}

impl Mutation {
    pub(crate) fn new(kind: MutationKind, key: ObjectKey, object: Option<Value>, expected_rv: Option<u64>) -> Result<Self, StoreError> {
        let object = object
            .map(|o| serde_json::value::to_raw_value(&o).map_err(|e| StoreError::Unavailable(format!("unencodable object: {e}"))))
            .transpose()?;
        Ok(Self { kind, key, expected_rv, precondition: None, absent: None, object, guard: None, guards: Vec::new(), term: None })
    }

    pub(crate) fn with_fence(mut self, fence: CommitFence) -> Self {
        self.guard = fence.guard;
        self.guards = fence.guards;
        self.term = fence.term;
        self
    }
}

/// Takes synchronous writes to the configured authoritative store.
/// Blocks until the committed mutation reaches the local read view.
pub trait Replicator: Send + Sync {
    fn replicate(&self, mutation: Mutation) -> Result<Value, StoreError>;
}

/// A past change, kept for watches that resume from a resourceVersion.
#[derive(Clone)]
struct HistoryEntry {
    rv: u64,
    key: Arc<ObjectKey>,
    event: EventType,
    previous_rv: Option<u64>,
    /// Shared with the object map while this is the current version.
    object: Arc<[u8]>,
}

impl HistoryEntry {
    fn at<'a>(history: &'a VecDeque<Self>, key: &ObjectKey, rv: u64) -> Option<&'a Self> {
        let first = history.partition_point(|entry| entry.rv < rv);
        history.iter().skip(first).take_while(|entry| entry.rv == rv)
            .find(|entry| entry.key.as_ref() == key)
    }

    fn to_event(&self) -> Arc<WatchEvent> {
        Arc::new(WatchEvent {
            rv: self.rv,
            key: (*self.key).clone(),
            event: self.event,
            object: serde_json::from_slice(&self.object).unwrap_or(Value::Null),
        })
    }
}

/// Unversioned plaintext WAL record. Baseline decoders accept an omitted
/// `obj` as a tombstone and ignore unknown fields; versioned archives do
/// their own checks.
#[derive(Deserialize)]
struct WalRecord {
    rv: u64,
    key: ObjectKey,
    /// `None`, JSON null, or omitted: a delete.
    #[serde(default)]
    obj: Option<Value>,
}

struct Wal {
    path: PathBuf,
    writer: File,
    encryption: Option<Arc<Encryption>>,
    write_fenced: bool,
    #[cfg(test)]
    read_only_at: Option<u64>,
    records: usize,
    bytes: u64,
    /// Size right after the last compaction.
    base_bytes: u64,
    /// A compaction writing its snapshot on another thread.
    compacting: Option<Compaction>,
    /// Keep the data directory exclusively owned across WAL replacement.
    lock: File,
}

/// A WAL compaction in progress. The snapshot is written and synced without
/// the store's lock (on a big store that took tens of milliseconds, during
/// which every request waited); appends keep going to the old file, which
/// stays complete until the snapshot replaces it, and are also kept here to
/// be appended to the snapshot when it is done.
struct Compaction {
    writer: std::thread::JoinHandle<Result<File>>,
    /// Lines appended since the snapshot was taken.
    tail: Vec<u8>,
    tail_records: usize,
    snapshot_records: usize,
}

/// Sizes the store keeps, for `/metrics`.
#[derive(Debug, Clone, Default)]
pub struct StoreStats {
    pub objects: usize,
    /// Current compact JSON and any separate API projections. History can
    /// share these buffers, so the two gauges must not be added together.
    pub object_bytes: usize,
    pub resource_version: u64,
    pub wal_records: usize,
    pub wal_bytes: u64,
    pub compactions: u64,
    pub history_entries: usize,
    pub history_bytes: usize,
    pub feed_receivers: usize,
}

pub(super) struct ApiListItem {
    /// Only paginated API lists need to copy a namespace and name.
    pub cursor: Option<(String, String)>,
    pub json: Arc<[u8]>,
}

/// An object as stored: its resourceVersion and its compact JSON.
#[derive(Clone)]
struct Stored {
    rv: u64,
    json: Arc<[u8]>,
    // Only legacy core Pods need a different wire view. Ordinary lists can
    // reuse the compact bytes for every already-defaulted object.
    api_json: Option<Arc<[u8]>>,
}

impl Stored {
    fn bytes(&self) -> usize {
        self.json.len() + self.api_json.as_ref().map_or(0, |json| json.len())
    }

    fn new(key: &ObjectKey, obj: &Value) -> Self {
        Self::with_json(key, obj, resource_version(obj).unwrap_or(0), serde_json::to_vec(obj).unwrap_or_default().into())
    }

    fn with_json(key: &ObjectKey, obj: &Value, rv: u64, json: Arc<[u8]>) -> Self {
        let api_json = if key.group.is_empty() && key.resource == "pods" && let Some(spec) = obj["spec"].as_object()
            && (super::defaults::scheduler_name_is_unset(spec.get("schedulerName")) || super::defaults::negative_grace_period(spec))
        {
            let mut defaulted = obj.clone();
            super::defaults::pod_object_fields(defaulted["spec"].as_object_mut().unwrap());
            serde_json::to_vec(&defaulted).ok().map(Arc::from)
        } else {
            None
        };
        Self { rv, json, api_json }
    }

    fn api_json(&self) -> &Arc<[u8]> {
        self.api_json.as_ref().unwrap_or(&self.json)
    }

    fn value(&self) -> Value {
        serde_json::from_slice(&self.json).unwrap_or(Value::Null)
    }
}

// Index only labeled slices, sharing the compact object bytes with the store.
// The slice name keeps reads in the same order as a namespace list.
type SliceKey = (String, String, String);
type SliceIndex = BTreeMap<SliceKey, Arc<[u8]>>;

fn slice_key(key: &ObjectKey, object: &Value) -> Option<SliceKey> {
    let service = super::service::endpoint_slice_service(object);
    (!service.is_empty()).then(|| (key.namespace.clone(), service.to_owned(), key.name.clone()))
}

fn index_slices(objects: &BTreeMap<ObjectKey, Stored>) -> SliceIndex {
    objects.range(range_start("discovery.k8s.io", "endpointslices", None)..)
        .take_while(|(key, _)| key.group == "discovery.k8s.io" && key.resource == "endpointslices")
        .filter_map(|(key, stored)| Some((slice_key(key, &stored.value())?, stored.json.clone())))
        .collect()
}

// Count owners so that deleting one duplicate from a restored or external
// snapshot never frees an address still owned by another Service.
fn index_service_ips(objects: &BTreeMap<ObjectKey, Stored>) -> Arc<HashMap<IpAddr, usize>> {
    let mut usage = HashMap::new();
    for (_, stored) in objects.range(range_start("", "services", None)..)
        .take_while(|(key, _)| key.group.is_empty() && key.resource == "services")
    {
        for ip in super::ip::service_ips(&stored.value()) {
            *usage.entry(ip).or_default() += 1;
        }
    }
    Arc::new(usage)
}

fn index_isolation(objects: &BTreeMap<ObjectKey, Stored>) -> HashSet<String> {
    objects.range(range_start("", "namespaces", None)..)
        .take_while(|(key, _)| key.group.is_empty() && key.resource == "namespaces")
        .filter(|(_, stored)| super::isolation::isolated(&stored.value()))
        .map(|(key, _)| key.name.clone()).collect()
}

struct Inner {
    isolated: HashSet<String>,
    object_bytes: usize,
    objects: BTreeMap<ObjectKey, Stored>,
    slices: SliceIndex,
    service_ips: Arc<HashMap<IpAddr, usize>>,
    rv: u64,
    external_crds_rv: u64,
    history: VecDeque<HistoryEntry>,
    /// The greatest revision no longer replayable. External revisions can
    /// skip numbers when another prefix changes.
    history_floor: u64,
    history_bytes: usize,
    wal: Option<Wal>,
    compactions: u64,
    /// The live change feed. Replaced (ending every subscription) when a
    /// snapshot replaces the whole state.
    events: broadcast::Sender<Arc<WatchEvent>>,
}

/// The metadata garbage collection reads: see [`Store::owner_infos`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OwnerInfo {
    pub uid: String,
    /// The uids of its ownerReferences.
    pub owners: Vec<String>,
    pub finalizers: Vec<String>,
    /// It has a deletionTimestamp.
    pub deleting: bool,
}

impl OwnerInfo {
    fn parse(json: &[u8]) -> Self {
        #[derive(Deserialize)]
        struct Object {
            #[serde(default)]
            metadata: Option<Meta>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Meta {
            uid: Option<String>,
            owner_references: Option<Vec<Reference>>,
            finalizers: Option<Vec<String>>,
            deletion_timestamp: Option<serde::de::IgnoredAny>,
        }
        #[derive(Deserialize)]
        struct Reference {
            uid: Option<String>,
        }
        match serde_json::from_slice::<Object>(json) {
            Ok(Object { metadata: Some(m) }) => Self {
                uid: m.uid.unwrap_or_default(),
                owners: m.owner_references.unwrap_or_default().into_iter().filter_map(|r| r.uid).collect(),
                finalizers: m.finalizers.unwrap_or_default(),
                deleting: m.deletion_timestamp.is_some(),
            },
            Ok(Object { metadata: None }) => Self::default(),
            // A shape the narrow types do not take: read it the long way.
            Err(_) => {
                let obj: Value = serde_json::from_slice(json).unwrap_or(Value::Null);
                let strings = |path: &str, field: Option<&str>| -> Vec<String> {
                    obj.pointer(path)
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(|x| field.map_or(Some(x), |f| x.get(f))).filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default()
                };
                Self {
                    uid: obj.pointer("/metadata/uid").and_then(Value::as_str).unwrap_or_default().to_string(),
                    owners: strings("/metadata/ownerReferences", Some("uid")),
                    finalizers: strings("/metadata/finalizers", None),
                    deleting: obj.pointer("/metadata/deletionTimestamp").is_some_and(|v| !v.is_null()),
                }
            }
        }
    }
}

pub struct Store {
    inner: Mutex<Inner>,
    /// Set in HA mode: mutations go through the Raft log.
    replicator: OnceLock<Arc<dyn Replicator>>,
    /// Woken on every commit (waits for a resourceVersion).
    committed: tokio::sync::Notify,
    /// Local generation of the APF configuration snapshot.
    apf_changes: tokio::sync::watch::Sender<u64>,
    pub(super) api_services: tokio::sync::watch::Sender<()>,
    pub(super) api_backends: tokio::sync::watch::Sender<()>,
    pub(super) delegated_services: Mutex<HashSet<(String,String)>>,
    pub(super) server_endpoints: tokio::sync::watch::Sender<()>,
    rbac_generation: AtomicU64,
}

pub(crate) struct ApfSnapshot {
    pub generation: u64,
    pub objects: Vec<(&'static str, Arc<[u8]>)>,
}

/// One watch subscription: the backlog to replay first, then the live feed.
pub struct Subscription {
    pub backlog: Vec<Arc<WatchEvent>>,
    pub live: broadcast::Receiver<Arc<WatchEvent>>,
}

impl Store {
    /// Open a store. `None` keeps everything in memory only.
    pub fn open(data_dir: Option<&Path>) -> Result<Self> {
        Self::open_with_encryption(data_dir, None)
    }

    /// Load the WAL policy once and compact the existing log under that policy.
    pub fn open_encrypted(data_dir: &Path, config_path: &Path) -> Result<Self> {
        Self::open_with_encryption(
            Some(data_dir),
            Some(Arc::new(Encryption::load(config_path)?)),
        )
    }

    pub(super) fn open_with_encryption(
        data_dir: Option<&Path>,
        encryption: Option<Arc<Encryption>>,
    ) -> Result<Self> {
        let (objects, rv, wal) = match data_dir {
            None => (BTreeMap::new(), 0, None),
            Some(dir) => {
                use crate::compatibility::{self, Storage};
                compatibility::check_data_dir(dir)?;
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("failed to create {}", dir.display()))?;
                super::server::restrict_private_dir(dir);
                let path = dir.join("objects.wal");
                let lock = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .mode(0o600)
                    .open(path.with_extension("wal.lock"))?;
                lock.try_lock()
                    .with_context(|| format!("lock WAL in {}", dir.display()))?;
                let (objects, rv) = match File::open(&path) {
                    Ok(file) => replay_wal(file, &path, encryption.as_deref())?,
                    Err(error) if error.kind() == ErrorKind::NotFound => (BTreeMap::new(), 0),
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("failed to open {}", path.display()));
                    }
                };
                let storage = if encryption.is_some() { Storage::WalPolicy } else { Storage::Wal };
                compatibility::record(dir, storage, false)?;
                let wal = write_compacted(path, &objects, rv, encryption, lock)?;
                compatibility::record(dir, storage, true)?;
                (objects, rv, Some(wal))
            }
        };
        let (events, _) = broadcast::channel(FEED_CAPACITY);
        Ok(Self {
            inner: Mutex::new(Inner {
                object_bytes: objects.values().map(Stored::bytes).sum(),
                isolated: index_isolation(&objects),
                slices: index_slices(&objects),
                service_ips: index_service_ips(&objects),
                objects,
                rv,
                external_crds_rv: 0,
                history: VecDeque::new(),
                history_floor: rv,
                history_bytes: 0,
                wal,
                compactions: 0,
                events,
            }),
            replicator: OnceLock::new(),
            committed: tokio::sync::Notify::new(),
            apf_changes: tokio::sync::watch::Sender::new(0),
            api_services: tokio::sync::watch::Sender::new(()),
            api_backends: tokio::sync::watch::Sender::new(()),
            delegated_services: Mutex::default(),
            server_endpoints: tokio::sync::watch::Sender::new(()),
            rbac_generation: AtomicU64::new(0),
        })
    }

    /// Send every mutation through `replicator` from now on (HA mode).
    pub fn set_replicator(&self, replicator: Arc<dyn Replicator>) {
        let _ = self.replicator.set(replicator);
    }

    pub fn is_replicated(&self) -> bool {
        self.replicator.get().is_some()
    }

    /// Objects of a WAL file (one record per line, as written by a
    /// single-server store), for moving a single server to HA.
    pub fn read_wal(path: &Path) -> Result<(Vec<(ObjectKey, Value)>, u64)> {
        let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
        let (objects, rv) = replay_wal(file, path, None)
            .context("WAL conversion requires a plaintext source; rewrite encrypted data in standalone mode first")?;
        Ok((objects.into_iter().map(|(k, o)| (k, o.value())).collect(), rv))
    }

    pub fn stats(&self) -> StoreStats {
        let inner = self.inner.lock().unwrap();
        StoreStats {
            objects: inner.objects.len(),
            object_bytes: inner.object_bytes,
            resource_version: inner.rv,
            wal_records: inner.wal.as_ref().map_or(0, |w| w.records),
            wal_bytes: inner.wal.as_ref().map_or(0, |w| w.bytes),
            compactions: inner.compactions,
            history_entries: inner.history.len(),
            history_bytes: inner.history_bytes,
            feed_receivers: inner.events.receiver_count(),
        }
    }

    pub(super) fn write_ready(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.wal.as_ref().is_none_or(|wal| !wal.write_fenced)
    }

    #[cfg(test)]
    pub(super) fn make_wal_appender_read_only(&self) {
        self.make_wal_appender_read_only_at(self.current_rv() + 1);
    }

    #[cfg(test)]
    pub(super) fn make_wal_appender_read_only_at(&self, rv: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.wal.as_mut().unwrap().read_only_at = Some(rv);
    }

    pub(super) fn rbac_generation(&self) -> u64 {
        self.rbac_generation.load(Ordering::Acquire)
    }

    pub fn current_rv(&self) -> u64 {
        self.inner.lock().unwrap().rv
    }

    pub(crate) fn external_crds_rv(&self) -> u64 {
        self.inner.lock().unwrap().external_crds_rv
    }

    pub(crate) fn bookmark_progress(&self, live: &broadcast::Receiver<Arc<WatchEvent>>) -> Result<Option<u64>, StoreError> {
        let inner = self.inner.lock().unwrap();
        if live.is_closed() {
            return Err(StoreError::Gone);
        }
        Ok(live.is_empty().then_some(inner.rv))
    }

    pub fn get(&self, key: &ObjectKey) -> Option<Value> {
        // Copy the bytes out, parse outside the lock.
        let json = self.inner.lock().unwrap().objects.get(key).map(|s| s.json.clone());
        json.map(|j| serde_json::from_slice(&j).unwrap_or(Value::Null))
    }

    /// Read both Event keys at one store revision. The envelope revision
    /// lets callers detect a legacy object with missing metadata.
    pub(crate) fn event_pair(
        &self,
        key: &ObjectKey,
        peer: &ObjectKey,
    ) -> (Option<(u64, Value)>, Option<(u64, Value)>) {
        let (own, other) = {
            let inner = self.inner.lock().unwrap();
            let entry = |key| inner.objects.get(key).map(|entry| (entry.rv, entry.json.clone()));
            (entry(key), entry(peer))
        };
        let decode = |entry: Option<(u64, Arc<[u8]>)>| {
            entry.map(|(rv, json)| (rv, serde_json::from_slice(&json).unwrap_or(Value::Null)))
        };
        (decode(own), decode(other))
    }

    pub(crate) fn list_events(&self, group: &str, namespace: Option<&str>) -> (Vec<Value>, u64) {
        let (pairs, rv) = self.raw_event_snapshot(group, namespace);
        (pairs.filter_map(|pair| super::events::logical_raw(group, pair)).collect(), rv)
    }

    /// Capture both Event groups at the same revision. Pair their ordered
    /// rows lazily so a watch can yield during merging and decoding.
    pub(super) fn raw_event_snapshot(
        &self, group: &str, namespace: Option<&str>,
    ) -> (impl Iterator<Item = super::events::RawPair> + use<>, u64) {
        let (mut own, mut peer, rv) = {
            let inner = self.inner.lock().unwrap();
            let entries = |group: &str| {
                inner.objects.range(range_start(group, "events", namespace)..)
                    .take_while(|(k, _)| k.group == group && k.resource == "events" && namespace.is_none_or(|ns| k.namespace == ns))
                    .map(|(key, entry)| ((key.namespace.clone(), key.name.clone()), entry.json.clone()))
                    .collect::<Vec<_>>().into_iter().peekable()
            };
            let other = super::events::other_group(group, "events").unwrap();
            (entries(group), entries(other), inner.rv)
        };
        let pairs = std::iter::from_fn(move || {
            use std::cmp::Ordering;
            let order = match (own.peek(), peer.peek()) {
                (Some((a, _)), Some((b, _))) => a.cmp(b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => return None,
            };
            let a = (order != Ordering::Greater).then(|| own.next().unwrap().1);
            let b = (order != Ordering::Less).then(|| peer.next().unwrap().1);
            Some([a, b])
        });
        (pairs, rv)
    }

    /// The version of `key` written at `rv`, while the object or the history
    /// still has it (a deduplicated retry's answer).
    pub fn lookup_version(&self, key: &ObjectKey, rv: u64) -> Option<Value> {
        let json = {
            let inner = self.inner.lock().unwrap();
            if let Some(stored) = inner.objects.get(key).filter(|s| s.rv == rv) {
                Some(stored.json.clone())
            } else {
                HistoryEntry::at(&inner.history, key, rv).map(|entry| entry.object.clone())
            }
        };
        json.map(|j| serde_json::from_slice(&j).unwrap_or(Value::Null))
    }

    /// The object before this event, if its version is still in history.
    pub(crate) fn previous_object(&self, event: &WatchEvent) -> Option<Value> {
        let json = {
            let inner = self.inner.lock().unwrap();
            let entry = HistoryEntry::at(&inner.history, &event.key, event.rv)?;
            HistoryEntry::at(&inner.history, &event.key, entry.previous_rv?)?.object.clone()
        };
        serde_json::from_slice(&json).ok()
    }

    /// An object's resourceVersion, without copying the object.
    pub fn resource_version_of(&self, key: &ObjectKey) -> Option<u64> {
        self.inner.lock().unwrap().objects.get(key).map(|s| s.rv)
    }

    /// Oldest retained revision known to belong to this key's current
    /// incarnation. A snapshot or history eviction raises the lower bound.
    pub(super) fn incarnation_floor(&self, key: &ObjectKey) -> Option<u64> {
        let inner = self.inner.lock().unwrap();
        inner.objects.get(key)?;
        Some(inner.history.iter().rev()
            .find(|entry| entry.key.as_ref() == key && entry.event == EventType::Added)
            .map_or(inner.history_floor, |entry| entry.rv.max(inner.history_floor)))
    }

    pub(crate) fn deletion_revision(&self, key: &ObjectKey, after: u64, through: u64) -> Option<u64> {
        self.inner.lock().unwrap().history.iter()
            .rev()
            .take_while(|event| event.rv > after)
            .find(|event| event.rv <= through && event.key.as_ref() == key && event.event == EventType::Deleted)
            .map(|event| event.rv)
    }

    pub(crate) fn apf_generation(&self) -> u64 {
        *self.apf_changes.borrow()
    }

    pub(crate) fn apf_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.apf_changes.subscribe()
    }

    /// Take both admission resource kinds from the same store revision.
    pub(crate) fn apf_snapshot(&self) -> ApfSnapshot {
        let inner = self.inner.lock().unwrap();
        let group = super::apf::GROUP;
        let objects = inner.objects.range(range_start(group, "", None)..)
            .take_while(|(key, _)| key.group == group)
            .filter_map(|(key, object)| {
                let kind = match key.resource.as_str() {
                    "flowschemas" => "FlowSchema",
                    "prioritylevelconfigurations" => "PriorityLevelConfiguration",
                    _ => return None,
                };
                Some((kind, object.json.clone()))
            })
            .collect();
        ApfSnapshot { generation: self.apf_generation(), objects }
    }

    /// Read a Pod's input and the objects that authorize access at one revision.
    pub(crate) fn pod_input_snapshot(
        &self, input: &ObjectKey, node: &ObjectKey, pod: Option<&ObjectKey>, credential: Option<&RevisionGuard>,
    ) -> Option<(Option<Value>, Option<Value>, impl Iterator<Item = Value>)> {
        let (input, node, pods) = {
            let inner = self.inner.lock().unwrap();
            if credential.is_some_and(|credential| inner.objects.get(&credential.key).map(|object| object.rv) != Some(credential.rv)) {
                return None;
            }
            let get = |key| inner.objects.get(key).map(|object| object.json.clone());
            let pods: Vec<_> = if let Some(key) = pod {
                get(key).into_iter().collect()
            } else {
                inner.objects.range(range_start("", "pods", Some(&input.namespace))..)
                    .take_while(|(key, _)| key.group.is_empty() && key.resource == "pods" && key.namespace == input.namespace)
                    .map(|(_, object)| object.json.clone()).collect()
            };
            (get(input), get(node), pods)
        };
        let parse = |bytes: Arc<[u8]>| serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Some((input.map(parse), node.map(parse), pods.into_iter().map(parse)))
    }

    pub(super) fn service_slices(&self, namespace: &str, service: &str) -> Vec<Value> {
        let start = (namespace.to_owned(), service.to_owned(), String::new());
        let slices: Vec<_> = self.inner.lock().unwrap().slices.range(start..)
            .take_while(|((ns, svc, _), _)| ns == namespace && svc == service)
            .map(|(_, bytes)| bytes.clone()).collect();
        slices.into_iter().map(|bytes| serde_json::from_slice(&bytes).unwrap_or(Value::Null)).collect()
    }

    /// All objects of one resource, optionally restricted to a namespace, in
    /// key order, plus the resourceVersion the snapshot was taken at.
    pub fn list(&self, group: &str, resource: &str, namespace: Option<&str>) -> (Vec<Value>, u64) {
        let (values, rv) = self.values(group, resource, namespace);
        (values.collect(), rv)
    }

    /// Snapshot shared bytes under the lock. Decode one object at a time so
    /// searches can stop early and filters only retain matching objects.
    pub(super) fn values(&self, group: &str, resource: &str, namespace: Option<&str>) -> (impl Iterator<Item = Value> + use<>, u64) {
        let (items, rv) = self.list_serialized(group, resource, namespace, |(_, stored)| stored.json.clone());
        (items.into_iter().map(|bytes| serde_json::from_slice(&bytes).unwrap_or(Value::Null)), rv)
    }

    pub(super) fn any(&self, group: &str, resource: &str, namespace: Option<&str>, mut matches: impl FnMut(&Value) -> bool) -> bool {
        self.values(group, resource, namespace).0.any(|object| matches(&object))
    }

    /// Snapshot the allocation set without decoding every Service or holding
    /// the store mutex while searching for a free address.
    pub(super) fn service_ip_usage(&self) -> Arc<HashMap<IpAddr, usize>> {
        self.inner.lock().unwrap().service_ips.clone()
    }

    /// None checks a cluster-wide request. Never scan or decode every
    /// Namespace to authorize a list or deliver a watch event.
    pub(super) fn isolated(&self, namespace: Option<&str>) -> bool {
        let inner = self.inner.lock().unwrap();
        namespace.map_or_else(|| !inner.isolated.is_empty(), |ns| inner.isolated.contains(ns))
    }

    pub(super) fn has_resource_in_namespace(&self, group: &str, resource: &str, namespace: &str) -> bool {
        self.inner.lock().unwrap().objects
            .range(range_start(group, resource, Some(namespace))..)
            .next()
            .is_some_and(|(key, _)| key.group == group && key.resource == resource && key.namespace == namespace)
    }

    /// Like [`Store::list`], without parsing: each object's key and its
    /// stored compact JSON, for callers that send the bytes on as they are.
    pub fn list_raw(&self, group: &str, resource: &str, namespace: Option<&str>) -> (Vec<(ObjectKey, Arc<[u8]>)>, u64) {
        self.list_serialized(group, resource, namespace, |(key, stored)| (key.clone(), stored.json.clone()))
    }

    pub(super) fn list_raw_for_api(&self, group: &str, resource: &str, namespace: Option<&str>, with_cursors: bool) -> (Vec<ApiListItem>, u64) {
        self.list_serialized(group, resource, namespace, |(key, stored)| ApiListItem {
            cursor: with_cursors.then(|| (key.namespace.clone(), key.name.clone())),
            json: stored.api_json().clone(),
        })
    }

    fn list_serialized<T>(&self, group: &str, resource: &str, namespace: Option<&str>, project: impl FnMut((&ObjectKey, &Stored)) -> T) -> (Vec<T>, u64) {
        let inner = self.inner.lock().unwrap();
        let items = inner
            .objects
            .range(range_start(group, resource, namespace)..)
            .take_while(|(k, _)| k.group == group && k.resource == resource && namespace.is_none_or(|ns| k.namespace == ns))
            .map(project)
            .collect();
        (items, inner.rv)
    }

    /// Like [`Store::get`], without parsing.
    pub fn get_raw(&self, key: &ObjectKey) -> Option<Arc<[u8]>> {
        self.inner.lock().unwrap().objects.get(key).map(|s| s.json.clone())
    }

    /// A name-filtered LIST must pair its result (including absence) with
    /// the very same revision, or a subsequent WATCH can miss a write.
    pub(super) fn list_one(&self, key: &ObjectKey, api_view: bool) -> (Option<Arc<[u8]>>, u64) {
        let inner = self.inner.lock().unwrap();
        let bytes = inner.objects.get(key).map(|stored| {
            if api_view { stored.api_json().clone() } else { stored.json.clone() }
        });
        (bytes, inner.rv)
    }

    pub(super) fn get_guarded(&self, key: &ObjectKey, guard: &RevisionGuard) -> Option<Value> {
        let bytes = {
            let inner = self.inner.lock().unwrap();
            if inner.objects.get(&guard.key)?.rv != guard.rv {
                return None;
            }
            inner.objects.get(key)?.json.clone()
        };
        serde_json::from_slice(&bytes).ok()
    }

    /// Snapshot the requested keys and check the guards at one store revision.
    pub(crate) fn guarded_snapshot<'a, const N: usize>(
        &self, keys: [ObjectKey; N], guards: impl Iterator<Item = &'a RevisionGuard>,
    ) -> Option<[Option<Value>; N]> {
        let objects = {
            let inner = self.inner.lock().unwrap();
            if !guards_hold(&inner, guards) {
                return None;
            }
            keys.map(|key| inner.objects.get(&key).map(|stored| stored.json.clone()))
        };
        Some(objects.map(|object| object.and_then(|bytes| serde_json::from_slice(&bytes).ok())))
    }

    /// Every key in a namespace, across all resources (namespace deletion).
    pub fn keys_in_namespace(&self, namespace: &str) -> Vec<ObjectKey> {
        let inner = self.inner.lock().unwrap();
        inner
            .objects
            .keys()
            .filter(|k| k.namespace == namespace)
            .cloned()
            .collect()
    }

    /// Every object in a namespace (`""`: cluster-scoped ones), any resource.
    pub fn objects_in_namespace(&self, namespace: &str) -> Vec<(ObjectKey, Value)> {
        // Copy the bytes out, parse outside the lock.
        let found: Vec<(ObjectKey, Arc<[u8]>)> = {
            let inner = self.inner.lock().unwrap();
            inner.objects.iter().filter(|(k, _)| k.namespace == namespace).map(|(k, v)| (k.clone(), v.json.clone())).collect()
        };
        found.into_iter().map(|(k, j)| (k, serde_json::from_slice(&j).unwrap_or(Value::Null))).collect()
    }

    /// What garbage collection reads of every object in `namespaces`:
    /// copied out under the lock, parsed outside it, and only the fields it
    /// needs, so a resync over 100,000 objects does not build them all.
    pub fn owner_infos(&self, namespaces: &HashSet<String>) -> Vec<(ObjectKey, OwnerInfo)> {
        let found: Vec<(ObjectKey, Arc<[u8]>)> = {
            let inner = self.inner.lock().unwrap();
            inner.objects.iter().filter(|(k, _)| namespaces.contains(&k.namespace)).map(|(k, v)| (k.clone(), v.json.clone())).collect()
        };
        found.into_iter().map(|(k, j)| (k, OwnerInfo::parse(&j))).collect()
    }

    pub fn keys_of_resource(&self, group: &str, resource: &str) -> Vec<ObjectKey> {
        let inner = self.inner.lock().unwrap();
        inner
            .objects
            .range(range_start(group, resource, None)..)
            .take_while(|(k, _)| k.group == group && k.resource == resource)
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Validate the requested ports and report whether the write acquires any.
    pub(super) fn check_service_ports(&self, key: &ObjectKey, object: &Value) -> Result<bool, StoreError> {
        check_service_ports(&self.inner.lock().unwrap(), key, Some(object))
    }

    /// Check a replicated write against one allocation snapshot. A create
    /// cannot use the existing object's allocation even if it is soon deleted.
    pub(super) fn check_service_write_ports(&self, mutation: &Mutation, object: &Value) -> Result<bool, StoreError> {
        let inner = self.inner.lock().unwrap();
        if mutation.kind == MutationKind::Create && inner.objects.contains_key(&mutation.key) {
            return Err(StoreError::AlreadyExists);
        }
        check_service_ports(&inner, &mutation.key, Some(object))
    }

    pub fn create(&self, key: ObjectKey, object: Value) -> Result<Value, StoreError> {
        self.create_fenced(key, object, CommitFence::default())
    }

    pub(crate) fn create_fenced(&self, key: ObjectKey, object: Value, fence: CommitFence) -> Result<Value, StoreError> {
        self.mutate_fenced(MutationKind::Create, key, Some(object), None, fence, None)
    }

    #[cfg(test)]
    pub(crate) fn create_checked(
        &self, key: ObjectKey, object: Value, precondition: Option<(ObjectKey, u64)>,
    ) -> Result<Value, StoreError> {
        self.mutate(MutationKind::Create, key, Some(object), None, precondition)
    }

    /// Replace an object. `expected_rv` is the caller's resourceVersion
    /// precondition; `None` means an unconditional update.
    pub fn update(
        &self,
        key: ObjectKey,
        object: Value,
        expected_rv: Option<u64>,
    ) -> Result<Value, StoreError> {
        self.update_fenced(key, object, expected_rv, CommitFence::default())
    }

    /// [`Self::update`] that also requires `guard` to still be at `guard.rv`.
    pub fn update_guarded(
        &self,
        key: ObjectKey,
        object: Value,
        expected_rv: Option<u64>,
        guard: RevisionGuard,
    ) -> Result<Value, StoreError> {
        self.update_fenced(key, object, expected_rv, CommitFence { guard: Some(guard), ..CommitFence::default() })
    }

    /// [`Self::update`] that checks every revision in `fence` at apply time.
    /// The replicated backend enforces any captured writer term.
    pub fn update_fenced(
        &self,
        key: ObjectKey,
        object: Value,
        expected_rv: Option<u64>,
        fence: CommitFence,
    ) -> Result<Value, StoreError> {
        self.mutate_fenced(MutationKind::Update, key, Some(object), expected_rv, fence, None)
    }

    pub fn delete(&self, key: &ObjectKey, expected_rv: Option<u64>) -> Result<Value, StoreError> {
        self.delete_fenced(key, expected_rv, CommitFence::default())
    }

    pub(crate) fn delete_fenced(&self, key: &ObjectKey, expected_rv: Option<u64>, fence: CommitFence) -> Result<Value, StoreError> {
        self.mutate_fenced(MutationKind::Delete, key.clone(), None, expected_rv, fence, None)
    }

    pub(crate) fn mutate(
        &self, kind: MutationKind, key: ObjectKey, object: Option<Value>, expected_rv: Option<u64>,
        precondition: Option<(ObjectKey, u64)>,
    ) -> Result<Value, StoreError> {
        self.mutate_fenced(kind, key, object, expected_rv, CommitFence::default(), precondition)
    }

    fn mutate_fenced(
        &self,
        kind: MutationKind,
        key: ObjectKey,
        object: Option<Value>,
        expected_rv: Option<u64>,
        fence: CommitFence,
        precondition: Option<(ObjectKey, u64)>,
    ) -> Result<Value, StoreError> {
        match self.replicator.get() {
            Some(replicator) => {
                let mut mutation = Mutation::new(kind, key, object, expected_rv)?.with_fence(fence);
                mutation.precondition = precondition;
                replicator.replicate(mutation)
            }
            None => self.apply_local(kind, key, object, fence.revisions(), LocalPreconditions {
                expected_rv,
                peer_revision: precondition.as_ref(),
                absent: None,
            }, true),
        }
    }

    /// Commit a prepared mutation with all of its checks.
    pub(crate) fn commit_mutation(&self, mutation: Mutation) -> Result<Value, StoreError> {
        match self.replicator.get() {
            Some(replicator) => replicator.replicate(mutation),
            None => self.apply_mutation(&mutation, true),
        }
    }

    /// Apply a replicated mutation (the state machine's side of
    /// [`Replicator`]). Deterministic: the same mutations in the same order
    /// give the same objects and resourceVersions on every server.
    pub fn apply(&self, mutation: &Mutation) -> Result<Value, StoreError> {
        // Raft replay keeps ports a committed record already stored.
        self.apply_mutation(mutation, false)
    }

    fn apply_mutation(&self, mutation: &Mutation, check_ports: bool) -> Result<Value, StoreError> {
        let object = match &mutation.object {
            Some(raw) => Some(serde_json::from_str(raw.get()).unwrap_or(Value::Null)),
            None => None,
        };
        self.apply_local(
            mutation.kind, mutation.key.clone(), object,
            mutation.guard.iter().chain(&mutation.guards),
            LocalPreconditions {
                expected_rv: mutation.expected_rv,
                peer_revision: mutation.precondition.as_ref(),
                absent: mutation.absent.as_ref(),
            },
            check_ports,
        )
    }

    fn apply_local<'a>(
        &self,
        kind: MutationKind,
        key: ObjectKey,
        object: Option<Value>,
        guards: impl Iterator<Item = &'a RevisionGuard>,
        LocalPreconditions { expected_rv, peer_revision, absent }: LocalPreconditions<'_>,
        check_ports: bool,
    ) -> Result<Value, StoreError> {
        let mut inner = self.inner.lock().unwrap();
        if let Some((other, rv)) = peer_revision
            && inner.objects.get(other).map(|stored| stored.rv) != Some(*rv)
        {
            return Err(StoreError::Conflict);
        }
        if let Some(absent) = absent
            && inner.objects.contains_key(absent)
        {
            return Err(StoreError::Conflict);
        }
        let result = match kind {
            MutationKind::Create => {
                if inner.objects.contains_key(&key) {
                    return Err(StoreError::AlreadyExists);
                }
                if !guards_hold(&inner, guards) {
                    return Err(StoreError::Conflict);
                }
                if check_ports {
                    check_service_ports(&inner, &key, object.as_ref())?;
                }
                self.commit(&mut inner, key, Some(object.unwrap_or(Value::Null)), EventType::Added)
            }
            MutationKind::Update | MutationKind::Delete => {
                let Some(current) = inner.objects.get(&key) else {
                    return Err(StoreError::NotFound);
                };
                if expected_rv.is_some_and(|expected| current.rv != expected) || !guards_hold(&inner, guards) {
                    return Err(StoreError::Conflict);
                }
                if kind == MutationKind::Update {
                    if check_ports {
                        check_service_ports(&inner, &key, object.as_ref())?;
                    }
                    self.commit(&mut inner, key, Some(object.unwrap_or(Value::Null)), EventType::Modified)
                } else {
                    self.commit(&mut inner, key, None, EventType::Deleted)
                }
            }
        }?;
        drop(inner);
        self.committed.notify_waiters();
        Ok(result)
    }

    /// Wait until the store has reached resourceVersion `rv` (a replica
    /// catching up), for at most `timeout`. Returns whether it did.
    pub async fn wait_for_rv(&self, rv: u64, timeout: std::time::Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.committed.notified();
            if self.current_rv() >= rv {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.current_rv() >= rv;
            }
        }
    }

    /// The whole state, for a snapshot: every object's key, resourceVersion
    /// and JSON (shared, not copied), and the store's resourceVersion.
    pub fn export(&self) -> (Vec<(ObjectKey, u64, Arc<[u8]>)>, u64) {
        let inner = self.inner.lock().unwrap();
        (inner.objects.iter().map(|(k, v)| (k.clone(), v.rv, v.json.clone())).collect(), inner.rv)
    }

    /// Replace the whole state (a snapshot was installed). The history is
    /// dropped and every live subscription ends: watchers resume from a
    /// resourceVersion the history no longer has, get `410 Gone` and re-list.
    pub fn restore(&self, objects: Vec<(ObjectKey, Value)>, rv: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.objects = objects.into_iter().map(|(k, v)| {
            let stored = Stored::new(&k, &v);
            (k, stored)
        }).collect();
        inner.object_bytes = inner.objects.values().map(Stored::bytes).sum();
        inner.isolated = index_isolation(&inner.objects);
        inner.slices = index_slices(&inner.objects);
        inner.service_ips = index_service_ips(&inner.objects);
        inner.rv = rv;
        inner.external_crds_rv = rv;
        inner.history.clear();
        inner.history_floor = rv;
        inner.history_bytes = 0;
        inner.events = broadcast::channel(FEED_CAPACITY).0;
        self.api_services.send_replace(());
        self.api_backends.send_replace(());
        self.server_endpoints.send_replace(());
        self.apf_changes.send_modify(|generation| *generation += 1);
        self.rbac_generation.fetch_add(1, Ordering::Release);
        drop(inner);
        self.committed.notify_waiters();
    }

    /// Subscribe to changes after `since`. With `None`, only future events are
    /// delivered (the caller sends its own initial list). Taken under the store
    /// lock, so no event can fall between the backlog and the live feed.
    pub fn subscribe(&self, since: Option<u64>) -> Result<Subscription, StoreError> {
        self.subscribe_for(since, |_| true)
    }

    /// [`subscribe`](Self::subscribe) with a backlog of only the events for
    /// keys `wanted` accepts (a watch replays one resource, not the whole
    /// history; the live feed is unfiltered).
    pub fn subscribe_for(&self, since: Option<u64>, wanted: impl Fn(&ObjectKey) -> bool) -> Result<Subscription, StoreError> {
        let (live, entries) = {
            let inner = self.inner.lock().unwrap();
            let live = inner.events.subscribe();
            let entries: Vec<HistoryEntry> = match since {
                None => Vec::new(),
                Some(rv) if rv >= inner.rv => Vec::new(),
                Some(rv) => {
                    if rv < inner.history_floor {
                        return Err(StoreError::Gone);
                    }
                    inner.history.iter().filter(|e| e.rv > rv && wanted(&e.key)).cloned().collect()
                }
            };
            (live, entries)
        };
        // Parsed outside the lock.
        let backlog = entries.iter().map(HistoryEntry::to_event).collect();
        Ok(Subscription { backlog, live })
    }

    /// Apply one mutation: bump the resourceVersion, stamp it on the object,
    /// log it, record it in the history and broadcast it. Returns the object
    /// as stored (for a delete, the last state with the delete's rv).
    fn commit(
        &self,
        inner: &mut Inner,
        key: ObjectKey,
        object: Option<Value>,
        event: EventType,
    ) -> Result<Value, StoreError> {
        let rv = inner.rv + 1;
        let Some(peer) = super::events::peer(&key) else {
            return self.commit_at(inner, key, object, event, rv);
        };
        let before = Self::event_rows(inner, &key, &peer);
        let stored = self.commit_at(inner, key.clone(), object, event, rv)?;
        let after = Self::event_rows(inner, &key, &peer);
        Self::publish_logical_events(inner, rv, Self::logical_event_changes(&key, before, after, rv));
        Ok(stored)
    }

    /// Apply ordered external watch changes. Several keys can change at the
    /// same revision. Publish the entire batch before readers can observe it.
    pub(crate) fn apply_external(&self, changes: Vec<(ObjectKey, Option<Value>, u64)>) {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.rv;
        let mut changes = changes.into_iter().filter(|(_, _, rv)| *rv > before).peekable();
        while let Some((_, _, revision)) = changes.peek() {
            let revision = *revision;
            let mut event_rows = BTreeMap::new();
            while let Some((key, object, rv)) = changes.next_if(|(_, _, rv)| *rv == revision) {
                if let Some(peer) = super::events::peer(&key) {
                    // Use the core key to capture this pair only once per revision.
                    let (core, alternate) = if key.group.is_empty() {
                        (key.clone(), peer)
                    } else {
                        (peer, key.clone())
                    };
                    event_rows.entry((core, alternate)).or_insert_with_key(|(core, alternate)| {
                        Self::event_rows(&inner, core, alternate)
                    });
                }
                let event = if object.is_none() {
                    EventType::Deleted
                } else if inner.objects.contains_key(&key) {
                    EventType::Modified
                } else {
                    EventType::Added
                };
                if key.group == "apiextensions.k8s.io" && key.resource == "customresourcedefinitions" {
                    inner.external_crds_rv = rv;
                }
                self.commit_at(&mut inner, key, object, event, rv).expect("external read view has no WAL");
            }
            let mut logical = Vec::new();
            for ((core, alternate), before) in event_rows {
                let after = Self::event_rows(&inner, &core, &alternate);
                logical.extend(Self::logical_event_changes(&core, before, after, revision));
            }
            // A client must receive the relist signal before any other Event
            // in its watch can advertise this batch's revision.
            logical.sort_by_key(|(_, event, _)| *event != EventType::Invalidated);
            Self::publish_logical_events(&mut inner, revision, logical);
        }
        let advanced = inner.rv > before;
        drop(inner);
        if advanced {
            self.committed.notify_waiters();
        }
    }

    /// A watch progress response certifies that unseen revisions in this
    /// range did not modify the watched prefix.
    pub(crate) fn external_progress(&self, rv: u64) {
        let mut inner = self.inner.lock().unwrap();
        if rv > inner.rv {
            inner.rv = rv;
            drop(inner);
            self.committed.notify_waiters();
        }
    }

    fn commit_at(&self, inner: &mut Inner, key: ObjectKey, object: Option<Value>, event: EventType, rv: u64) -> Result<Value, StoreError> {
        let mut stored = match object {
            Some(obj) => obj,
            None => inner.objects.get(&key).map(Stored::value).unwrap_or(Value::Null),
        };
        if let Some(meta) = stored.get_mut("metadata").and_then(Value::as_object_mut) {
            meta.insert("resourceVersion".into(), Value::String(rv.to_string()));
        }
        // Serialized once: the object map, the history and the WAL share it.
        let json: Arc<[u8]> = serde_json::to_vec(&stored).unwrap_or_default().into();
        if let Some(wal) = inner.wal.as_mut() {
            wal.append(rv, &key, (event != EventType::Deleted).then_some(&json[..]))?;
        }
        inner.rv = rv;
        if key.group == "discovery.k8s.io" && key.resource == "endpointslices" {
            let label = slice_key(&key, &stored);
            if event == EventType::Deleted {
                if let Some(label) = label {
                    inner.slices.remove(&label);
                }
            } else {
                // Only a label change needs the previous object's decoded value.
                let replaced = label.is_some_and(|label| inner.slices.insert(label, json.clone()).is_some());
                if !replaced && event == EventType::Modified
                    && let Some(old) = inner.objects.get(&key).and_then(|old| slice_key(&key, &old.value()))
                {
                    inner.slices.remove(&old);
                }
            }
        }
        let previous = if event == EventType::Deleted {
            inner.objects.remove(&key)
        } else {
            let current = Stored::with_json(&key, &stored, rv, json.clone());
            inner.object_bytes += current.bytes();
            inner.objects.insert(key.clone(), current)
        };
        if key.group.is_empty() && key.resource == "services" {
            let usage = Arc::make_mut(&mut inner.service_ips);
            if let Some(old) = &previous {
                for ip in super::ip::service_ips(&old.value()) {
                    if let Some(count) = usage.get_mut(&ip) {
                        *count -= 1;
                        if *count == 0 {
                            usage.remove(&ip);
                        }
                    }
                }
            }
            if event != EventType::Deleted {
                for ip in super::ip::service_ips(&stored) {
                    *usage.entry(ip).or_default() += 1;
                }
            }
        }
        match (key.group.as_str(), key.resource.as_str()) {
            ("apiregistration.k8s.io", "apiservices") => {
                if event != EventType::Modified || previous.as_ref().is_none_or(|old| {
                    let old = old.value();
                    old["spec"] != stored["spec"] || old["metadata"]["uid"] != stored["metadata"]["uid"]
                }) {
                    self.api_services.send_replace(());
                }
            }
            ("", "services" | "endpoints") | ("discovery.k8s.io", "endpointslices") => {
                if self.api_backends.receiver_count() != 0 {
                    let services = self.delegated_services.lock().unwrap();
                    let referenced = |name: &str| services.contains(&(key.namespace.clone(), name.to_owned()));
                    let relevant = if key.resource == "endpointslices" {
                        referenced(super::service::endpoint_slice_service(&stored))
                            || previous.as_ref().is_some_and(|old| referenced(super::service::endpoint_slice_service(&old.value())))
                    } else {
                        referenced(&key.name)
                    };
                    if relevant { self.api_backends.send_replace(()); }
                }
                if key.namespace == "default" && key.name == "kubernetes" {
                    self.server_endpoints.send_replace(());
                }
            }
            ("coordination.k8s.io", "leases") if key.namespace == "kube-system"
                && key.name.starts_with(super::server::SERVER_LEASE_PREFIX) => {
                self.server_endpoints.send_replace(());
            }
            _ => {}
        }
        let previous_rv = previous.and_then(|old| {
            inner.object_bytes -= old.bytes();
            (event != EventType::Deleted).then_some(old.rv)
        });
        if key.group.is_empty() && key.resource == "namespaces" {
            if event != EventType::Deleted && super::isolation::isolated(&stored) {
                inner.isolated.insert(key.name.clone());
            } else {
                inner.isolated.remove(&key.name);
            }
        }
        if key.group == super::apf::GROUP {
            self.apf_changes.send_modify(|generation| *generation += 1);
        }
        if key.group == super::rbac::GROUP {
            self.rbac_generation.fetch_add(1, Ordering::Release);
        }

        let object_count = inner.objects.len();
        if let Some(wal) = inner.wal.as_mut() {
            if let Some(compaction) = wal.compacting.as_ref() {
                if compaction.writer.is_finished() && wal.finish_compaction() {
                    inner.compactions += 1;
                }
            } else if wal.records > object_count + WAL_COMPACT_SLACK || wal.bytes > wal.base_bytes + WAL_COMPACT_BYTES.max(wal.base_bytes * 2) {
                // Under the lock only the snapshot's entries are taken (keys
                // and shared pointers to the stored bytes).
                let entries: Vec<(ObjectKey, u64, Arc<[u8]>)> =
                    inner.objects.iter().map(|(k, v)| (k.clone(), v.rv, v.json.clone())).collect();
                let tmp = wal.path.with_extension("wal.tmp");
                let encryption = wal.encryption.clone();
                let snapshot_records = entries.len();
                let spawned = std::thread::Builder::new().name("wal-compact".into()).spawn(move || {
                    write_snapshot(&tmp, entries.iter().map(|(k, rv, json)| (k, *rv, &json[..])), rv, encryption.as_deref())
                });
                match spawned {
                    Ok(writer) => wal.compacting = Some(Compaction { writer, tail: Vec::new(), tail_records: 0, snapshot_records }),
                    Err(error) => eprintln!("apiserver: WAL compaction failed: {error}"),
                }
            }
        }

        Self::publish(inner, key, event, rv, previous_rv, &stored, json);
        Ok(stored)
    }

    fn publish(inner: &mut Inner, key: ObjectKey, event: EventType, rv: u64, previous_rv: Option<u64>, object: &Value, json: Arc<[u8]>) {
        // Evict before pushing. Pushing a 4097th entry would double the
        // deque's allocation permanently, even for a short burst of writes.
        while inner.history.len() >= HISTORY_CAPACITY || inner.history_bytes + json.len() > HISTORY_MAX_BYTES {
            let Some(old) = inner.history.pop_front() else { break };
            inner.history_bytes -= old.object.len();
            inner.history_floor = old.rv;
        }
        if json.len() > HISTORY_MAX_BYTES {
            inner.history_floor = rv;
        } else {
            // Normally each revision occupies one slot. External batches,
            // skipped revisions and logical Events can invalidate the hint.
            // Only share an exact match, with no scan or extra key cache.
            let shared = previous_rv.and_then(|prev| {
                let distance = usize::try_from(rv.checked_sub(prev)?).ok()?;
                let prior = inner.history.get(inner.history.len().checked_sub(distance)?)?;
                (prior.rv == prev && prior.key.as_ref() == &key).then(|| prior.key.clone())
            });
            inner.history_bytes += json.len();
            inner.history.push_back(HistoryEntry {
                rv, key: shared.unwrap_or_else(|| Arc::new(key.clone())), event, previous_rv, object: json,
            });
        }
        let _ = inner.events.send(Arc::new(WatchEvent { rv, key, event, object: object.clone() }));
    }

    fn event_rows(inner: &Inner, key: &ObjectKey, peer: &ObjectKey) -> (Option<Value>, Option<Value>) {
        let get = |key| inner.objects.get(key).map(Stored::value);
        (get(key), get(peer))
    }

    fn logical_event_changes(
        key: &ObjectKey,
        before: (Option<Value>, Option<Value>),
        after: (Option<Value>, Option<Value>),
        rv: u64,
    ) -> impl Iterator<Item = (ObjectKey, EventType, Value)> + '_ {
        use super::events;
        let only_removed = (before.0.is_some() && after.0.is_none() && before.1 == after.1)
            || (before.1.is_some() && after.1.is_none() && before.0 == after.0);
        events::GROUPS.into_iter().filter_map(move |group| {
            let view = |(own, peer): &(Option<Value>, Option<Value>)| {
                if group == key.group {
                    events::logical(group, own.as_ref(), peer.as_ref())
                } else {
                    events::logical(group, peer.as_ref(), own.as_ref())
                }
            };
            let before = view(&before);
            let after = view(&after);
            if before == after {
                return None;
            }
            let (event, mut object) = match (before, after) {
                (Some(before), Some(after)) if !events::same_identity(&before, &after) => {
                    // DELETED and ADDED would share the commit cursor, while
                    // the survivor can still carry a pre-commit write RV.
                    (EventType::Invalidated, Value::Array(vec![before, after]))
                }
                // Removing one copy leaves a same-UID Event intact. A
                // no-finalizer marker is for recovery of the physical deletes.
                (Some(_), Some(after)) if !only_removed && !events::pending_delete(&after) => {
                    (EventType::Modified, after)
                }
                (None, Some(object)) => (EventType::Added, object),
                (Some(object), None) => (EventType::Deleted, object),
                _ => return None,
            };
            if event == EventType::Deleted {
                object["metadata"]["resourceVersion"] = Value::String(rv.to_string());
            }
            Some((events::watch_key(group, &key.namespace, &key.name), event, object))
        })
    }

    fn publish_logical_events(inner: &mut Inner, rv: u64, changes: impl IntoIterator<Item = (ObjectKey, EventType, Value)>) {
        for (key, event, object) in changes {
            let json = serde_json::to_vec(&object).unwrap_or_default().into();
            Self::publish(inner, key, event, rv, None, &object, json);
        }
    }

}

fn range_start(group: &str, resource: &str, namespace: Option<&str>) -> ObjectKey {
    ObjectKey::new(group, resource, namespace.unwrap_or(""), "")
}

pub fn resource_version(object: &Value) -> Option<u64> {
    object
        .pointer("/metadata/resourceVersion")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
}

/// One WAL line, from the object's JSON as stored (`None`: a delete).
/// Snapshots of a replicated store use the same records.
pub(crate) fn wal_line(rv: u64, key: &ObjectKey, obj: Option<&[u8]>) -> Vec<u8> {
    let key = serde_json::to_vec(key).unwrap_or_default();
    let obj = obj.unwrap_or(b"null");
    let mut line = Vec::with_capacity(obj.len() + key.len() + 40);
    line.extend_from_slice(format!("{{\"rv\":{rv},\"key\":").as_bytes());
    line.extend_from_slice(&key);
    line.extend_from_slice(b",\"obj\":");
    line.extend_from_slice(obj);
    line.push(b'}');
    line
}

/// A WAL (or snapshot) line: key, resourceVersion and the object (`None`:
/// a delete, or the record that only carries the store's resourceVersion).
pub(crate) fn parse_wal_line(line: &str) -> Option<(ObjectKey, u64, Option<Value>)> {
    decode_wal_line(line.as_bytes(), None).ok()
}

pub(super) fn decode_wal_line(
    line: &[u8],
    encryption: Option<&Encryption>,
) -> Result<(ObjectKey, u64, Option<Value>)> {
    if line.first() == Some(&encryption::MARKER) {
        return Encryption::open_record(encryption, line);
    }
    let WalRecord { rv, key, obj } =
        serde_json::from_slice(line).context("invalid plaintext WAL record")?;
    if let Some(encryption) = encryption {
        encryption.check_plaintext(&key)?;
    }
    Ok((key, rv, obj.filter(|obj| !obj.is_null())))
}

fn replay_wal(
    file: File,
    path: &Path,
    encryption: Option<&Encryption>,
) -> Result<(BTreeMap<ObjectKey, Stored>, u64)> {
    let mut reader = BufReader::new(file);
    let mut objects = BTreeMap::new();
    let mut rv = 0;
    let mut line = Vec::new();
    for index in 1.. {
        if !read_complete_wal_line(&mut reader, &mut line, index)? {
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let (key, record_rv, obj) = decode_wal_line(&line, encryption)
            .with_context(|| format!("failed to replay {} at line {index}", path.display()))?;
        rv = rv.max(record_rv);
        match obj {
            Some(obj) => {
                let stored = Stored::new(&key, &obj);
                objects.insert(key, stored)
            }
            None => objects.remove(&key),
        };
    }
    Ok((objects, rv))
}

/// Read a complete, newline-terminated WAL record. A crash can leave a JSON
/// value without its delimiter, so an unterminated tail is always discarded.
pub(crate) fn read_complete_wal_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    index: usize,
) -> std::io::Result<bool> {
    line.clear();
    if reader.read_until(b'\n', line)? == 0 {
        return Ok(false);
    }
    if line.last() != Some(&b'\n') {
        eprintln!("apiserver: ignoring incomplete WAL tail at line {index}");
        return Ok(false);
    }
    Ok(true)
}

pub(super) fn encode_wal_line(
    rv: u64,
    key: &ObjectKey,
    obj: Option<&[u8]>,
    encryption: Option<&Encryption>,
) -> Result<Vec<u8>> {
    if let Some(encryption) = encryption
        && let Some(line) = encryption.seal(rv, key, obj)?
    {
        return Ok(line);
    }
    Ok(wal_line(rv, key, obj))
}

/// Rewrite the WAL as one record per live object (via a temp file + rename)
/// and return an appender positioned at its end.
fn write_compacted(
    path: PathBuf,
    objects: &BTreeMap<ObjectKey, Stored>,
    rv: u64,
    encryption: Option<Arc<Encryption>>,
    lock: File,
) -> Result<Wal> {
    let tmp = path.with_extension("wal.tmp");
    // A stopped compaction can leave its staging file. Only objects.wal is authoritative.
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("remove stale {}", tmp.display())),
    }
    let snapshot = (|| -> Result<_> {
        let file = write_snapshot(
            &tmp,
            objects.iter().map(|(k, o)| (k, o.rv, &o.json[..])),
            rv,
            encryption.as_deref(),
        )
        .with_context(|| format!("failed to write {}", tmp.display()))?;
        let bytes = file.metadata()?.len();
        replace_wal(&tmp, &path)?
            .sync_all()
            .with_context(|| format!("sync directory after replacing {}", path.display()))?;
        Ok((file, bytes))
    })();
    let (writer, bytes) = snapshot.inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(Wal {
        path,
        writer,
        encryption,
        write_fenced: false,
        #[cfg(test)]
        read_only_at: None,
        records: objects.len(),
        bytes,
        base_bytes: bytes,
        compacting: None,
        lock,
    })
}

/// Write and sync an owner-only snapshot. The returned file can accept appends.
fn write_snapshot<'a>(
    tmp: &Path,
    objects: impl Iterator<Item = (&'a ObjectKey, u64, &'a [u8])>,
    rv: u64,
    encryption: Option<&Encryption>,
) -> Result<File> {
    let mut out = BufWriter::new(
        OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp)?,
    );
    let mut newest = None;
    for (key, obj_rv, json) in objects {
        let record_rv = if obj_rv > 0 { obj_rv } else { rv };
        newest = newest.max(Some(obj_rv));
        out.write_all(&encode_wal_line(record_rv, key, Some(json), encryption)?)?;
        out.write_all(b"\n")?;
    }
    // Keep the counter even when the newest change was a delete.
    if newest != Some(rv) && rv > 0 {
        out.write_all(&wal_line(rv, &ObjectKey::new("", "", "", ""), None))?;
        out.write_all(b"\n")?;
    }
    out.flush()?;
    let file = out.into_inner()?;
    file.sync_all()?;
    Ok(file)
}

fn replace_wal(tmp: &Path, path: &Path) -> Result<File> {
    let dir = File::open(path.parent().context("WAL path has no parent")?)?;
    std::fs::rename(tmp, path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(dir)
}

impl Store {
    /// Wait for a background WAL compaction and swap it in.
    #[cfg(test)]
    fn settle_compaction(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.wal.as_mut().is_some_and(Wal::finish_compaction) {
            inner.compactions += 1;
        }
    }
}

impl Wal {
    fn append(
        &mut self,
        rv: u64,
        key: &ObjectKey,
        object: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        if self.write_fenced {
            return Err(StoreError::Unavailable(
                "WAL I/O previously failed; restart to recover the log".into(),
            ));
        }
        let mut line =
            encode_wal_line(rv, key, object, self.encryption.as_deref()).map_err(|error| {
                StoreError::Unavailable(format!("failed to encode WAL record: {error}"))
            })?;
        line.push(b'\n');
        #[cfg(test)]
        if self.read_only_at == Some(rv) {
            self.writer = File::open(&self.path).unwrap();
        }
        if let Err(error) = self.writer.write_all(&line) {
            // A partial write can leave an unterminated tail. Keep it at EOF
            // so startup can safely discard it before accepting new writes.
            self.write_fenced = true;
            return Err(StoreError::Unavailable(format!(
                "failed to append to WAL: {error}"
            )));
        }
        self.records += 1;
        self.bytes += line.len() as u64;
        if let Some(compaction) = self.compacting.as_mut() {
            compaction.tail.extend_from_slice(&line);
            compaction.tail_records += 1;
        }
        Ok(())
    }

    /// Swap in the snapshot of a compaction whose writer is done: append
    /// the lines written meanwhile and rename it over the WAL. On failure
    /// the old WAL, still complete, stays. Returns whether it was swapped.
    fn finish_compaction(&mut self) -> bool {
        let Some(compaction) = self.compacting.take() else {
            return false;
        };
        let tmp = self.path.with_extension("wal.tmp");
        let swapped = (|| -> Result<(u64, File, File)> {
            let mut file = compaction
                .writer
                .join()
                .map_err(|_| anyhow::anyhow!("the compaction thread panicked"))??;
            let snapshot_bytes = file.metadata()?.len();
            file.write_all(&compaction.tail)?;
            file.sync_all()?;
            let dir = replace_wal(&tmp, &self.path)?;
            Ok((snapshot_bytes, file, dir))
        })();
        match swapped {
            Ok((snapshot_bytes, file, dir)) => {
                self.records = compaction.snapshot_records + compaction.tail_records;
                self.bytes = snapshot_bytes + compaction.tail.len() as u64;
                self.base_bytes = snapshot_bytes;
                self.writer = file;
                // Appending to the original inode is unsafe after rename.
                if let Err(error) = dir.sync_all() {
                    self.write_fenced = true;
                    eprintln!(
                        "apiserver: failed to sync directory after replacing {}: {error}",
                        self.path.display()
                    );
                }
                true
            }
            Err(error) => {
                eprintln!("apiserver: WAL compaction failed: {error:#}");
                let _ = std::fs::remove_file(&tmp);
                false
            }
        }
    }
}

/// One NodePort or health-check port a Service reserves.
/// Health checks draw from the same numeric pool, so `index` is `None`
/// for `spec.healthCheckNodePort`. The same `(port, index)` pair is
/// Piece 11's allocation error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServicePortUse {
    pub protocol: String,
    pub port: i64,
    pub index: Option<usize>,
    service_port: Option<i64>,
}

pub(crate) fn service_port_protocol_name(raw: &str) -> String {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.is_empty() { "TCP".into() } else { upper }
}

pub(crate) fn service_port_protocol(port: &Value) -> String {
    service_port_protocol_name(port.get("protocol").and_then(Value::as_str).unwrap_or("TCP"))
}

/// Cluster-wide claim for a numeric NodePort or health-check port.
/// TCP and UDP of one Service may share the number; another Service may not.
pub(crate) fn service_port_claim(port: i64) -> String {
    format!("port:{port}")
}

pub(crate) fn service_port_uses(service: &Value) -> Vec<ServicePortUse> {
    let node_ports = service.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten().enumerate().filter_map(|(index, port)| {
        let number = port.get("nodePort").and_then(Value::as_i64).filter(|number| *number != 0)?;
        Some(ServicePortUse {
            protocol: service_port_protocol(port),
            port: number,
            index: Some(index),
            service_port: port.get("port").and_then(Value::as_i64),
        })
    });
    let health = service.pointer("/spec/healthCheckNodePort").and_then(Value::as_i64).filter(|port| *port != 0).map(|port| ServicePortUse {
        protocol: "TCP".into(),
        port,
        index: None,
        service_port: None,
    });
    node_ports.chain(health).collect()
}

pub(crate) fn service_port_numbers(service: &Value) -> HashSet<i64> {
    service_port_uses(service)
        .into_iter()
        .map(|use_| use_.port)
        .collect()
}

/// Historical sharing is retained only for the same protocol and role.
pub(crate) fn changed_service_port_numbers(object: &Value, previous: Option<&Value>) -> HashSet<i64> {
    let old = previous.map(service_port_uses).unwrap_or_default();
    service_port_uses(object).into_iter()
        .filter(|use_| !old.iter().any(|prior| {
            use_.port == prior.port && use_.protocol == prior.protocol
                && use_.index.is_none() == prior.index.is_none()
        }))
        .map(|use_| use_.port)
        .collect()
}

/// A repeated protocol or a health check cannot share a NodePort. On create,
/// sharing also requires the same Service port number. An update can keep
/// a historical conflict while rejecting a newly introduced one.
pub(crate) fn introduced_service_port_conflict(
    object: &Value,
    previous: Option<&Value>,
) -> Option<StoreError> {
    let uses = service_port_uses(object);
    let old = previous.map(service_port_uses).unwrap_or_default();
    for (index, candidate) in uses.iter().enumerate() {
        let earlier = uses[..index].iter().filter(|use_| use_.port == candidate.port);
        let conflict = earlier.into_iter().any(|use_| {
            candidate.index.is_none()
                || use_.protocol == candidate.protocol
                || (previous.is_none() && use_.service_port != candidate.service_port)
        });
        if conflict && !uses.iter().filter(|use_| use_.port == candidate.port).all(|use_| old.contains(use_)) {
            return Some(StoreError::ServicePortInUse(candidate.port, candidate.index));
        }
    }
    None
}

fn guards_hold<'a>(inner: &Inner, mut guards: impl Iterator<Item = &'a RevisionGuard>) -> bool {
    guards.all(|guard| inner.objects.get(&guard.key).is_some_and(|current| current.rv == guard.rv))
}

fn check_service_ports(
    inner: &Inner,
    key: &ObjectKey,
    object: Option<&Value>,
) -> Result<bool, StoreError> {
    if !key.group.is_empty() || key.resource != "services" {
        return Ok(false);
    }
    let Some(object) = object else { return Ok(false) };
    let old = inner
        .objects
        .get(key)
        .and_then(|stored| serde_json::from_slice::<Value>(&stored.json).ok());
    if let Some(error) = introduced_service_port_conflict(object, old.as_ref()) {
        return Err(error);
    }
    let fresh = changed_service_port_numbers(object, old.as_ref());
    if fresh.is_empty() {
        return Ok(false);
    }
    let old_uses = old.as_ref().map(service_port_uses).unwrap_or_default();
    let start = ObjectKey::new("", "services", "", "");
    for (other_key, stored) in inner.objects.range(start..).take_while(|(other, _)| other.group.is_empty() && other.resource == "services") {
        if other_key == key {
            continue;
        }
        let service: Value = serde_json::from_slice(&stored.json).unwrap_or(Value::Null);
        let held = service_port_numbers(&service);
        if let Some(port) = fresh.iter().copied().find(|port| held.contains(port)) {
            let index = service_port_uses(object)
                .into_iter()
                .find(|use_| {
                    use_.port == port
                        && !old_uses
                            .iter()
                            .any(|have| have.port == use_.port && have.index == use_.index)
                })
                .or_else(|| {
                    service_port_uses(object)
                        .into_iter()
                        .find(|use_| use_.port == port)
                })
                .map(|use_| use_.index)
                .unwrap_or(Some(0));
            return Err(StoreError::ServicePortInUse(port, index));
        }
    }
    Ok(true)
}

impl Drop for Wal {
    fn drop(&mut self) {
        // Finish using the staging path before releasing the directory lock.
        if let Some(compaction) = self.compacting.take() {
            let _ = compaction.writer.join();
            let _ = std::fs::remove_file(self.path.with_extension("wal.tmp"));
        }
        // A concurrent fork can briefly inherit the descriptor until exec.
        // Release the lock after the last WAL operation in this process.
        let _ = self.lock.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn service_ip_ownership_tracks_replay_address_changes_and_external_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let a = ObjectKey::new("", "services", "one", "svc");
        let b = ObjectKey::new("", "services", "two", "svc");
        let v4 = "10.43.0.10".parse::<IpAddr>().unwrap();
        let v6 = "fd43::a".parse::<IpAddr>().unwrap();
        let dual = json!({"metadata":{"name":"svc"}, "spec":{"clusterIP":v4, "clusterIPs":[v4,v6]}});
        let single = json!({"metadata":{"name":"svc"}, "spec":{"clusterIP":v4}});
        let headless = json!({"metadata":{"name":"svc"}, "spec":{"clusterIP":"None"}});
        let store = Store::open(Some(dir.path())).unwrap();
        store.create(a.clone(), dual.clone()).unwrap();
        let snapshot = store.service_ip_usage();
        store.update(a.clone(), single.clone(), None).unwrap();
        assert_eq!(*snapshot, HashMap::from([(v4, 1), (v6, 1)]));
        assert_eq!(*store.service_ip_usage(), HashMap::from([(v4, 1)]));
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(*store.service_ip_usage(), HashMap::from([(v4, 1)]));
        store.delete(&a, None).unwrap();
        assert!(store.service_ip_usage().is_empty());

        let store = Store::open(None).unwrap();
        store.apply_external(vec![(a.clone(), Some(dual.clone()), 1)]);
        store.restore(vec![(a.clone(), single.clone()), (b.clone(), single)], 2);
        assert_eq!(*store.service_ip_usage(), HashMap::from([(v4, 2)]));
        store.apply_external(vec![(b, None, 3)]);
        assert_eq!(*store.service_ip_usage(), HashMap::from([(v4, 1)]));
        store.apply_external(vec![(a.clone(), Some(dual), 4)]);
        assert_eq!(*store.service_ip_usage(), *snapshot);
        store.apply_external(vec![(a, Some(headless), 5)]);
        assert!(store.service_ip_usage().is_empty());
    }

    #[test]
    fn service_slice_index_tracks_labels_replay_restore_and_external_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let key = |ns, name| ObjectKey::new("discovery.k8s.io", "endpointslices", ns, name);
        let slice = |name, service| json!({"metadata":{"name":name,"labels":{"kubernetes.io/service-name":service}}});
        let a = key("ns", "a");
        store.create(key("other", "a"), slice("a", "web")).unwrap();
        store.create(key("ns", "b"), slice("b", "web")).unwrap();
        store.create(a.clone(), slice("a", "web")).unwrap();
        let mut updated = slice("a", "web");
        updated["ports"] = json!([{"port":80}]);
        store.update(a.clone(), updated, None).unwrap();
        let web = store.service_slices("ns", "web");
        assert_eq!(web.len(), 2);
        assert_eq!(web[0]["ports"][0]["port"], 80);
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.service_slices("ns", "web"), web);
        store.update(a.clone(), slice("a", "db"), None).unwrap();
        assert_eq!(store.service_slices("ns", "web"), web[1..]);
        assert_eq!(store.service_slices("ns", "db").len(), 1);
        store.update(a.clone(), json!({"metadata":{"name":"a"}}), None).unwrap();
        assert!(store.service_slices("ns", "db").is_empty());
        let store = Store::open(None).unwrap();
        store.apply_external(vec![(a.clone(), Some(slice("a", "old")), 1)]);
        store.restore(vec![(a.clone(), slice("a", "web"))], 2);
        assert!(store.service_slices("ns", "old").is_empty());
        assert_eq!(store.service_slices("ns", "web").len(), 1);
        store.apply_external(vec![(a, None, 3)]);
        assert!(store.service_slices("ns", "web").is_empty());
    }

    fn encryption_config(
        keys: &[(&str, u8)],
        identity_first: bool,
        identity: bool,
    ) -> Arc<Encryption> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let aes = json!({ "aesgcm": { "keys": keys.iter().map(|(name, byte)| {
            json!({ "name": name, "secret": STANDARD.encode([*byte; 32]) })
        }).collect::<Vec<_>>() } });
        let providers = if identity_first {
            vec![json!({"identity": {}}), aes]
        } else if identity {
            vec![aes, json!({"identity": {}})]
        } else {
            vec![aes]
        };
        let policy = json!({
            "apiVersion": "apiserver.config.k8s.io/v1", "kind": "EncryptionConfiguration",
            "resources": [{"resources": ["secrets"], "providers": providers}],
        });
        Arc::new(Encryption::parse(policy.to_string().as_bytes()).unwrap())
    }

    fn secret(name: &str) -> (ObjectKey, Value) {
        let key = ObjectKey::new("", "secrets", "default", name);
        let obj = json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {"name": name, "namespace": "default", "annotations": {"wal-proof": "secret-wal-marker"}},
            "data": {"password": "c2VjcmV0Cg=="}
        });
        (key, obj)
    }

    fn bytes_contain(bytes: &[u8], needle: &str) -> bool {
        bytes
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    fn cm(name: &str) -> Value {
        json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": name, "namespace": "default"}})
    }

    fn key(name: &str) -> ObjectKey {
        ObjectKey::new("", "configmaps", "default", name)
    }

    #[test]
    fn compact_bytes_follow_replacement_replay_and_restore() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        store.create(key("a"), cm("a")).unwrap();
        let mut changed = cm("a");
        changed["data"] = json!({"message": "a longer payload"});
        let updated = store.update(key("a"), changed, None).unwrap();
        let size = serde_json::to_vec(&updated).unwrap().len();
        assert_eq!(store.stats().object_bytes, size);
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.stats().object_bytes, size);
        store.delete(&key("a"), None).unwrap();
        assert_eq!(store.stats().object_bytes, 0);
        assert_ne!(store.stats().history_bytes, 0);
        store.restore(vec![(key("a"), updated)], 5);
        assert_eq!(store.stats().object_bytes, size);
        assert_eq!(store.stats().history_bytes, 0);
    }

    #[test]
    fn crud_and_resource_versions() {
        let store = Store::open(None).unwrap();
        let a = store.create(key("a"), cm("a")).unwrap();
        assert_eq!(resource_version(&a), Some(1));
        assert_eq!(store.create(key("a"), cm("a")), Err(StoreError::AlreadyExists));
        assert_eq!(store.update(key("a"), cm("a"), Some(7)), Err(StoreError::Conflict));
        let a2 = store.update(key("a"), cm("a"), Some(1)).unwrap();
        assert_eq!(resource_version(&a2), Some(2));
        store.create(key("b"), cm("b")).unwrap();
        let (items, rv) = store.list("", "configmaps", Some("default"));
        assert_eq!((items.len(), rv), (2, 3));
        store.delete(&key("a"), None).unwrap();
        assert_eq!(store.get(&key("a")), None);
        assert_eq!(store.delete(&key("a"), None), Err(StoreError::NotFound));
    }

    #[test]
    fn guarded_update_is_atomic_with_the_other_revision() {
        let store = Store::open(None).unwrap();
        let target = store.create(key("target"), cm("target")).unwrap();
        let crd_key = ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example");
        let crd = store.create(crd_key.clone(), json!({"metadata": {"name": "widgets.example"}, "spec": {"path": ".spec.count"}})).unwrap();
        let guard = RevisionGuard { key: crd_key.clone(), rv: resource_version(&crd).unwrap() };
        let updated = store.update_guarded(key("target"), cm("target"), resource_version(&target), guard.clone()).unwrap();
        assert_eq!(resource_version(&updated), Some(3));
        store.update(crd_key, json!({"metadata": {"name": "widgets.example"}, "spec": {"path": ".spec.wanted"}}), None).unwrap();
        let stale = store.update_guarded(key("target"), json!({"metadata": {"name": "target"}, "data": {"moved": "1"}}), resource_version(&updated), guard);
        assert_eq!(stale, Err(StoreError::Conflict));
        assert!(store.get(&key("target")).unwrap()["data"].is_null());
    }

    #[test]
    fn subscribe_replays_only_newer_events() {
        let store = Store::open(None).unwrap();
        store.create(key("a"), cm("a")).unwrap();
        store.create(key("b"), cm("b")).unwrap();
        let sub = store.subscribe(Some(1)).unwrap();
        let names: Vec<_> = sub.backlog.iter().map(|e| e.key.name.clone()).collect();
        assert_eq!(names, vec!["b"]);
        assert!(store.subscribe(Some(2)).unwrap().backlog.is_empty());
        let only_a = store.subscribe_for(Some(0), |k| k.name == "a").unwrap();
        let names: Vec<_> = only_a.backlog.iter().map(|e| e.key.name.clone()).collect();
        assert_eq!(names, vec!["a"]);
    }

    #[test]
    fn hot_keys_share_history_without_shortening_replay() {
        let store = Store::open(None).unwrap();
        for name in ["a", "b"] {
            store.create(key(name), cm(name)).unwrap();
        }
        for i in 0..HISTORY_CAPACITY {
            let name = if i % 2 == 0 { "a" } else { "b" };
            store.update(key(name), cm(name), None).unwrap();
        }
        {
            let inner = store.inner.lock().unwrap();
            assert_eq!(inner.history.len(), HISTORY_CAPACITY);
            assert_eq!(inner.history.capacity(), HISTORY_CAPACITY);
            assert_eq!(inner.history_floor, 2);
            for (i, entry) in inner.history.iter().enumerate() {
                assert!(Arc::ptr_eq(&entry.key, &inner.history[i % 2].key));
                assert_eq!(entry.rv, i as u64 + 3);
            }
        }
        assert!(matches!(store.subscribe(Some(1)), Err(StoreError::Gone)));
        let replay = store.subscribe_for(Some(2), |k| k.name == "b").unwrap();
        assert_eq!(replay.backlog.len(), HISTORY_CAPACITY / 2);
        for event in &replay.backlog {
            assert_eq!(event.key, key("b"));
            assert_eq!(resource_version(&event.object), Some(event.rv));
        }
    }

    #[test]
    fn history_is_bounded_by_bytes() {
        let store = Store::open(None).unwrap();
        let big = "x".repeat(1 << 20);
        for i in 0..40 {
            let mut obj = cm(&format!("c{i}"));
            obj["data"] = json!({"blob": big});
            store.create(key(&format!("c{i}")), obj).unwrap();
        }
        let st = store.stats();
        assert!(st.history_bytes <= HISTORY_MAX_BYTES, "{} bytes kept", st.history_bytes);
        assert!(st.history_entries < 40 && st.history_entries >= 15);
    }

    #[cfg(unix)]
    #[test]
    fn the_data_directory_and_wal_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("state");
        std::fs::create_dir(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A WAL an earlier version left world-readable.
        std::fs::write(data.join("objects.wal"), "").unwrap();
        std::fs::set_permissions(data.join("objects.wal"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let store = Store::open(Some(&data)).unwrap();
        store.create(key("a"), cm("a")).unwrap();
        assert_eq!(mode(&data), 0o700);
        assert_eq!(mode(&data.join("objects.wal")), 0o600);
    }

    #[test]
    fn event_collision_history_bounds_both_objects() {
        let store = Store::open(None).unwrap();
        let key = ObjectKey::new("", "events", "default", "collision");
        let start = store.current_rv() + 1;
        let message = "x".repeat(1 << 20);
        for rv in start..=start + 5 {
            store.apply_external(vec![(key.clone(), Some(json!({
                "apiVersion":"v1", "kind":"Event", "message":message,
                "metadata":{"name":"collision", "namespace":"default", "uid":rv.to_string()}
            })), rv)]);
        }

        let stats = store.stats();
        assert!(stats.history_bytes <= HISTORY_MAX_BYTES);
        assert!(matches!(store.subscribe(Some(start)), Err(StoreError::Gone)));
        let watch_key = super::super::events::watch_key("", "default", "collision");
        let revision = start + 5;
        let sub = store.subscribe_for(Some(revision - 1), |key| *key == watch_key).unwrap();
        assert_eq!(sub.backlog.len(), 1);
        let collision = &sub.backlog[0];
        assert_eq!(collision.event, EventType::Invalidated);
        for (object, rv) in collision.object.as_array().unwrap().iter().zip([revision - 1, revision]) {
            assert_eq!(object["metadata"]["uid"], rv.to_string());
            assert_eq!(object["message"], message);
        }
        let (_, listed_rv) = store.list_events("", Some("default"));
        assert_eq!(listed_rv, revision);
        assert!(store.subscribe(Some(listed_rv)).unwrap().backlog.is_empty());
    }

    #[test]
    fn oversized_event_collision_expires_older_cursors_without_retaining_history() {
        let store = Store::open(None).unwrap();
        let key = ObjectKey::new("", "events", "default", "collision");
        let start = store.current_rv() + 1;
        let message = "x".repeat(9 << 20);
        for rv in start..=start + 1 {
            store.apply_external(vec![(key.clone(), Some(json!({
                "apiVersion":"v1", "kind":"Event", "message":message,
                "metadata":{"name":"collision", "namespace":"default", "uid":rv.to_string()}
            })), rv)]);
        }

        assert_eq!(store.stats().history_bytes, 0);
        assert!(matches!(store.subscribe(Some(start)), Err(StoreError::Gone)));
        let (_, listed_rv) = store.list_events("", Some("default"));
        assert_eq!(listed_rv, start + 1);
        assert!(store.subscribe(Some(listed_rv)).unwrap().backlog.is_empty());
    }

    #[test]
    fn external_progress_preserves_cursors_across_unrelated_revisions() {
        let store = Store::open(None).unwrap();
        store.restore(Vec::new(), 20);
        store.external_progress(28);
        store.apply_external(vec![(key("added"), Some(cm("added")), 33)]);
        let events = store.subscribe(Some(20)).unwrap().backlog;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].rv, 33);
        assert_eq!(resource_version(&events[0].object), Some(33));
        store.apply_external(vec![(key("added"), None, 41)]);
        let deleted = store.subscribe(Some(33)).unwrap().backlog;
        assert_eq!(deleted[0].event, EventType::Deleted);
        assert_eq!(resource_version(&deleted[0].object), Some(41));
        store.restore(Vec::new(), 55);
        assert!(matches!(store.subscribe(Some(41)), Err(StoreError::Gone)));
        assert!(store.subscribe(Some(55)).is_ok());
    }

    #[test]
    fn external_transaction_keeps_each_deletion_at_the_same_revision() {
        let store = Store::open(None).unwrap();
        let core = key("core");
        let mirror = key("mirror");
        store.apply_external(vec![(core.clone(), Some(cm("core")), 3), (mirror.clone(), Some(cm("mirror")), 4)]);
        store.apply_external(vec![(core.clone(), None, 5), (mirror.clone(), None, 5)]);
        assert!(store.get(&core).is_none() && store.get(&mirror).is_none());
        assert_eq!(store.deletion_revision(&core, 4, 5), Some(5));
        assert_eq!(store.deletion_revision(&mirror, 4, 5), Some(5));
        assert_eq!(store.subscribe(Some(4)).unwrap().backlog.len(), 2);
    }

    #[test]
    fn external_revision_history_finds_each_objects_previous_version() {
        let store = Store::open(None).unwrap();
        let first = key("first");
        let second = key("second");
        store.apply_external(vec![
            (first.clone(), Some(cm("first")), 3),
            (second.clone(), Some(cm("second")), 3),
        ]);
        store.apply_external(vec![
            (first, Some(cm("first")), 4),
            (second, Some(cm("second")), 4),
        ]);

        for event in store.subscribe(Some(3)).unwrap().backlog {
            let old = store.previous_object(&event).unwrap();
            assert_eq!(old["metadata"]["name"], event.key.name);
            assert_eq!(resource_version(&old), Some(3));
            assert_eq!(store.lookup_version(&event.key, 3), Some(old));
        }
    }

    #[test]
    fn bookmark_stays_open_until_the_same_revision_batch_is_consumed() {
        let store = Store::open(None).unwrap();
        store.restore(Vec::new(), 4);
        let mut sub = store.subscribe(Some(4)).unwrap();
        let first = key("first");
        let second = key("second");
        store.apply_external(vec![(first, Some(cm("first")), 5), (second, Some(cm("second")), 5)]);
        assert_eq!(store.bookmark_progress(&sub.live), Ok(None));
        assert_eq!(sub.live.try_recv().unwrap().key.name, "first");
        assert_eq!(store.bookmark_progress(&sub.live), Ok(None));
        assert_eq!(sub.live.try_recv().unwrap().key.name, "second");
        assert_eq!(store.bookmark_progress(&sub.live), Ok(Some(5)));
    }

    #[test]
    fn bookmark_does_not_advance_a_watch_across_snapshot_replacement() {
        let store = Store::open(None).unwrap();
        let old = store.subscribe(None).unwrap();
        store.external_progress(12);
        assert_eq!(store.bookmark_progress(&old.live), Ok(Some(12)));
        store.restore(vec![], 24);
        assert_eq!(store.bookmark_progress(&old.live), Err(StoreError::Gone));
        let current = store.subscribe(None).unwrap();
        assert_eq!(store.bookmark_progress(&current.live), Ok(Some(24)));
    }

    #[test]
    fn wal_compacts_by_size() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let big = "y".repeat(1 << 20);
        let mut obj = cm("big");
        obj["data"] = json!({"blob": big});
        store.create(key("big"), obj.clone()).unwrap();
        for _ in 0..100 {
            store.update(key("big"), obj.clone(), None).unwrap();
        }
        store.settle_compaction();
        let st = store.stats();
        assert!(st.compactions >= 1, "{st:?}");
        assert!(st.wal_bytes < 80 << 20, "{st:?}");
    }

    #[test]
    fn writes_during_a_compaction_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut obj = cm("big");
        obj["data"] = json!({"blob": "z".repeat(1 << 20)});
        {
            let store = Store::open(Some(dir.path())).unwrap();
            store.create(key("big"), obj.clone()).unwrap();
            // Past the size threshold: a compaction starts in the background.
            while store.inner.lock().unwrap().wal.as_ref().unwrap().compacting.is_none() {
                store.update(key("big"), obj.clone(), None).unwrap();
            }
            // Written while it runs: they must reach the compacted WAL.
            store.create(key("during"), cm("during")).unwrap();
            store.create(key("gone"), cm("gone")).unwrap();
            store.delete(&key("gone"), None).unwrap();
            store.settle_compaction();
            assert_eq!(store.stats().compactions, 1);
            store.create(key("after"), cm("after")).unwrap();
        }
        let store = Store::open(Some(dir.path())).unwrap();
        assert!(store.get(&key("big")).is_some());
        assert!(store.get(&key("during")).is_some());
        assert!(store.get(&key("gone")).is_none());
        assert!(store.get(&key("after")).is_some());
        assert_eq!(resource_version(&store.get(&key("after")).unwrap()), Some(store.current_rv()));
    }

    #[test]
    fn owner_infos_read_only_what_gc_needs() {
        let store = Store::open(None).unwrap();
        let mut owned = cm("owned");
        owned["metadata"]["uid"] = json!("u1");
        owned["metadata"]["ownerReferences"] = json!([{"uid": "o1", "kind": "X"}, {"kind": "no uid"}]);
        owned["metadata"]["finalizers"] = json!(["foregroundDeletion"]);
        owned["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        store.create(key("owned"), owned).unwrap();
        let mut odd = cm("odd");
        odd["metadata"]["finalizers"] = Value::Null;
        odd["metadata"]["ownerReferences"] = json!([{"uid": 7}, {"uid": "o2"}]);
        store.create(key("odd"), odd).unwrap();
        let mut other = cm("other");
        other["metadata"]["namespace"] = json!("elsewhere");
        store.create(ObjectKey::new("", "configmaps", "elsewhere", "other"), other).unwrap();

        let infos: BTreeMap<String, OwnerInfo> =
            store.owner_infos(&HashSet::from(["default".to_string()])).into_iter().map(|(k, i)| (k.name, i)).collect();
        assert_eq!(infos.len(), 2);
        assert_eq!(
            infos["owned"],
            OwnerInfo { uid: "u1".into(), owners: vec!["o1".into()], finalizers: vec!["foregroundDeletion".into()], deleting: true }
        );
        assert_eq!(infos["odd"], OwnerInfo { owners: vec!["o2".into()], ..Default::default() });
    }

    #[test]
    fn wal_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = Store::open(Some(dir.path())).unwrap();
            store.create(key("a"), cm("a")).unwrap();
            store.create(key("b"), cm("b")).unwrap();
            store.delete(&key("b"), None).unwrap();
        }
        let store = Store::open(Some(dir.path())).unwrap();
        assert!(store.get(&key("a")).is_some());
        assert!(store.get(&key("b")).is_none());
        assert_eq!(store.current_rv(), 3);
        let c = store.create(key("c"), cm("c")).unwrap();
        assert_eq!(resource_version(&c), Some(4));
    }

    fn service(name: &str, protocol: &str, port: i64, health: Option<i64>) -> Value {
        let mut spec = json!({"ports": [{"port": 80, "protocol": protocol, "nodePort": port}]});
        if let Some(health) = health {
            spec["healthCheckNodePort"] = json!(health);
        }
        json!({"metadata": {"name": name, "namespace": "default"}, "spec": spec})
    }

    fn service_key(name: &str) -> ObjectKey {
        ObjectKey::new("", "services", "default", name)
    }

    fn shared_service(name: &str, port: i64) -> Value {
        json!({
            "metadata": {"name": name, "namespace": "default"},
            "spec": {"ports": [
                {"name": "dns-tcp", "port": 53, "protocol": "TCP", "nodePort": port},
                {"name": "dns-udp", "port": 53, "protocol": "UDP", "nodePort": port}
            ]}
        })
    }

    #[test]
    fn live_wal_commits_keep_numeric_ports_exclusive() {
        let store = Arc::new(Store::open(None).unwrap());
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let first = {
            let (store, barrier) = (store.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                store.create(service_key("tcp-a"), service("tcp-a", "TCP", 30080, None))
            })
        };
        let second = {
            let (store, barrier) = (store.clone(), barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store.create(service_key("tcp-b"), service("tcp-b", "TCP", 30080, None))
            })
        };
        let results = [first.join().unwrap(), second.join().unwrap()];
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .any(|result| matches!(result, Err(StoreError::ServicePortInUse(30080, Some(0)))))
        );
        let udp = store
            .create(service_key("udp"), service("udp", "UDP", 30080, None))
            .unwrap_err();
        assert_eq!(udp, StoreError::ServicePortInUse(30080, Some(0)));
        store
            .create(
                service_key("udp-only"),
                service("udp-only", "UDP", 30070, None),
            )
            .unwrap();
        let health = store
            .create(
                service_key("health-on-udp"),
                service("health-on-udp", "TCP", 30071, Some(30070)),
            )
            .unwrap_err();
        assert_eq!(health, StoreError::ServicePortInUse(30070, None));
        let matched = store
            .create(
                service_key("matched"),
                service("matched", "TCP", 30090, Some(30090)),
            )
            .unwrap_err();
        assert_eq!(matched, StoreError::ServicePortInUse(30090, None));
        store
            .create(service_key("shared"), shared_service("shared", 30110))
            .unwrap();
        let duplicate = store
            .create(
                service_key("duplicate"),
                json!({
                    "metadata": {"name": "duplicate", "namespace": "default"},
                    "spec": {"ports": [
                        {"port": 80, "protocol": "TCP", "nodePort": 30120},
                        {"port": 81, "protocol": "TCP", "nodePort": 30120}
                    ]}
                }),
            )
            .unwrap_err();
        assert_eq!(duplicate, StoreError::ServicePortInUse(30120, Some(1)));
    }

    #[test]
    fn node_port_creation_shares_only_matching_service_ports() {
        let store = Store::open(None).unwrap();
        let key = service_key("shared");
        let mut service = shared_service("shared", 30110);
        service["spec"]["ports"][1]["port"] = json!(54);
        assert_eq!(
            store.create(key.clone(), service.clone()).unwrap_err(),
            StoreError::ServicePortInUse(30110, Some(1))
        );
        service["spec"]["ports"][1]["nodePort"] = json!(30111);
        let mut stored = store.create(key.clone(), service).unwrap();
        let rv = resource_version(&stored);
        stored["spec"]["ports"][1]["nodePort"] = json!(30110);
        store.update(key, stored, rv).unwrap();
    }

    #[test]
    fn unchanged_port_conflict_does_not_hide_another_conflict() {
        let store = Store::open(None).unwrap();
        let key = service_key("legacy");
        let mut service = shared_service("legacy", 30110);
        service["spec"]["ports"][1]["protocol"] = json!("TCP");
        let mut stored = store.apply(
            &Mutation::new(MutationKind::Create, key.clone(), Some(service), None).unwrap(),
        ).unwrap();
        let rv = resource_version(&stored);
        stored["spec"]["ports"].as_array_mut().unwrap().extend([
            json!({"port": 90, "protocol": "UDP", "nodePort": 30190}),
            json!({"port": 91, "protocol": "UDP", "nodePort": 30190}),
        ]);
        assert_eq!(
            store.update(key, stored, rv).unwrap_err(),
            StoreError::ServicePortInUse(30190, Some(3))
        );
    }

    #[test]
    fn wal_replay_keeps_historical_port_owners_writable() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = Store::open(Some(dir.path())).unwrap();
            store
                .create(service_key("tcp"), service("tcp", "TCP", 30080, None))
                .unwrap();
            // Records committed before numeric ownership: replay keeps them.
            store
                .apply(
                    &Mutation::new(
                        MutationKind::Create,
                        service_key("udp"),
                        Some(service("udp", "UDP", 30080, None)),
                        None,
                    )
                    .unwrap(),
                )
                .unwrap();
            store
                .apply(
                    &Mutation::new(
                        MutationKind::Create,
                        service_key("legacy"),
                        Some(service("legacy", "TCP", 30070, Some(30070))),
                        None,
                    )
                    .unwrap(),
                )
                .unwrap();
        }
        let keys = ["tcp", "udp", "legacy"].map(service_key);
        let restored = {
            let store = Store::open(Some(dir.path())).unwrap();
            keys.each_ref().map(|key| store.get(key).unwrap())
        };
        let store = Store::open(Some(dir.path())).unwrap();
        for (key, object) in keys.iter().zip(restored) {
            assert_eq!(store.get(key), Some(object), "{}", key.name);
        }
        let mut kept = store.get(&service_key("tcp")).unwrap();
        let rv = resource_version(&kept);
        kept["metadata"]["labels"] = json!({"kept": "yes"});
        store.update(service_key("tcp"), kept, rv).unwrap();
        let mut legacy = store.get(&service_key("legacy")).unwrap();
        let rv = resource_version(&legacy);
        legacy["status"] = json!({"loadBalancer": {"ingress": [{"ip": "192.0.2.10"}]}});
        store.update(service_key("legacy"), legacy, rv).unwrap();
        assert_eq!(
            store.get(&service_key("legacy")).unwrap()["spec"]["healthCheckNodePort"],
            30070
        );
        let mut formerly_udp = store.get(&service_key("udp")).unwrap();
        let rv = resource_version(&formerly_udp);
        formerly_udp["spec"]["ports"][0]["protocol"] = json!("TCP");
        assert_eq!(
            store.update(service_key("udp"), formerly_udp, rv).unwrap_err(),
            StoreError::ServicePortInUse(30080, Some(0))
        );
        let conflict = store
            .create(service_key("again"), service("again", "TCP", 30080, None))
            .unwrap_err();
        assert_eq!(conflict, StoreError::ServicePortInUse(30080, Some(0)));
        let health = store
            .create(
                service_key("health"),
                service("health", "UDP", 30111, Some(30070)),
            )
            .unwrap_err();
        assert_eq!(health, StoreError::ServicePortInUse(30070, None));
    }

    #[test]
    fn an_old_decoder_drops_the_guard_and_commits_a_different_result() {
        let store = Store::open(None).unwrap();
        let crd_key = ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example");
        store.create(crd_key.clone(), json!({"metadata": {"name": "widgets.example"}})).unwrap();
        let crd_rv = store.resource_version_of(&crd_key).unwrap();
        store.create(key("widget"), cm("widget")).unwrap();
        let widget_rv = store.resource_version_of(&key("widget")).unwrap();
        let mut crd = store.get(&crd_key).unwrap();
        crd["spec"] = json!({"changed": true});
        store.update(crd_key.clone(), crd, Some(crd_rv)).unwrap();

        let mut mutation = Mutation::new(MutationKind::Update, key("widget"), Some(cm("scaled")), Some(widget_rv)).unwrap();
        mutation.guard = Some(RevisionGuard { key: crd_key, rv: crd_rv });
        let bytes = serde_json::to_vec(&mutation).unwrap();
        let rv_before = store.current_rv();
        assert!(matches!(store.apply(&mutation), Err(StoreError::Conflict)));
        assert_eq!(store.current_rv(), rv_before, "a rejected guard does not consume a resourceVersion");
        assert_eq!(store.get(&key("widget")).unwrap()["metadata"]["name"], "widget");

        // The previous binary's Mutation has no guard field. Serde drops it.
        #[derive(serde::Deserialize)]
        struct OldMutation {
            kind: MutationKind,
            key: ObjectKey,
            #[serde(default)]
            expected_rv: Option<u64>,
            #[serde(default)]
            object: Option<Box<serde_json::value::RawValue>>,
        }
        let old: OldMutation = serde_json::from_slice(&bytes).unwrap();
        let ignored = Mutation { kind: old.kind, key: old.key, expected_rv: old.expected_rv, precondition: None, absent: None, object: old.object, guard: None, guards: Vec::new(), term: None };
        let stored = store.apply(&ignored).unwrap();
        assert_eq!(stored["metadata"]["name"], "scaled");
        assert_ne!(store.current_rv(), rv_before);
    }

    #[test]
    fn every_revision_fence_is_checked_before_the_write() {
        let store = Store::open(None).unwrap();
        let crd = ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example");
        let hpa = ObjectKey::new("autoscaling", "horizontalpodautoscalers", "default", "web");
        store.create(crd.clone(), json!({"metadata": {"name": "widgets.example"}})).unwrap();
        store.create(hpa.clone(), json!({"metadata": {"name": "web", "namespace": "default"}})).unwrap();
        store.create(key("widget"), cm("widget")).unwrap();
        let crd_rv = store.resource_version_of(&crd).unwrap();
        let hpa_rv = store.resource_version_of(&hpa).unwrap();
        let widget_rv = store.resource_version_of(&key("widget")).unwrap();
        let mut moved = store.get(&hpa).unwrap();
        moved["spec"] = json!({"maxReplicas": 4});
        store.update(hpa.clone(), moved, Some(hpa_rv)).unwrap();

        let rejected = store
            .update_fenced(
                key("widget"),
                cm("scaled"),
                Some(widget_rv),
                CommitFence {
                    guard: Some(RevisionGuard { key: crd.clone(), rv: crd_rv }),
                    guards: vec![RevisionGuard { key: hpa.clone(), rv: hpa_rv }],
                    term: Some(7),
                },
            )
            .unwrap_err();
        assert!(matches!(rejected, StoreError::Conflict));
        assert_eq!(store.get(&key("widget")).unwrap()["metadata"]["name"], "widget");

        let hpa_rv = store.resource_version_of(&hpa).unwrap();
        let widget_rv = store.resource_version_of(&key("widget")).unwrap();
        let updated = store
            .update_fenced(
                key("widget"),
                cm("scaled"),
                Some(widget_rv),
                CommitFence {
                    guard: Some(RevisionGuard { key: crd, rv: crd_rv }),
                    guards: vec![RevisionGuard { key: hpa, rv: hpa_rv }],
                    term: Some(7),
                },
            )
            .unwrap();
        assert_eq!(updated["metadata"]["name"], "scaled");
    }
    #[test]
    fn wal_encryption_migrates_rotates_restores_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("objects.wal");
        let (k, obj) = secret("kept");
        let (deleted, deleted_obj) = secret("deleted");
        let before = {
            let store = Store::open(Some(dir.path())).unwrap();
            store.create(key("plain"), cm("plain")).unwrap();
            let before = store.create(k.clone(), obj).unwrap();
            store.create(deleted.clone(), deleted_obj).unwrap();
            store.delete(&deleted, None).unwrap();
            before
        };
        let plaintext = std::fs::read(&path).unwrap();
        assert!(bytes_contain(&plaintext, "secret-wal-marker"));
        // Only an explicit identity provider accepts a legacy selected record.
        let strict = encryption_config(&[("old", 1)], false, false);
        let open = |encryption| Store::open_with_encryption(Some(dir.path()), Some(encryption));
        assert!(format!("{:#}", open(strict.clone()).err().unwrap()).contains("identity provider"));
        assert_eq!(std::fs::read(&path).unwrap(), plaintext);

        let tmp = path.with_extension("wal.tmp");
        std::fs::write(&tmp, &plaintext).unwrap();
        let old = encryption_config(&[("old", 1)], false, true);
        {
            let store = open(old).unwrap();
            assert_eq!(store.get(&k), Some(before.clone()));
            assert!(store.get(&deleted).is_none());
            assert_eq!(store.current_rv(), 4);
        }
        assert!(!tmp.exists());
        let backup = std::fs::read(&path).unwrap();
        assert!(!bytes_contain(&backup, "secret-wal-marker"));
        assert!(!bytes_contain(&backup, "c2VjcmV0Cg=="));
        assert!(bytes_contain(&backup, "\"name\":\"old\""));
        assert!(bytes_contain(&backup, "\"kind\":\"ConfigMap\""));
        // An older binary's UTF-8 reader stops before it gets to compaction.
        assert!(std::str::from_utf8(&backup).is_err());
        assert!(Store::read_wal(&path).is_err()); // standalone-to-Raft source reader

        let new = encryption_config(&[("new", 2)], false, false);
        let wrong = encryption_config(&[("old", 3)], false, false);
        for (config, error) in [
            (None, "requires --encryption-provider-config"),
            (Some(new.clone()), "missing decryption key"),
            (Some(wrong), "failed authentication"),
        ] {
            assert!(
                format!(
                    "{:#}",
                    Store::open_with_encryption(Some(dir.path()), config)
                        .err()
                        .unwrap()
                )
                .contains(error)
            );
            assert_eq!(std::fs::read(&path).unwrap(), backup);
        }
        let rotate = encryption_config(&[("new", 2), ("old", 1)], false, false);
        drop(open(rotate).unwrap());
        let rotated = std::fs::read(&path).unwrap();
        assert!(bytes_contain(&rotated, "\"name\":\"new\""));
        assert!(!bytes_contain(&rotated, "\"name\":\"old\""));
        {
            let store = open(new.clone()).unwrap();
            assert_eq!(store.get(&k), Some(before.clone()));
            assert_eq!(store.current_rv(), 4);
        }
        let restore_dir = tempfile::tempdir().unwrap();
        std::fs::write(restore_dir.path().join("objects.wal"), backup).unwrap();
        let restored = Store::open_with_encryption(Some(restore_dir.path()), Some(strict)).unwrap();
        assert_eq!(restored.get(&k), Some(before.clone()));
        assert_eq!(restored.current_rv(), 4);

        let rollback = encryption_config(&[("new", 2)], true, false);
        drop(open(rollback).unwrap());
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.get(&k), Some(before));
        assert_eq!(store.current_rv(), 4);
        assert!(bytes_contain(
            &std::fs::read(path).unwrap(),
            "secret-wal-marker"
        ));
    }

    #[test]
    fn wal_encryption_authenticates_records_and_recovers_torn_tail() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("objects.wal");
        let config = encryption_config(&[("key", 3)], false, false);
        let open = || Store::open_with_encryption(Some(dir.path()), Some(config.clone()));
        let (key, obj) = secret("record");
        let (before, appended) = {
            let store = open().unwrap();
            let before = store.create(key.clone(), obj.clone()).unwrap();
            let appended = store.update(key.clone(), obj, None).unwrap();
            (before, appended)
        };
        let valid = std::fs::read(&path).unwrap();
        let lines: Vec<_> = valid
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .collect();
        let offset = lines[0].iter().position(|byte| *byte == b'{').unwrap();
        let envelope: Value = serde_json::from_slice(&lines[0][offset..]).unwrap();
        let envelope2: Value = serde_json::from_slice(&lines[1][offset..]).unwrap();
        let sealed = STANDARD.decode(envelope["data"].as_str().unwrap()).unwrap();
        let sealed2 = STANDARD
            .decode(envelope2["data"].as_str().unwrap())
            .unwrap();
        assert_ne!(&sealed[..12], &sealed2[..12]);

        let mut bad_ciphertext = sealed;
        *bad_ciphertext.last_mut().unwrap() ^= 1;
        for (pointer, new_value) in [
            ("/rv", json!(100)),
            ("/key/namespace", json!("different")),
            ("/data", json!(STANDARD.encode(bad_ciphertext))),
        ] {
            let mut bad = envelope.clone();
            *bad.pointer_mut(pointer).unwrap() = new_value;
            let mut damaged = lines[0][..offset].to_vec();
            serde_json::to_writer(&mut damaged, &bad).unwrap();
            damaged.push(b'\n');
            std::fs::write(&path, &damaged).unwrap();
            assert!(format!("{:#}", open().err().unwrap()).contains("failed authentication"));
            assert_eq!(std::fs::read(&path).unwrap(), damaged);
        }
        let mut unknown_version = valid.clone();
        let version = unknown_version
            .iter()
            .position(|byte| *byte == b'1')
            .unwrap();
        unknown_version[version] = b'9';
        std::fs::write(&path, &unknown_version).unwrap();
        assert!(
            format!("{:#}", open().err().unwrap())
                .contains("unsupported WAL encryption record version")
        );

        let mut torn = lines[0].to_vec();
        torn.push(b'\n');
        torn.extend_from_slice(&lines[1][..offset]);
        std::fs::write(&path, &torn).unwrap();
        let store = open().unwrap();
        assert_eq!(store.current_rv(), 1);
        assert_eq!(resource_version(&appended), Some(2));
        assert_eq!(store.get(&key), Some(before));
    }

    #[test]
    fn wal_encryption_protects_compaction_and_failed_appends_are_unpublished() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("objects.wal");
        let config = encryption_config(&[("key", 1)], false, false);
        let open = || Store::open_with_encryption(Some(dir.path()), Some(config.clone()));
        let (a, a_obj) = secret("a");
        let (b, b_obj) = secret("b");
        let (c, c_obj) = secret("c");
        {
            let store = open().unwrap();
            assert!(open().is_err()); // exclusive even while replacing the WAL
            store.inner.lock().unwrap().wal.as_mut().unwrap().records = WAL_COMPACT_SLACK + 1;
            store.create(a.clone(), a_obj).unwrap(); // slow path snapshot
            store.create(b.clone(), b_obj).unwrap(); // appends to the compaction tail
            store.delete(&a, None).unwrap();
            store.settle_compaction();
            assert_eq!(store.stats().compactions, 1);
            let mut watch = store.subscribe(None).unwrap();
            store.make_wal_appender_read_only();
            assert!(matches!(
                store.delete(&b, None),
                Err(StoreError::Unavailable(_))
            ));
            assert!(matches!(
                store.create(c.clone(), c_obj),
                Err(StoreError::Unavailable(_))
            ));
            assert_eq!(store.current_rv(), 3);
            assert!(store.get(&b).is_some());
            assert!(store.get(&c).is_none());
            assert!(matches!(
                watch.live.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ));
        }
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes_contain(&bytes, "secret-wal-marker"));
        assert_eq!(
            bytes
                .iter()
                .filter(|byte| **byte == encryption::MARKER)
                .count(),
            3
        );
        let store = open().unwrap();
        assert_eq!(store.current_rv(), 3);
        assert!(store.get(&a).is_none());
        assert!(store.get(&b).is_some());
    }

    #[test]
    fn plaintext_wal_keeps_baseline_tombstones_and_unknown_fields() {
        let key = r#"{"group":"","resource":"configmaps","namespace":"default","name":"a"}"#;
        let omitted =
            parse_wal_line(&format!(r#"{{"rv":4,"key":{key},"note":"legacy"}}"#)).unwrap();
        assert_eq!(omitted.1, 4);
        assert!(omitted.2.is_none(), "an omitted obj is a tombstone");
        let null_obj =
            parse_wal_line(&format!(r#"{{"rv":5,"key":{key},"obj":null,"extra":1}}"#)).unwrap();
        assert!(null_obj.2.is_none());
        let present = parse_wal_line(&format!(
            r#"{{"rv":6,"key":{key},"obj":{{"metadata":{{"name":"a"}}}},"future":true}}"#
        ))
        .unwrap();
        assert_eq!(present.2.unwrap()["metadata"]["name"], "a");
    }

    #[test]
    fn peer_precondition_and_absence_do_not_commit_on_conflict() {
        let store = Store::open(None).unwrap();
        let primary = ObjectKey::new("", "configmaps", "default", "primary");
        let peer = ObjectKey::new("", "configmaps", "default", "peer");
        let object = |name: &str| json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":name,"namespace":"default","uid":name}});
        store.create(primary.clone(), object("primary")).unwrap();
        let peer_rv =
            resource_version(&store.create(peer.clone(), object("peer")).unwrap()).unwrap();
        let primary_rv = resource_version(&store.get(&primary).unwrap()).unwrap();
        store
            .update(peer.clone(), object("peer-next"), Some(peer_rv))
            .unwrap();
        let before = store.current_rv();
        let mut mutation = Mutation::new(
            MutationKind::Delete,
            primary.clone(),
            None,
            Some(primary_rv),
        )
        .unwrap();
        mutation.precondition = Some((peer.clone(), peer_rv));
        assert_eq!(store.apply(&mutation).unwrap_err(), StoreError::Conflict);
        assert_eq!(store.current_rv(), before);
        assert!(store.get(&primary).is_some());

        let mut absent = Mutation::new(
            MutationKind::Delete,
            primary.clone(),
            None,
            Some(primary_rv),
        )
        .unwrap();
        absent.absent = Some(peer.clone());
        assert_eq!(store.apply(&absent).unwrap_err(), StoreError::Conflict);
        assert!(store.get(&primary).is_some());
        store.delete(&peer, None).unwrap();
        let primary_rv = resource_version(&store.get(&primary).unwrap()).unwrap();
        let mut absent = Mutation::new(
            MutationKind::Delete,
            primary.clone(),
            None,
            Some(primary_rv),
        )
        .unwrap();
        absent.absent = Some(peer);
        assert!(store.apply(&absent).is_ok());
        assert!(store.get(&primary).is_none());
    }
}

/// Memory a store holding real objects takes: `LITEK8S_STORE_FIXTURE` is a
/// file of JSON objects (one per line), loaded `LITEK8S_STORE_COPIES` times.
/// `cargo test --release --lib store_memory -- --ignored --nocapture`
#[cfg(test)]
#[test]
#[ignore]
fn store_memory() {
    let path = std::env::var_os("LITEK8S_STORE_FIXTURE").expect("set LITEK8S_STORE_FIXTURE to a JSON lines file of objects");
    let copies: usize = std::env::var("LITEK8S_STORE_COPIES").ok().and_then(|c| c.parse().ok()).unwrap_or(1);
    let rss = || {
        let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().unwrap_or(0) / 1024
    };
    let lines: Vec<String> = std::fs::read_to_string(&path).unwrap().lines().map(str::to_string).collect();
    let bytes: usize = lines.iter().map(String::len).sum::<usize>() * copies;
    let before = rss();
    let store = Store::open(None).unwrap();
    for c in 0..copies {
        for (i, line) in lines.iter().enumerate() {
            let obj: Value = serde_json::from_str(line).unwrap();
            store.create(ObjectKey::new("x", "y", "", &format!("{c}-{i}")), obj).unwrap();
        }
    }
    let (items, _) = store.list("x", "y", None);
    drop(items);
    eprintln!("{} objects, {} MiB of JSON: {} MiB resident over the baseline", lines.len() * copies, bytes >> 20, rss() - before);
    // Steady state: the change feed has moved on to small objects.
    for i in 0..FEED_CAPACITY * 2 {
        store.create(ObjectKey::new("", "configmaps", "default", &format!("cm{i}")), serde_json::json!({"metadata": {"name": "cm"}})).unwrap();
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: no preconditions.
    unsafe {
        libc::malloc_trim(0);
    }
    eprintln!("after {} more small changes: {} MiB", FEED_CAPACITY * 2, rss() - before);
}
