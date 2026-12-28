//! High availability: several API servers sharing one object store through
//! Raft (openraft), like k3s with embedded etcd.
//!
//! - The Raft log carries store [`Mutation`]s; every server applies them to
//!   its in-memory [`Store`] (`sm.rs`), so every server has every object, the
//!   same resourceVersions and the same watch history. The log lives on
//!   disk (`log.rs`); snapshots (`sm.rs`) replace the single-server WAL
//!   compaction.
//! - A write anywhere becomes a proposal ([`Cluster`] is the store's
//!   [`Replicator`]): on the leader it goes into the log, on a follower it is
//!   forwarded to the leader (`POST .../propose`) and the follower answers
//!   once it has applied the entry itself (read-your-writes). Proposals carry
//!   a (session, seq) id, so a retry after a leader died mid-write applies
//!   once. Client write requests are forwarded to the leader whole (see
//!   `server.rs`), so allocations kept in memory (ClusterIPs, pod CIDRs) stay
//!   on one server.
//! - Reads are served from the local store. A get/list/watch with
//!   `resourceVersion=""` (the default, "most recent") first passes a read
//!   barrier: the leader confirms it still leads (a heartbeat round) and
//!   names its last log index, and the local store waits until it has
//!   applied that far: a linearizable read, as kube-apiserver's quorum reads
//!   on etcd.
//! - Controllers, the scheduler, node lifecycle and other singletons run
//!   only on the leader ([`Cluster::run_while_leader`]); their writes are
//!   never forwarded, so a deposed leader's controllers cannot write.
//!
//! Servers talk HTTPS on the API port, pinned to the cluster CA and
//! authenticated with the join secret (`net.rs`).

mod handoff;
pub mod lb;
pub(crate) mod enrollment;
pub mod lincheck;
pub mod log;
pub mod net;
pub(crate) mod peer_tls;
mod recovery;
pub mod sm;
pub mod types;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use openraft::error::{ClientWriteError, RaftError};
use openraft::{ChangeMembers, Config, LogId, Membership, Raft, ServerState, SnapshotPolicy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(test)]
use tokio::sync::oneshot;
use tokio::sync::{OwnedMutexGuard, watch};

use self::net::{Network, PREFIX, Peers};
use self::types::{Command, EVENT_GUARD_GENERATION, Entry, EntryPayload, ServerNode, TypeConfig};
use crate::kube::encryption::Encryption;
use crate::kube::server::{ApiState, Body, full};
use crate::kube::store::{Mutation, MutationKind, Replicator, Store, StoreError};

/// How long a write waits for a leader and a commit before giving up (the
/// client gets a 504 and may retry; the write may still have happened).
const PROPOSE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a read waits for the read barrier.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Raft request bodies (log entries carry whole objects).
const MAX_RPC_BYTES: usize = 512 << 20;

tokio::task_local! {
    /// Set while the leader-only singletons run: their writes must not be
    /// forwarded if this server stops leading.
    static LEADER_ONLY: ();
}

/// How this server takes part in the cluster.
pub struct Options {
    pub data_dir: PathBuf,
    /// This server's name (its node name).
    pub name: String,
    /// `host:port` the other servers reach this one's API at.
    pub advertise: String,
    /// `host:port` they reach its Raft listener at.
    pub advertise_raft: String,
    /// Start a new cluster (the first server), moving a single server's
    /// objects into it.
    pub cluster_init: bool,
    /// Join the cluster of this server (`https://host:port`).
    pub join: Option<String>,
    pub(crate) peer_tls: Option<Arc<peer_tls::PeerTls>>,
}

pub struct Cluster {
    pub id: u64,
    pub name: String,
    pub addr: String,
    raft_addr: String,
    pub raft: Raft<TypeConfig>,
    pub peers: Arc<Peers>,
    peer_bootstrap: Option<PeerBootstrap>,
    /// Where Raft and its connections run.
    runtime: tokio::runtime::Handle,
    data_dir: PathBuf,
    raft_dir: PathBuf,
    encryption: Option<Arc<Encryption>>,
    session: u64,
    seq: AtomicU64,
    inflight: Mutex<BTreeSet<u64>>,
    store: std::sync::Weak<Store>,
    service_writes: Arc<tokio::sync::Mutex<()>>,
    reads: ReadBatcher,
    leader: watch::Receiver<bool>,
    draining: watch::Sender<bool>,
    /// Raw proposals and read probes hold a shared permit through the Raft
    /// reply. Guarded proposals are serialized by membership_lock instead.
    transfer_gate: tokio::sync::RwLock<()>,
    /// Serialize membership changes with the submission of guarded entries.
    membership_lock: tokio::sync::Mutex<()>,
    #[cfg(test)]
    before_guarded_write: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    #[cfg(test)]
    before_learner_registration: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    log: log::LogReader,
    /// Event guard requirement for the applied history.
    guard_generation: Arc<AtomicU32>,
    /// When the leader last reached this server (ms since `started`).
    leader_contact: AtomicU64,
    started: std::time::Instant,
    /// This cluster, for work it hands to tasks of its own.
    me: std::sync::Weak<Cluster>,
    /// Mirrors `runtime_config().elect(..)`, which openraft does not report.
    elections: std::sync::atomic::AtomicBool,
    /// Set once the server stops (its [`StopGuard`] is dropped): no
    /// [`wait_for`] blocks from then on.
    stopping: watch::Sender<bool>,
}

/// Stops the server's waits on the cluster when dropped. `serve` holds
/// it: a server dropped while a thread is blocked in [`wait_for`] would
/// otherwise keep its runtime from shutting down.
pub struct StopGuard(Arc<Cluster>);

impl Drop for StopGuard {
    fn drop(&mut self) {
        self.0.stopping.send_replace(true);
    }
}

/// What a joining server needs to be one of the cluster's servers.
#[derive(Serialize, Deserialize)]
struct BootstrapData {
    #[serde(default)]
    plugins: (bool,bool),
    #[serde(default)]
    compatibility: crate::compatibility::Reader,
    tls: String,
    /// base64 of the PKCS#8 key.
    sa_key: String,
    token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    peer: Option<PeerBootstrap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_ca_state: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PeerBootstrap {
    id: u64,
    voters: BTreeMap<u64, ServerNode>,
}

#[derive(Serialize, Deserialize)]
struct ProposeAnswer {
    result: Result<Value, StoreError>,
    index: u64,
}

#[derive(Serialize, Deserialize)]
struct CapabilityRequest {
    id: u64,
}

#[derive(Serialize, Deserialize)]
struct Admission<T> {
    #[serde(default)]
    compatibility: crate::compatibility::Reader,
    #[serde(flatten)]
    request: T,
}

impl<T> Admission<T> {
    fn local(request: T) -> Self {
        Self { compatibility: crate::compatibility::Reader::local(), request }
    }
}

fn compatible_request<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Response<Body>> {
    let offer: Admission<T> = parse(bytes)?;
    offer.compatibility.negotiate().map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(offer.request)
}

#[derive(Serialize, Deserialize)]
struct MemberRequest {
    id: u64,
    name: String,
    addr: String,
    #[serde(default)]
    raft: String,
    /// The joiner's guard generation. Absent on an older binary, which
    /// deserializes as 0. The leader records this value; it does not copy
    /// its own generation onto the learner.
    #[serde(default)]
    mutation: u32,
    #[serde(default)]
    enforces_precondition: bool,
}

impl MemberRequest {
    fn node(&self) -> ServerNode {
        ServerNode {
            name: self.name.clone(),
            addr: self.addr.clone(),
            raft: self.raft.clone(),
            mutation: self.mutation,
            single_guard_declared: self.mutation == types::SINGLE_MUTATION_GUARD,
            enforces_precondition: self.enforces_precondition,
        }
    }
}

/// One server, as `litek8s server list` shows it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub id: u64,
    pub name: String,
    pub addr: String,
    pub voter: bool,
    pub leader: bool,
    /// The last log index the leader knows this server has (leader's view).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterStatus {
    /// "ok", or the error that stopped Raft on this server.
    #[serde(default)]
    pub raft: String,
    pub servers: Vec<ServerInfo>,
    pub term: u64,
    pub last_log_index: Option<u64>,
    pub applied: Option<u64>,
    /// This server's Raft state (Leader, Follower, Candidate, Learner), its
    /// vote, and how long ago it last heard from a leader: for diagnosis.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub vote: String,
    #[serde(default)]
    pub leader_heard_ms_ago: Option<u64>,
    /// Whether this server may call elections (see `hold_elections_until_leader_heard`).
    #[serde(default)]
    pub elections: bool,
}

fn data_file(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// Whether `data_dir` already belongs to a cluster.
pub fn is_member(data_dir: &Path) -> bool {
    data_dir.join("raft").join("id").exists()
}

/// `https://host:port` (or `host[:port]`) → `host:port`.
pub fn authority(url: &str) -> String {
    let rest = url.trim_end_matches('/');
    let rest = rest.strip_prefix("https://").or_else(|| rest.strip_prefix("http://")).unwrap_or(rest);
    let rest = rest.split('/').next().unwrap_or(rest);
    if rest.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) && !rest.ends_with(']') {
        rest.to_string()
    } else {
        format!("{rest}:6443")
    }
}

/// Before a joining server opens its state: fetch the cluster's CA,
/// serving certificate and keys from `server` (checked against the token's
/// CA hash), so this server serves as the same cluster.
pub(crate) async fn fetch_bootstrap(data_dir: &Path, server: &str, token: &str, peer_tls: Option<Arc<peer_tls::PeerTls>>, options:&super::agent::NodeIntegrationOptions) -> Result<(bool,bool)> {
    let token = crate::kube::join::Token::parse(token)?;
    let addr = authority(server);
    let ca = crate::kube::join::fetch_ca(&addr, &token).await.with_context(|| format!("cannot reach {server}"))?;
    let mut peers = Peers::with_peer_tls(&ca, &token.secret, peer_tls)?;
    peers.allow_enrollment_dial();
    let data: BootstrapData = peers
        .call_json(&addr, Method::POST, "/bootstrap", &Admission::local(json!({})), Duration::from_secs(30))
        .await
        .context("the server refused to bootstrap this one (wrong token?)")?;
    data.compatibility.negotiate()?;
    anyhow::ensure!(options.server_modes(data.plugins)==data.plugins,"CSI or DRA selection differs from the cluster");
    let key = base64::engine::general_purpose::STANDARD.decode(&data.sa_key)?;
    if peers.uses_mtls() {
        anyhow::ensure!(token.ca_hash.is_some(), "server enrollment requires a pinned API CA");
        let signer = crate::kube::sa_token::TokenSigner::from_key(&key)?;
        let local = peers.peer_tls.as_ref().context("missing peer TLS configuration")?.local_identity();
        let invite = enrollment::Invitation::verify(&signer, &token.secret, local)
            .context("the returned service account signer does not match the enrollment invitation")?;
        let peer = data.peer.as_ref().context("the server did not assign a peer identity")?;
        anyhow::ensure!(peer.id == invite.id && !peer.voters.is_empty(), "invalid bootstrap membership");
        crate::kube::tls::ServerTls::validate_bootstrap_identity(data.tls.as_bytes(), &ca)?;
        let returned = crate::kube::join::Token::parse(&data.token)?;
        anyhow::ensure!(returned.ca_hash == token.ca_hash, "the returned join token does not pin the API CA");
    }
    let client_ca_state = data.client_ca_state
        .map(|record| base64::engine::general_purpose::STANDARD.decode(record)).transpose()?;
    anyhow::ensure!(peers.uses_mtls() || client_ca_state.is_none(), "rotated client CA state requires secure peer enrollment");
    std::fs::create_dir_all(data_dir)?;
    if peers.uses_mtls() && let Some(peer) = &data.peer {
        let signer = crate::kube::sa_token::TokenSigner::from_key(&key)?;
        crate::kube::tls::client_ca_rotation::install_bootstrap(data_dir, client_ca_state.as_deref(), data.tls.as_bytes(), &signer)?;
        crate::kube::server::write_private(&data_file(data_dir, "peer-bootstrap.json"), &serde_json::to_vec(peer)?)?;
    }
    crate::kube::server::write_private(&data_file(data_dir, "tls.json"), data.tls.as_bytes())?;
    crate::kube::server::write_private(&data_file(data_dir, "sa.key"), &key)?;
    crate::kube::server::write_private(&data_file(data_dir, "join-token"), data.token.as_bytes())?;
    Ok(data.plugins)
}

/// openraft's warnings and errors (or more: `LITEK8S_RAFT_LOG=info|debug`)
/// on stderr, prefixed `raft:`.
struct RaftLog(tracing::Level);

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        if field.name() == "message" {
            let _ = write!(self.0, " {value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }
}

impl tracing::Subscriber for RaftLog {
    fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
        *m.level() <= self.0 && m.target().starts_with("openraft")
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        eprintln!("raft: {}{}", event.metadata().level(), fields.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

fn raft_config() -> Result<Config> {
    // A follower calls an election after the leader's lease (the max
    // election timeout) plus a random election timeout without a
    // heartbeat: with 300 ms heartbeats a dead leader is replaced in ~5 s.
    // openraft 0.9's core waits for each log flush, so a server whose disk
    // stalls (an SD card, image pulls on the same disk) misses heartbeats
    // meanwhile: shorter timers (LITEK8S_RAFT_HEARTBEAT_MS=100, ~2 s
    // failover) suit fast dedicated disks only. bench/HA.md compares both.
    let heartbeat: u64 = std::env::var("LITEK8S_RAFT_HEARTBEAT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(300).max(20);
    let config = Config {
        cluster_name: "litek8s".into(),
        heartbeat_interval: heartbeat,
        election_timeout_min: heartbeat * 5,
        election_timeout_max: heartbeat * 10,
        // A snapshot every 20k entries; keep some log after it so a
        // follower that was briefly away catches up from the log.
        snapshot_policy: SnapshotPolicy::LogsSinceLast(20_000),
        max_in_snapshot_log_to_keep: 2_000,
        install_snapshot_timeout: 60_000,
        max_payload_entries: 256,
        ..Default::default()
    };
    Ok(config.validate()?)
}

impl Cluster {
    /// Open this server's Raft state and start Raft. A fresh `--cluster-init`
    /// server becomes a one-member cluster (with the objects of a previous
    /// single-server WAL, if any); a fresh joining server waits to be added
    /// ([`Cluster::join`] once it serves).
    pub(super) async fn start(
        opts: &Options,
        store: Arc<Store>,
        ca_pem: &str,
        secret: &str,
        encryption: Option<Arc<Encryption>>,
    ) -> Result<Arc<Self>> {
        let level = match std::env::var("LITEK8S_RAFT_LOG").as_deref() {
            Ok("debug") => tracing::Level::DEBUG,
            Ok("info") => tracing::Level::INFO,
            _ => tracing::Level::WARN,
        };
        let _ = tracing::subscriber::set_global_default(RaftLog(level));
        let raft_dir = opts.data_dir.join("raft");
        let id_path = raft_dir.join("id");
        let existing = recovery::member_id(&id_path)?;
        let pending_path = raft_dir.join("seed-pending");
        let pending = recovery::member_id(&pending_path)?;
        anyhow::ensure!(pending.is_none() || existing.is_none() || pending == existing, "seed and member IDs disagree");
        let fresh = existing.is_none();
        let wal = opts.data_dir.join("objects.wal");
        let wal_import = if fresh && opts.cluster_init && wal.try_exists()? {
            // Validate before even creating raft/: a failed import must not
            // strand an encrypted standalone WAL or change its reader marker.
            let guard = super::recovery::lock_stopped_wal(&wal)?;
            Some((guard, Store::read_wal(&wal)?))
        } else {
            None
        };
        let snap_dir = raft_dir.join("snapshots");
        // Check the snapshot before the log can repair a torn tail or an
        // interrupted WAL import can replace its seed.
        let mut state_machine = sm::StateMachine::open_with_encryption(&snap_dir, store.clone(), encryption.clone())?;
        let snapshot = state_machine.snapshot_log_id();
        anyhow::ensure!(wal_import.is_none() || snapshot.is_none(), "cannot replace an indexed Raft snapshot with a WAL seed");
        let seed = wal_import.is_some() || pending.is_some() || (snapshot.is_none() && sm::snapshot_stamp(&snap_dir)?.is_some());
        let log = log::LogStore::recover(&raft_dir.join("log"), encryption.clone(), snapshot, || {
            anyhow::ensure!(!seed || (opts.cluster_init && opts.join.is_none()), "a restored Raft seed requires --cluster-init");
            anyhow::ensure!(pending.is_none() || sm::snapshot_stamp(&snap_dir)?.is_some(), "missing pending Raft seed");
            Ok(())
        })?;
        let guard_generation = state_machine.guard_generation();
        let peer_tls = opts.peer_tls.clone();
        if let Some(tls) = &peer_tls {
            tls.verify_local_addresses(&opts.advertise, &opts.advertise_raft)?;
        }
        let require_marker = raft_dir.join("peer-mtls-required");
        let required = peer_tls.as_ref().is_some_and(|tls| tls.mode == peer_tls::Mode::Required);
        anyhow::ensure!(required || !require_marker.exists(), "this member already requires peer mTLS");
        let peer_bootstrap: Option<PeerBootstrap> = if peer_tls.is_some() && !raft_dir.join("joined").exists() {
            match crate::kube::server::read_private(&opts.data_dir.join("peer-bootstrap.json")) {
                Ok(bytes) => Some(serde_json::from_slice(&bytes)?),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        let id = existing.or(pending).or_else(|| peer_bootstrap.as_ref().map(|peer| peer.id)).unwrap_or_else(|| sm::rand_u64() >> 1 | 1);
        let peers = Arc::new(Peers::with_peer_tls(ca_pem, secret, peer_tls)?);
        let config = Arc::new(raft_config()?);
        crate::compatibility::record(&opts.data_dir, crate::compatibility::Storage::Raft, false)?;
        if let Some((_guard, (objects, rv))) = wal_import {
            eprintln!("apiserver: moving {} objects (resourceVersion {rv}) from {} into the cluster", objects.len(), wal.display());
            store.restore(objects, rv);
            sm::StateMachine::seed(&snap_dir, &store, Default::default(), encryption.as_deref())?;
            std::fs::rename(&wal, opts.data_dir.join("objects.wal.pre-ha"))?;
            std::fs::File::open(&opts.data_dir)?.sync_all()?;
        }
        if seed && pending.is_none() {
            crate::kube::server::write_private(&pending_path, id.to_string().as_bytes())?;
            std::fs::File::open(&raft_dir)?.sync_all()?;
        }
        sm::clean_abandoned_staging(&snap_dir).context("clean abandoned Raft snapshot staging files")?;
        let log = log.start()?;
        let raft_slot = log.raft_slot();
        let log_reader = log.reader();
        state_machine.set_snapshot_notifier(log.snapshot_notifier());
        // Raft runs on threads of its own: a burst of API work (a chart's
        // CRDs, admission) on a 2-core server must not delay heartbeats
        // into elections.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("raft")
            .enable_all()
            .build()
            .context("failed to start the raft runtime")?;
        let handle = runtime.handle().clone();
        peers.set_raft_runtime(handle.clone());
        // The runtime goes when the server's main runtime does.
        tokio::spawn(async move {
            struct Guard(Option<tokio::runtime::Runtime>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    if let Some(rt) = self.0.take() {
                        rt.shutdown_background();
                    }
                }
            }
            let _guard = Guard(Some(runtime));
            std::future::pending::<()>().await
        });
        let network = Network { peers: peers.clone() };
        let raft = handle
            .spawn(async move { Raft::new(id, config, network, log, state_machine).await })
            .await
            .context("raft runtime")?
            .context("failed to start raft")?;
        peers.set_membership(raft.metrics(), id, peer_bootstrap.clone(), raft_dir.join("joined"));
        // The log store pauses ticks while it saves a vote.
        let _ = raft_slot.set(raft.clone());
        let me = ServerNode { name: opts.name.clone(), addr: opts.advertise.clone(), raft: opts.advertise_raft.clone(), mutation: types::MULTI_MUTATION_GUARD, single_guard_declared: false, enforces_precondition: true };
        if (fresh && opts.cluster_init) || seed {
            if !seed || !raft.is_initialized().await? {
                raft.initialize(BTreeMap::from([(id, me.clone())])).await.context("failed to initialize the cluster")?;
            }
            raft.wait(Some(Duration::from_secs(30)))
                .current_leader(id, "new cluster elects its first server")
                .await
                .context("the new cluster did not elect this server")?;
        }
        if fresh {
            crate::kube::server::write_private(&id_path, id.to_string().as_bytes())?;
            std::fs::File::open(&raft_dir)?.sync_all()?;
        }
        if required && !require_marker.exists() {
            crate::kube::server::write_private(&require_marker, b"required\n")?;
            std::fs::File::open(&raft_dir)?.sync_all()?;
        }
        let (leader_tx, leader_rx) = watch::channel(false);
        let mut metrics = raft.metrics();
        let stopping = watch::channel(false).0;
        let stop_requested = stopping.clone();
        tokio::spawn(async move {
            loop {
                let leading = {
                    let m = metrics.borrow_and_update();
                    if let Err(fatal) = &m.running_state {
                        // Only an explicit shutdown may stop the core normally.
                        // A handoff also drains writes but must keep Raft alive.
                        if matches!(fatal, openraft::error::Fatal::Stopped) && *stop_requested.borrow() {
                            return;
                        }
                        // A stopped Raft is a dead member: exit, so the
                        // service manager restarts it from its disk state.
                        eprintln!("apiserver: raft stopped: {fatal}");
                        if std::env::var_os("LITEK8S_HA_NO_EXIT").is_none() {
                            std::process::exit(70);
                        }
                        return;
                    }
                    m.state == ServerState::Leader && m.current_leader == Some(id)
                };
                leader_tx.send_if_modified(|v| std::mem::replace(v, leading) != leading);
                if metrics.changed().await.is_err() {
                    return;
                }
            }
        });
        let cluster = Arc::new_cyclic(|me| Self {
            id,
            name: opts.name.clone(),
            addr: opts.advertise.clone(),
            raft_addr: opts.advertise_raft.clone(),
            peer_bootstrap,
            raft,
            peers,
            runtime: handle,
            data_dir: opts.data_dir.clone(),
            raft_dir,
            encryption,
            session: sm::rand_u64(),
            seq: AtomicU64::new(0),
            inflight: Mutex::default(),
            store: Arc::downgrade(&store),
            service_writes: Default::default(),
            reads: ReadBatcher::default(),
            leader: leader_rx,
            draining: watch::channel(false).0,
            stopping,
            transfer_gate: Default::default(),
            membership_lock: Default::default(),
            #[cfg(test)]
            before_guarded_write: Default::default(),
            #[cfg(test)]
            before_learner_registration: Default::default(),
            log: log_reader,
            guard_generation,
            leader_contact: AtomicU64::new(0),
            started: std::time::Instant::now(),
            me: me.clone(),
            elections: std::sync::atomic::AtomicBool::new(true),
        });
        if seed {
            tokio::time::timeout(Duration::from_secs(90), cluster.finish_seed())
                .await.context("timed out publishing restored Raft state")??;
        }
        cluster.watch_membership();
        if !seed && !(fresh && opts.cluster_init) {
            cluster.hold_elections_until_leader_heard();
        }
        {
            let publishing = Arc::downgrade(&cluster);
            tokio::spawn(async move { Cluster::publish_precondition_support(publishing).await });
        }
        Ok(cluster)
    }

    /// Ask the cluster at `server` to add this server (it must be serving
    /// Raft RPCs already). Retries until it is a voter.
    pub async fn join(&self, server: &str) -> Result<()> {
        let marker = self.raft_dir.join("joined");
        // A restarted member does not join again, so it does not clear a
        // generation it advertised while leading. Remove it from the cluster
        // before starting an older binary; that binary would keep this marker
        // and would ignore Mutation fences.
        if marker.exists() {
            return Ok(());
        }
        let seed = authority(server);
        let req = MemberRequest {
            id: self.id,
            name: self.name.clone(),
            addr: self.addr.clone(),
            raft: self.raft_addr.clone(),
            mutation: types::MULTI_MUTATION_GUARD,
            enforces_precondition: true,
        };
        let mut delay = Duration::from_secs(1);
        let mut seeds = self.peer_bootstrap.iter().flat_map(|bootstrap| bootstrap.voters.values().map(|node| node.addr.as_str())).cycle();
        loop {
            let target = seeds.next().unwrap_or(&seed);
            let addr = if self.peers.uses_mtls() {
                self.peers.call_json::<ClusterStatus>(target, Method::GET, "/servers", &json!({}), Duration::from_secs(5))
                    .await.ok().and_then(|status| status.servers.into_iter().find(|peer| peer.leader).map(|peer| peer.addr))
                    .unwrap_or_else(|| target.to_string())
            } else { seed.clone() };
            match self.peers.call_json::<Value>(&addr, Method::POST, "/members", &Admission::local(&req), Duration::from_secs(900)).await {
                Ok(_) => break,
                Err(e) => {
                    eprintln!("apiserver: joining the cluster at {server}: {e:#}; retrying");
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(15));
                }
            }
        }
        crate::kube::server::write_private(&marker, b"")?;
        std::fs::File::open(&self.raft_dir)?.sync_all()?;
        eprintln!("apiserver: joined the cluster as a voter (id {:x})", self.id);
        Ok(())
    }

    /// Stop electing ourselves once removed from the cluster: a removed
    /// server's elections would only disrupt the others.
    fn watch_membership(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let mut metrics = self.raft.metrics();
        tokio::spawn(async move {
            let mut was_member = false;
            loop {
                let Some(c) = me.upgrade() else { return };
                let member = metrics.borrow_and_update().membership_config.membership().voter_ids().any(|v| v == c.id);
                if was_member && !member {
                    eprintln!("apiserver: this server was removed from the cluster; stop it (its data dir no longer belongs to a cluster member)");
                    c.set_elections(false);
                }
                was_member |= member;
                drop(c);
                if metrics.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    /// Allow or stop this server's elections.
    fn set_elections(&self, on: bool) {
        self.raft.runtime_config().elect(on);
        if self.elections.swap(on, Ordering::Relaxed) != on {
            eprintln!("apiserver: {} elections on {}", if on { "allowing" } else { "holding" }, self.name);
        }
    }

    /// A server that just (re)started does not call an election until it
    /// has heard from the leader or a few seconds passed without one: Raft
    /// without pre-vote would otherwise depose a healthy leader every time a
    /// follower restarts (its term goes up and the leader steps down when it
    /// sees it). Nor before it sees itself as a voter: a joining server is a
    /// learner until the leader promotes it, and a removed one stays held.
    /// (Deciding "removed" from one look at the membership held a server
    /// that had just joined forever: the leader commits the promotion before
    /// the new voter has the entry. With the longer log, it then stopped the
    /// others from ever electing a leader without it.)
    fn hold_elections_until_leader_heard(self: &Arc<Self>) {
        self.set_elections(false);
        let me = Arc::downgrade(self);
        let mut metrics = self.raft.metrics();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
            while tokio::time::Instant::now() < deadline {
                let Some(c) = me.upgrade() else { return };
                if c.leader_contact.load(Ordering::Relaxed) > 0 {
                    break;
                }
                drop(c);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            loop {
                let Some(c) = me.upgrade() else { return };
                if metrics.borrow_and_update().membership_config.membership().voter_ids().any(|v| v == c.id) {
                    c.set_elections(true);
                    return;
                }
                drop(c);
                if metrics.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    pub fn is_leader(&self) -> bool {
        *self.leader.borrow()
    }

    /// Wait until Raft's state changes (an election ends, a leader is
    /// heard) or `max` passes. `Raft::metrics()` clones a receiver openraft
    /// never marks as seen, so its `changed()` returns at once: without
    /// marking the current state seen first, a loop waiting for a leader
    /// spins a core.
    pub async fn raft_changed(&self, max: Duration) {
        let mut m = self.raft.metrics();
        m.borrow_and_update();
        let _ = tokio::time::timeout(max, m.changed()).await;
    }

    pub fn leader_id(&self) -> Option<u64> {
        self.raft.metrics().borrow().current_leader
    }

    // metrics() clones a receiver which may already have unseen updates.
    // changed() on a fresh clone can therefore return immediately on every
    // retry. Wait for a different leader, even if log or vote metrics change.
    async fn wait_for_leader_change(&self, previous: Option<u64>, remaining: Duration) -> Result<(), String> {
        let mut metrics = self.raft.metrics();
        let change = metrics.wait_for(|m| m.current_leader != previous || m.running_state.is_err());
        match tokio::time::timeout(Duration::from_millis(200).min(remaining), change).await {
            Err(_) => Ok(()), // Retry the same leader after a transient failure.
            Ok(Ok(m)) if m.running_state.is_ok() => Ok(()),
            _ => Err("Raft stopped while waiting for a leader".into()),
        }
    }

    pub(crate) fn accepts_legacy_peer(&self) -> bool {
        self.peers.peer_tls.as_ref().is_none_or(|tls| tls.mode != peer_tls::Mode::Required)
    }

    pub(crate) fn peer_member(&self, name: &str) -> Option<u64> {
        let metrics = self.raft.metrics();
        let metrics = metrics.borrow();
        metrics.membership_config.membership().nodes().find(|(_, node)| node.name == name).map(|(id, _)| *id)
    }

    fn raft_sender(&self, name: &str) -> Option<u64> {
        let metrics = self.raft.metrics();
        let metrics = metrics.borrow();
        let membership = metrics.membership_config.membership();
        if let Some(id) = membership.voter_ids().find(|id| membership.get_node(id).is_some_and(|node| node.name == name)) {
            return Some(id);
        }
        if membership.get_node(&self.id).is_none() && !self.raft_dir.join("joined").exists() {
            return self.peer_bootstrap.as_ref()?.voters.iter().find(|(_, voter)| voter.name == name).map(|(id, _)| *id);
        }
        None
    }

    fn peer_voters(&self) -> BTreeMap<u64, ServerNode> {
        let metrics = self.raft.metrics();
        let metrics = metrics.borrow();
        let membership = metrics.membership_config.membership();
        membership.voter_ids().filter_map(|id| Some((id, membership.get_node(&id)?.clone()))).collect()
    }

    fn raft_addr_of(&self, id: u64) -> Option<String> {
        self.raft.metrics().borrow().membership_config.membership().get_node(&id).map(|n| n.raft_addr())
    }

    fn addr_of(&self, id: u64) -> Option<String> {
        self.raft.metrics().borrow().membership_config.membership().get_node(&id).map(|n| n.addr.clone())
    }

    /// The leader's address, when there is one and it is not us.
    pub fn leader_addr(&self) -> Option<String> {
        let leader = self.leader_id()?;
        if leader == self.id {
            return None;
        }
        self.addr_of(leader)
    }

    /// The name of the server at `name`'s address.
    pub fn server_addr(&self, name: &str) -> Option<String> {
        let metrics = self.raft.metrics().borrow().clone();
        let membership = metrics.membership_config.membership();
        membership.nodes().find(|(_, n)| n.name == name).map(|(_, n)| n.addr.clone())
    }

    /// The addresses of the other servers of the membership.
    pub fn peer_addrs(&self) -> Vec<String> {
        self.peer_servers().into_iter().map(|(_, addr)| addr).collect()
    }

    /// The other servers of the membership: (name, address).
    pub fn peer_servers(&self) -> Vec<(String, String)> {
        let metrics = self.raft.metrics().borrow().clone();
        metrics.membership_config.membership().nodes().filter(|(id, _)| **id != self.id).map(|(_, n)| (n.name.clone(), n.addr.clone())).collect()
    }

    pub fn last_applied(&self) -> u64 {
        self.raft.metrics().borrow().last_applied.map(|l| l.index).unwrap_or(0)
    }

    /// Wait until this server has applied the log up to `index`.
    pub async fn wait_applied(&self, index: u64, timeout: Duration) -> bool {
        if self.last_applied() >= index {
            return true;
        }
        self.raft.wait(Some(timeout)).applied_index_at_least(Some(index), "catch up").await.is_ok()
    }

    /// Ready to serve: a leader is known and this server has applied
    /// everything it has heard is committed.
    pub fn ready(&self) -> bool {
        if *self.draining.borrow() { return false; }
        let m = self.raft.metrics().borrow().clone();
        // Twice the longest a follower waits before calling an election: a
        // slow disk flush is not being cut off.
        let limit = 2 * self.raft.config().election_timeout_max;
        match m.current_leader {
            // A leader that has not heard from a quorum lately is likely
            // cut off: let load balancers send clients elsewhere.
            Some(l) if l == self.id => m.millis_since_quorum_ack.is_some_and(|ms| ms < limit) || m.membership_config.membership().voter_ids().count() == 1,
            // A follower the leader has not reached lately: an election, or
            // this server is cut off.
            Some(_) => (self.started.elapsed().as_millis() as u64).saturating_sub(self.leader_contact.load(Ordering::Relaxed)) < limit,
            None => false,
        }
    }

    async fn propose_with_service_ports(&self, mut mutation: Mutation, object: Value) -> Result<Value, StoreError> {
        // The whole HTTP request already runs on the leader. Serialize the
        // allocation check and proposal there.
        let guard = self.service_writes.clone().lock_owned().await;
        let unavailable = |why: &str| StoreError::Unavailable(why.into());
        let metrics = self.raft.metrics();
        let term = metrics.borrow().current_term;
        let index = tokio::time::timeout(READ_TIMEOUT, self.leader_read_index()).await
            .map_err(|_| unavailable("timed out confirming the Service writer"))?
            .map_err(StoreError::Unavailable)?;
        // A prior proposal could have outlived its HTTP request. Include all
        // entries already in the local log in the allocation check.
        if !self.wait_applied(index, READ_TIMEOUT).await {
            return Err(unavailable("timed out waiting for pending Service writes"));
        }
        let store = self.store.upgrade().ok_or_else(|| unavailable("this server is shutting down"))?;
        let revision_pinned = mutation.kind == MutationKind::Update && mutation.expected_rv.is_some();
        if store.check_service_write_ports(&mutation, &object)? || !revision_pinned {
            // Fence new allocations and unconditional updates. An update
            // that retains its ports can instead rely on its revision check.
            mutation.term.get_or_insert(term);
        }
        self.propose_in_term(mutation, true, Some((term, guard))).await
    }

    async fn propose(&self, mutation: Mutation, leader_only: bool) -> Result<Value, StoreError> {
        self.propose_in_term(mutation, leader_only, None).await
    }

    async fn propose_in_term(&self, mutation: Mutation, leader_only: bool, service_write: Option<(u64, OwnedMutexGuard<()>)>) -> Result<Value, StoreError> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let acked = {
            let mut inflight = self.inflight.lock().unwrap();
            inflight.insert(seq);
            *inflight.first().unwrap()
        };
        let cmd = Command { session: self.session, seq, acked, mutation };
        let result = self.propose_command(cmd, leader_only, service_write).await;
        self.inflight.lock().unwrap().remove(&seq);
        result
    }

    fn is_fenced_worker_write(mutation: &Mutation) -> bool {
        mutation.term.is_none()
            && mutation.guard.iter().chain(mutation.guards.iter())
                .any(|guard| super::join::is_worker_credential_key(&guard.key)
                    || super::join::is_worker_credential_key(&mutation.key)
                        && guard.key.group.is_empty() && guard.key.resource == "nodes")
    }

    async fn propose_command(&self, cmd: Command, leader_only: bool, service_write: Option<(u64, OwnedMutexGuard<()>)>) -> Result<Value, StoreError> {
        if *self.draining.borrow() {
            return Err(StoreError::Unavailable("leadership handoff in progress".into()));
        }
        let expected_term = service_write.as_ref().map(|(term, _)| *term);
        let event_guarded = types::event_guard_generation(&cmd.mutation) != 0;
        let worker_guarded = Self::is_fenced_worker_write(&cmd.mutation);
        if types::mutation_generation(&cmd.mutation) != 0 && (!worker_guarded || leader_only) {
            // Guarded writes were constructed against a local snapshot. A
            // new leader must rerun the original request, and older peers
            // can decode a legacy /propose without enforcing its guards.
            let term = {
                let metrics = self.raft.metrics();
                let m = metrics.borrow();
                if m.current_leader != Some(self.id) {
                    return Err(StoreError::Unavailable("this server is not the leader".into()));
                }
                let term = cmd.mutation.term.or(expected_term).unwrap_or(m.current_term);
                if expected_term.is_some_and(|expected| expected != term) {
                    return Err(StoreError::Unavailable("Service allocation leadership changed, retry the request".into()));
                }
                term
            };
            let guard = service_write.map(|(_, guard)| guard);
            return tokio::time::timeout(PROPOSE_TIMEOUT, self.write_guarded_command(cmd, term, guard))
                .await.map_err(|_| StoreError::Unavailable("timed out waiting for the write to commit".into()))??
                .result;
        }
        let deadline = tokio::time::Instant::now() + PROPOSE_TIMEOUT;
        let mut last_error = String::from("no leader");
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(StoreError::Unavailable(format!("timed out: {last_error}")));
            }
            let remaining = deadline - now;
            if let Some(term) = expected_term {
                let metrics = self.raft.metrics();
                let metrics = metrics.borrow();
                if metrics.current_term != term || metrics.current_leader != Some(self.id) {
                    return Err(StoreError::Unavailable("Service allocation leadership changed, retry the request".into()));
                }
            }
            let leader = self.leader_id();
            if leader == Some(self.id) {
                if *self.draining.borrow() {
                    return Err(StoreError::Unavailable("leadership handoff in progress".into()));
                }
                if event_guarded || worker_guarded {
                    let term = expected_term.unwrap_or_else(|| self.raft.metrics().borrow().current_term);
                    let guard = service_write.map(|(_, guard)| guard);
                    return tokio::time::timeout(remaining, self.write_guarded_command(cmd, term, guard))
                        .await.map_err(|_| StoreError::Unavailable("timed out waiting for the write to commit".into()))??
                        .result;
                }
                let result = {
                    let _permit = self.transfer_permit().map_err(StoreError::Unavailable)?;
                    tokio::time::timeout(remaining, self.raft.client_write(cmd.clone().into())).await
                };
                match result {
                    Err(_) => return Err(StoreError::Unavailable("timed out waiting for the write to commit".into())),
                    Ok(Ok(resp)) => return resp.data.0.unwrap_or_else(|| Err(StoreError::Unavailable("no result".into()))),
                    Ok(Err(RaftError::APIError(ClientWriteError::ForwardToLeader(_)))) => {
                        if leader_only {
                            return Err(StoreError::Unavailable("this server is no longer the leader".into()));
                        }
                        last_error = "leadership changed".into();
                    }
                    Ok(Err(error)) => last_error = error.to_string(),
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            if leader_only {
                return Err(StoreError::Unavailable("this server is not the leader".into()));
            }
            // Node agents can record Events on a follower. Legacy Raft
            // receivers ignore Event guards, so only use the shared proposal
            // RPC once the destination membership has advertised support.
            let addr = if let Some(leader) = leader.filter(|_| event_guarded) {
                let metrics = self.raft.metrics();
                let metrics = metrics.borrow();
                if metrics.current_leader != Some(leader) {
                    continue;
                }
                let membership = metrics.membership_config.membership();
                if !types::every_member_applies(membership.nodes().map(|(_, node)| node), 0, true) {
                    return Err(mixed_cluster_guard_error());
                }
                membership.get_node(&leader).map(ServerNode::raft_addr)
            } else {
                leader.and_then(|l| self.raft_addr_of(l))
            };
            let Some(addr) = addr else {
                // No leader (an election): wait for one.
                self.wait_for_leader_change(leader, remaining).await.map_err(StoreError::Unavailable)?;
                continue;
            };
            let path = if worker_guarded { "/propose-worker" } else { "/propose" };
            match self.peers.call_json_on::<ProposeAnswer>(net::Lane::Raft, &addr, Method::POST, path, &cmd, remaining).await {
                Ok(answer) => {
                    // Read-your-writes: answer once this server has it too.
                    let left = deadline.saturating_duration_since(tokio::time::Instant::now()).max(Duration::from_secs(1));
                    if !self.wait_applied(answer.index, left).await {
                        return Err(StoreError::Unavailable("committed, but this server has not caught up".into()));
                    }
                    return answer.result;
                }
                Err(e) => {
                    last_error = format!("{e:#}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    async fn write_guarded_command(&self, cmd: Command, term: u64, service_write: Option<OwnedMutexGuard<()>>) -> Result<ProposeAnswer, StoreError> {
        let required = types::mutation_generation(&cmd.mutation);
        let needs_precondition = types::event_guard_generation(&cmd.mutation) != 0;
        let cluster = self.me.upgrade().ok_or_else(|| StoreError::Unavailable("this server is shutting down".into()))?;
        // Keep both the membership lock and any Service allocation lock
        // until Raft answers, even if the client times out.
        self.runtime.spawn(async move {
            let _service_write = service_write;
            let _membership = cluster.membership_lock.lock().await;
            cluster.raft.with_raft_state(move |state| {
                if state.server_state != ServerState::Leader || state.vote_ref().leader_id.term != term {
                    return Err(StoreError::Unavailable("this server is no longer the leader in the proposing term".into()));
                }
                let membership = state.membership_state.effective().membership();
                if needs_precondition && !types::every_member_applies(membership.nodes().map(|(_, node)| node), 0, true) {
                    return Err(mixed_cluster_guard_error());
                }
                if required != 0 && !types::every_member_applies(membership.nodes().map(|(_, node)| node), required, false) {
                    return Err(StoreError::Conflict);
                }
                Ok(())
            }).await.map_err(|e| StoreError::Unavailable(e.to_string()))??;
            #[cfg(test)]
            {
                let pause = cluster.before_guarded_write.lock().unwrap().take();
                if let Some((checked, resume)) = pause {
                    let _ = checked.send(());
                    let _ = resume.await;
                }
            }
            let proposal = Entry::checked(EntryPayload::Normal(Box::new(cmd)), term);
            let response = cluster.raft.client_write(proposal).await.map_err(|e| StoreError::Unavailable(e.to_string()))?;
            // A blank response means Raft accepted the proposal in a later term.
            let result = response.data.0.unwrap_or(Err(StoreError::Conflict));
            Ok(ProposeAnswer { result, index: response.log_id.index })
        }).await.map_err(|e| StoreError::Unavailable(e.to_string()))?
    }

    /// The linearizable read barrier: returns once this server's store
    /// reflects every write committed before the call.
    pub async fn read_barrier(&self) -> Result<(), String> {
        let index = tokio::time::timeout(READ_TIMEOUT, self.reads.get(|| self.read_index()))
            .await
            .map_err(|_| "timed out confirming the leader".to_string())??;
        if self.wait_applied(index, READ_TIMEOUT).await { Ok(()) } else { Err("timed out catching up with the leader".into()) }
    }

    /// Ask the leader (or be it) for the read index. Through an election
    /// (a dead leader, a quorum check that timed out) it keeps trying until
    /// the read barrier's deadline instead of failing the read.
    async fn read_index(&self) -> Result<u64, String> {
        let deadline = tokio::time::Instant::now() + READ_TIMEOUT - Duration::from_millis(500);
        loop {
            let leader = self.leader_id();
            let attempt = match leader {
                Some(l) if l == self.id => self.leader_read_index().await,
                Some(l) => match self.raft_addr_of(l) {
                    Some(addr) => self
                        .peers
                        .call_json_on::<Value>(net::Lane::Raft, &addr, Method::POST, "/readindex", &json!({}), Duration::from_secs(3))
                        .await
                        .map_err(|e| format!("{e:#}"))
                        .and_then(|v| v["index"].as_u64().ok_or_else(|| format!("leader answered {v}"))),
                    None => Err("unknown leader address".into()),
                },
                None => Err("no leader".into()),
            };
            match attempt {
                Ok(index) => return Ok(index),
                Err(e) if tokio::time::Instant::now() >= deadline => return Err(e),
                Err(_) => {}
            }
            self.wait_for_leader_change(leader, deadline.saturating_duration_since(tokio::time::Instant::now())).await?;
        }
    }

    /// The read index on the leader: what openraft confirms with a
    /// heartbeat round, and at least the leader's last log index as the read
    /// arrived. openraft's own (the larger of the commit index and its term's
    /// first entry) is not enough after a restart: a leader that comes back
    /// before anyone else is elected resumes its term, with the commit index
    /// it last saved, and would serve reads missing writes it acknowledged.
    /// Every committed entry is in a leader's log, so waiting for its last
    /// one to apply covers them (at the price of waiting for writes in flight).
    async fn leader_read_index(&self) -> Result<u64, String> {
        let _permit = self.transfer_permit()?;
        let last = self.raft.metrics().borrow().last_log_index.unwrap_or(0);
        let (read, _) = self.raft.get_read_log_id().await.map_err(|e| e.to_string())?;
        Ok(read.map(|l| l.index).unwrap_or(0).max(last))
    }

    /// Run the future `make` returns while this server leads, with leader-only
    /// writes; stop it (drop it) when leadership is lost, start it again on
    /// the next term this server wins.
    pub async fn run_while_leader<F, Fut>(self: Arc<Self>, make: F)
    where
        F: Fn() -> Fut,
        Fut: Future<Output = ()>,
    {
        let mut leader = self.leader.clone();
        let mut draining = self.drain_signal();
        loop {
            if draining.wait_for(|draining| !*draining).await.is_err() { return; }
            if leader.wait_for(|l| *l).await.is_err() {
                return;
            }
            // Apply everything earlier terms committed before acting on it.
            if let Err(e) = self.read_barrier().await {
                eprintln!("apiserver: leader could not confirm its term: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
            eprintln!("apiserver: this server is the leader; starting controllers");
            // Refresh this member's guard generation before singletons write.
            // Other members do the same when they lead. Until every member
            // has, guarded mutations stay out of the log.
            if let Err(e) = self.advertise_mutation_guard().await {
                eprintln!("apiserver: could not advertise mutation guard support: {e:#}");
            }
            let work = LEADER_ONLY.scope((), make());
            tokio::select! {
                biased;
                _ = draining.wait_for(|d| *d) => eprintln!("apiserver: draining leader; controllers stopped"),
                _ = leader.wait_for(|l| !*l) => eprintln!("apiserver: no longer the leader; controllers stopped"),
                _ = work => {}
            }
        }
    }

    pub fn status(&self) -> ClusterStatus {
        let m = self.raft.metrics().borrow().clone();
        let membership = m.membership_config.membership();
        let voters: BTreeSet<u64> = membership.voter_ids().collect();
        let servers = membership
            .nodes()
            .map(|(id, n)| ServerInfo {
                id: *id,
                name: n.name.clone(),
                addr: n.addr.clone(),
                voter: voters.contains(id),
                leader: m.current_leader == Some(*id),
                matched: m.replication.as_ref().and_then(|r| r.get(id).cloned().flatten()).map(|l| l.index).or_else(|| {
                    (*id == self.id && m.current_leader == Some(self.id)).then(|| m.last_log_index).flatten()
                }),
            })
            .collect();
        let raft = match &m.running_state {
            Ok(()) => "ok".to_string(),
            Err(e) => e.to_string(),
        };
        let heard = self.leader_contact.load(Ordering::Relaxed);
        ClusterStatus {
            raft,
            servers,
            term: m.current_term,
            last_log_index: m.last_log_index,
            applied: m.last_applied.map(|l| l.index),
            state: format!("{:?}", m.state),
            vote: m.vote.to_string(),
            leader_heard_ms_ago: (heard > 0).then(|| (self.started.elapsed().as_millis() as u64).saturating_sub(heard)),
            elections: self.elections.load(Ordering::Relaxed),
        }
    }

    #[cfg(test)]
    async fn add_member(&self, req: MemberRequest) -> Result<()> {
        self.admit_member(req, READ_TIMEOUT, None).await
    }

    #[cfg(test)]
    async fn add_member_wait(&self, req: MemberRequest, catch_up_timeout: Duration) -> Result<()> {
        self.admit_member(req, catch_up_timeout, None).await
    }

    async fn admit_member(&self, req: MemberRequest, catch_up_timeout: Duration, peer: Option<&peer_tls::Identity>) -> Result<()> {
        let node = req.node();
        let generation = node.guard_generation();
        let (term, registration, floor) = {
            let _one_at_a_time = self.membership_lock.lock().await;
            let (term, membership) = self.raft.with_raft_state(|state| {
                (state.server_state == ServerState::Leader).then(|| {
                    (state.vote_ref().leader_id.term, state.membership_state.effective().clone())
                })
            }).await?.context("only the leader can admit a learner")?;
            if !node.enforces_precondition {
                // A prior-term proposal can still commit after this process
                // becomes leader. Apply through the read index before checking
                // the durable Event guard requirement, under the proposal lock.
                let index = tokio::time::timeout(READ_TIMEOUT, self.leader_read_index())
                    .await?.map_err(anyhow::Error::msg)?;
                anyhow::ensure!(self.wait_applied(index, READ_TIMEOUT).await, "Raft did not catch up before admitting a learner");
                let required = self.guard_generation.load(Ordering::Acquire);
                anyhow::ensure!(required < EVENT_GUARD_GENERATION,
                    "server {} lacks Event mutation guards, but the Raft history requires Event guard generation {required}", req.name);
            }
            let registration = *membership.log_id();
            let membership = membership.membership();
            let existing = membership.get_node(&req.id);
            if let Some(peer) = peer {
                let index = self.leader_read_index().await.map_err(anyhow::Error::msg)?;
                anyhow::ensure!(self.wait_applied(index, READ_TIMEOUT).await, "could not verify peer enrollment");
                anyhow::ensure!(existing.is_none_or(|old| old.name == node.name && old.addr == node.addr && old.raft_addr() == node.raft_addr()),
                    "enrollment cannot change an existing member's identity or addresses");
                anyhow::ensure!(!membership.nodes().any(|(id, old)| *id != req.id
                    && (old.name == node.name || old.addr == node.addr || old.raft_addr() == node.raft_addr())),
                    "a current member already uses that peer name or address");
                let store = self.store.upgrade().context("peer enrollment store is unavailable")?;
                let record = store.get(&enrollment::key(req.id));
                anyhow::ensure!((existing.is_some() || store.get(&enrollment::retired_name(&req.name)).is_none())
                    && record.as_ref().is_none_or(|record| !enrollment::revoked(record))
                    && (existing.is_some() || record.as_ref().is_some_and(|record| enrollment::permits(record, peer))),
                    "the server does not have a valid enrollment");
            }
            if existing.is_some_and(|old| generation < old.guard_generation()
                || (old.enforces_precondition && !node.enforces_precondition)) {
                bail!("server {} must be removed before joining with an older binary", req.name);
            }
            if membership.voter_ids().any(|v| v == req.id) {
                if let Some(old) = existing.filter(|old| (generation > old.guard_generation()
                    || node.enforces_precondition != old.enforces_precondition)
                    && old.addr == node.addr && old.raft_addr() == node.raft_addr())
                {
                    let updated = ServerNode {
                        mutation: node.mutation,
                        single_guard_declared: node.single_guard_declared,
                        enforces_precondition: node.enforces_precondition,
                        ..old.clone()
                    };
                    self.record_server_node(req.id, updated, term, &_one_at_a_time).await?;
                }
                return Ok(());
            }
            if existing == Some(&node) {
                // Re-registering would reset replication, potentially
                // aborting a snapshot that outlasted the previous wait.
                let registration = registration.context("learner membership has no log entry")?;
                (term, registration, registration.index)
            } else {
                // Replication starts at registration. Compact entries an older
                // binary cannot apply before recording it in membership.
                let snapshot_floor = self.prepare_learner_log(generation).await?;
                anyhow::ensure!(self.raft.with_raft_state(move |state| {
                    state.server_state == ServerState::Leader && state.vote_ref().leader_id.term == term
                }).await?, "leadership changed before registering server {}", req.name);
                let stale: BTreeSet<u64> = membership.nodes().filter(|(id, n)| **id != req.id && (n.name == req.name || n.addr == req.addr)).map(|(id, _)| *id).collect();
                if !stale.is_empty() {
                    eprintln!("apiserver: replacing the old member(s) {stale:x?} of server {}", req.name);
                    let voters: BTreeSet<_> = membership.voter_ids().filter(|id| stale.contains(id)).collect();
                    if !voters.is_empty() {
                        self.raft.change_membership(ChangeMembers::RemoveVoters(voters), false).await?;
                    }
                    // RemoveVoters also removes voter records with retain=false.
                    // A previous attempt may instead have left just a learner.
                    let learners: BTreeSet<_> = membership.learner_ids().filter(|id| stale.contains(id)).collect();
                    if !learners.is_empty() {
                        self.raft.change_membership(ChangeMembers::RemoveNodes(learners), false).await?;
                    }
                }
                eprintln!("apiserver: adding server {} ({}) as a learner", req.name, req.addr);
                let registered = self.record_server_node(req.id, node.clone(), term, &_one_at_a_time).await?;
                (term, registered, snapshot_floor.unwrap_or(0).max(registered.index))
            }
        };

        // The learner's capability is now in effective membership. Let
        // guarded proposals proceed while this learner catches up.
        let valid_leader = |m: &openraft::RaftMetrics<u64, ServerNode>| m.current_leader == Some(self.id) && m.current_term == term;
        let lag_threshold = self.raft.config().replication_lag_threshold;
        let caught_up = |m: &openraft::RaftMetrics<u64, ServerNode>| {
            m.replication.as_ref().and_then(|r| r.get(&req.id).copied().flatten()).is_some_and(|id| {
                id.index >= floor && m.last_log_index.unwrap_or(0).saturating_sub(id.index) <= lag_threshold
            })
        };
        self.raft.wait(Some(catch_up_timeout)).metrics(|m| {
            !valid_leader(m)
                || (m.membership_config.log_id().is_some_and(|logged| logged.index >= registration.index)
                    && (m.membership_config.membership().get_node(&req.id) != Some(&node) || caught_up(m)))
        }, "learner catches up to its membership entry").await?;

        let _one_at_a_time = self.membership_lock.lock().await;
        let metrics = self.raft.metrics().borrow().clone();
        let id = req.id;
        let expected = node.clone();
        let (same_term, still_member, already_voter) = self.raft.with_raft_state(move |state| {
            let membership = state.membership_state.effective().membership();
            (
                state.server_state == ServerState::Leader && state.vote_ref().leader_id.term == term,
                membership.get_node(&id) == Some(&expected),
                membership.voter_ids().any(|v| v == id),
            )
        }).await?;
        if !same_term || !valid_leader(&metrics) {
            bail!("leadership changed while server {} was catching up", req.name);
        }
        if !still_member || !caught_up(&metrics) {
            bail!("server {} must rejoin before promotion", req.name);
        }
        if already_voter {
            return Ok(());
        }
        self.raft.change_membership(ChangeMembers::AddVoterIds(BTreeSet::from([req.id])), false).await?;
        eprintln!("apiserver: server {} is a voter", req.name);
        Ok(())
    }

    async fn record_server_node(
        &self,
        id: u64,
        node: ServerNode,
        term: u64,
        _membership_lock: &tokio::sync::MutexGuard<'_, ()>,
    ) -> Result<LogId<u64>> {
        let name = node.name.clone();
        let membership = self.raft.with_raft_state(move |state| {
            anyhow::ensure!(state.server_state == ServerState::Leader && state.vote_ref().leader_id.term == term,
                "leadership changed before registering server {}", node.name);
            let effective = state.membership_state.effective();
            // Like OpenRaft's membership API, require a committed base
            // configuration. This update preserves the voter sets.
            anyhow::ensure!(effective.log_id() == state.membership_state.committed().log_id(),
                "a membership change is still in progress");
            let membership = effective.membership();
            let mut nodes: BTreeMap<_, _> = membership.nodes().map(|(id, node)| (*id, node.clone())).collect();
            nodes.insert(id, node);
            Ok::<_, anyhow::Error>(Membership::new(membership.get_joint_config().clone(), nodes))
        }).await??;
        #[cfg(test)]
        {
            let pause = self.before_learner_registration.lock().unwrap().take();
            if let Some((checked, resume)) = pause {
                let _ = checked.send(());
                let _ = resume.await;
            }
        }
        // The caller holds the membership lock, so only a change of term
        // can invalidate this check before the core assigns the log ID.
        // client_write can return a blank; change_membership requires a
        // membership response and would attempt to unwrap it.
        let response = self.raft.client_write(Entry::checked(EntryPayload::Membership(membership), term)).await?;
        anyhow::ensure!(response.membership.is_some(), "leadership changed before registering server {name}");
        Ok(response.log_id)
    }

    async fn prepare_learner_log(&self, generation: u32) -> Result<Option<u64>> {
        if generation >= types::MULTI_MUTATION_GUARD {
            return Ok(None);
        }
        if let Some(index) = self.log.last_incompatible(generation) {
            let wait = self.raft.wait(Some(READ_TIMEOUT));
            wait.applied_index_at_least(Some(index), "apply guarded log entries before admitting a learner").await?;
            if self.raft.metrics().borrow().snapshot.is_none_or(|snap| snap.index < index) {
                self.raft.trigger().snapshot().await?;
                wait.metrics(|m| m.snapshot.is_some_and(|snap| snap.index >= index), "snapshot guarded log entries").await?;
            }
            self.raft.trigger().purge_log(index).await?;
            wait.metrics(|m| m.purged.is_some_and(|purged| purged.index >= index), "purge guarded log entries").await?;
        }
        Ok(self.raft.metrics().borrow().purged.map(|id| id.index))
    }

    fn self_enforces_precondition(&self) -> bool {
        let metrics = self.raft.metrics();
        let metrics = metrics.borrow();
        metrics
            .membership_config
            .membership()
            .nodes()
            .any(|(id, node)| *id == self.id && node.enforces_precondition)
    }

    async fn note_precondition_support(&self, id: u64) -> Result<()> {
        let membership = self.membership_lock.lock().await;
        let Some((term, mut node)) = self.member_record(id).await?
        else {
            bail!("server {id:x} is not a cluster member");
        };
        if node.enforces_precondition {
            return Ok(());
        }
        node.enforces_precondition = true;
        self.record_server_node(id, node, term, &membership).await?;
        Ok(())
    }

    async fn member_record(&self, id: u64) -> Result<Option<(u64, ServerNode)>> {
        Ok(self.raft.with_raft_state(move |state| {
            let node = state.membership_state.effective().membership().get_node(&id)?;
            Some((state.vote_ref().leader_id.term, node.clone()))
        }).await?)
    }

    async fn publish_precondition_support(weak: Weak<Self>) {
        let mut delay = Duration::from_millis(200);
        let mut logged = false;
        let mut attempts = 0u32;
        while let Some(cluster) = weak.upgrade() {
            let mut metrics = cluster.raft.metrics();
            metrics.borrow_and_update();
            if metrics.borrow().running_state.is_err() {
                return;
            }
            if cluster.self_enforces_precondition() {
                delay = Duration::from_millis(200);
                attempts = 0;
                logged = false;
                drop(cluster);
                if metrics.changed().await.is_err() {
                    return;
                }
                continue;
            }
            if cluster.is_leader() {
                let _ = cluster.note_precondition_support(cluster.id).await;
            } else if let Some(addr) = cluster.leader_addr() {
                let _ = cluster
                    .peers
                    .call_json::<Value>(
                        &addr,
                        Method::POST,
                        "/members/capability",
                        &CapabilityRequest { id: cluster.id },
                        Duration::from_secs(5),
                    )
                    .await;
            }
            if cluster.self_enforces_precondition() {
                continue;
            }
            attempts = attempts.saturating_add(1);
            if !logged && attempts >= 30 {
                eprintln!("apiserver: still waiting to publish Mutation precondition support");
                logged = true;
            }
            drop(cluster);
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(5));
        }
    }

    async fn remove_member(&self, name: &str) -> Result<()> {
        let _one_at_a_time = self.membership_lock.lock().await;
        let membership = self.raft.metrics().borrow().membership_config.membership().clone();
        let ids: BTreeSet<u64> = membership.nodes().filter(|(_, n)| n.name == name).map(|(id, _)| *id).collect();
        if ids.is_empty() {
            bail!("no server named {name}");
        }
        let store = self.store.upgrade().context("peer enrollment store is unavailable")?;
        match store.create(enrollment::retired_name(name), json!({"metadata": {}})) {
            Ok(_) | Err(StoreError::AlreadyExists) => {}
            Err(error) => bail!("could not retire the peer identity: {error:?}"),
        }
        for id in &ids {
            let key = enrollment::key(*id);
            if let Some(mut record) = store.get(&key) {
                let expected = crate::kube::store::resource_version(&record);
                if !enrollment::revoked(&record) {
                    record["revoked"] = json!(true);
                    store.update(key, record, expected).map_err(|error| anyhow::anyhow!("could not revoke server enrollment: {error:?}"))?;
                }
            }
        }
        if ids.contains(&self.id) && membership.voter_ids().count() > 1 {
            // Hand leadership over first: a leader removing itself steps
            // down only after the change commits.
            eprintln!("apiserver: removing this server (the leader) from the cluster");
        }
        let voters: BTreeSet<u64> = membership.voter_ids().filter(|v| ids.contains(v)).collect();
        if !voters.is_empty() {
            self.raft.change_membership(ChangeMembers::RemoveVoters(voters), false).await?;
        }
        let learners: BTreeSet<u64> = self.raft.metrics().borrow().membership_config.membership().learner_ids().filter(|l| ids.contains(l)).collect();
        if !learners.is_empty() {
            self.raft.change_membership(ChangeMembers::RemoveNodes(learners), false).await?;
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        // Reject new proposals and retries before stopping the Raft core.
        // A controller may otherwise retry each write for PROPOSE_TIMEOUT
        // while its owner waits for that same controller to exit.
        self.stopping.send_replace(true);
        self.draining.send_replace(true);
        let _ = self.raft.shutdown().await;
    }

    pub(crate) fn stopping(&self) -> &watch::Sender<bool> {
        &self.stopping
    }

    /// Held while the server runs; see [`StopGuard`].
    pub fn stop_guard(self: &Arc<Self>) -> StopGuard {
        StopGuard(self.clone())
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.runtime
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

impl Cluster {
    /// Publish this process's guard generation in the term that read its
    /// member record.
    async fn advertise_mutation_guard(&self) -> Result<()> {
        let membership = self.membership_lock.lock().await;
        let Some((term, mut node)) = self.member_record(self.id).await? else {
            return Ok(());
        };
        if node.mutation >= types::MULTI_MUTATION_GUARD {
            return Ok(());
        }
        node.mutation = types::MULTI_MUTATION_GUARD;
        node.single_guard_declared = false;
        self.record_server_node(self.id, node, term, &membership).await?;
        Ok(())
    }
}

/// Spawn controller work with the current Raft or etcd writer context.
/// `tokio::spawn` does not inherit the task-locals used to fence writes.
pub fn spawn_as_leader<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    if let Some(term) = super::etcd::multi::current_term() {
        tokio::spawn(super::etcd::multi::in_term(term, fut))
    } else if LEADER_ONLY.try_with(|_| ()).is_ok() {
        tokio::spawn(LEADER_ONLY.scope((), fut))
    } else {
        tokio::spawn(fut)
    }
}

impl Replicator for Cluster {
    fn replicate(&self, mutation: Mutation) -> Result<Value, StoreError> {
        let leader_only = LEADER_ONLY.try_with(|_| ()).is_ok();
        let shutting_down = || StoreError::Unavailable("this server is shutting down".into());
        let Some(me) = self.me.upgrade() else {
            return Err(shutting_down());
        };
        wait_for(&self.stopping, async move {
            if mutation.key.group.is_empty() && mutation.key.resource == "services"
                && let Some(object) = mutation.object.as_ref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok())
                && super::service::allocated_ports(&object).next().is_some()
            {
                return me.propose_with_service_ports(mutation, object).await;
            }
            me.propose(mutation, leader_only).await
        }).unwrap_or_else(|| Err(shutting_down()))
    }
}

fn mixed_cluster_guard_error() -> StoreError {
    StoreError::Unavailable(
        "refusing the write before proposing it: it uses a second-object revision check (Mutation precondition or absence) that baseline Raft voters at 9957e58 decode and ignore. Those voters would apply the entry and advance the store revision while a voter that understands the check rejects it. Every member must run a build that publishes precondition support.".into(),
    )
}

/// Run a future to completion from synchronous code inside the runtime
/// (the store's API is synchronous; a replicated write waits for Raft).
/// Inside a runtime the future runs as a task of it, so a runtime that
/// shuts down meanwhile cancels it (`None`): polled from this thread
/// instead, its timers would panic once the runtime's timer is gone.
///
/// `None` too once `stopping` is set. A worker blocked here has handed
/// its core to a new thread; once the runtime shuts down no new thread
/// starts, and the task, queued on that core, never runs. With every
/// worker blocked so, the runtime never finishes shutting down: its tasks
/// (listeners, the Raft runtime) live on.
pub(crate) fn wait_for<F>(stopping: &watch::Sender<bool>, f: F) -> Option<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread => {
            panic!("a replicated store needs the multi-threaded tokio runtime")
        }
        Ok(handle) => {
            let mut stop = stopping.subscribe();
            if *stop.borrow_and_update() {
                return None;
            }
            let task = handle.spawn(f);
            let abort = task.abort_handle();
            let done = tokio::task::block_in_place(|| {
                handle.block_on(async {
                    tokio::select! {
                        r = task => Some(r),
                        _ = stop.wait_for(|s| *s) => None,
                    }
                })
            });
            match done {
                Some(Ok(out)) => Some(out),
                Some(Err(e)) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
                Some(Err(_)) => None,
                None => {
                    abort.abort();
                    None
                }
            }
        }
        // Outside the runtime (a plain thread): drive it on a small one;
        // Raft itself keeps running on the main runtime.
        Err(_) => Some(tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime").block_on(f)),
    }
}

/// Concurrent readers share read-index requests: each waits for one that
/// started after it arrived.
#[derive(Default)]
struct ReadBatcher {
    started: AtomicU64,
    lock: tokio::sync::Mutex<(u64, u64)>,
}

impl ReadBatcher {
    async fn get<F, Fut>(&self, fetch: F) -> Result<u64, String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<u64, String>>,
    {
        let ticket = self.started.load(Ordering::SeqCst);
        let mut done = self.lock.lock().await;
        if done.0 > ticket {
            return Ok(done.1);
        }
        let mine = self.started.fetch_add(1, Ordering::SeqCst) + 1;
        let index = fetch().await?;
        *done = (mine, index);
        Ok(index)
    }
}

// ---------------------------------------------------------------------------
// HTTP side: `/apis/server.litek8s.dev/v1/...`

fn json_reply(code: StatusCode, value: &impl Serialize) -> Response<Body> {
    let mut resp = Response::new(full(serde_json::to_vec(value).unwrap_or_default()));
    *resp.status_mut() = code;
    resp.headers_mut().insert(hyper::header::CONTENT_TYPE, hyper::header::HeaderValue::from_static("application/json"));
    resp
}

fn error(code: StatusCode, message: impl Into<String>) -> Response<Body> {
    json_reply(code, &json!({"kind": "Status", "apiVersion": "v1", "status": "Failure", "message": message.into(), "code": code.as_u16()}))
}

fn not_leader(cluster: &Cluster) -> Response<Body> {
    json_reply(StatusCode::MISDIRECTED_REQUEST, &json!({"message": "not the leader", "leader": cluster.leader_id()}))
}

async fn read_body(body: Incoming, limit: usize) -> Result<hyper::body::Bytes, Response<Body>> {
    Limited::new(body, limit)
        .collect()
        .await
        .map(|c| c.to_bytes())
        .map_err(|_| error(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"))
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Response<Body>> {
    serde_json::from_slice(bytes).map_err(|e| error(StatusCode::BAD_REQUEST, format!("invalid request: {e}")))
}

/// A byte stream to a pod's port through `addr`, the server its node's
/// agent is connected to.
pub async fn tunnel(peers: &Peers, addr: &str, node: &str, pod_uid: &str, port: u16) -> Result<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>> {
    let path = format!("{PREFIX}/tunnel?node={node}&pod={pod_uid}&port={port}");
    let req = peers.request(addr, Method::POST, &path, &[("connection", "Upgrade".into()), ("upgrade", TUNNEL_PROTOCOL.into())], net::body(Vec::new()))?;
    let mut resp = peers.open(addr, req).await?;
    if resp.status() != StatusCode::SWITCHING_PROTOCOLS {
        let status = resp.status();
        let body = resp.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
        bail!("{addr} refused the tunnel ({status}): {}", String::from_utf8_lossy(&body));
    }
    Ok(hyper_util::rt::TokioIo::new(hyper::upgrade::on(&mut resp).await?))
}

const TUNNEL_PROTOCOL: &str = "litek8s-tunnel";

pub(super) async fn serve_tunnel(
    state: &ApiState,
    query: Option<&str>,
    upgrade: Option<hyper::upgrade::OnUpgrade>,
) -> Response<Body> {
    let query: std::collections::HashMap<String, String> = query
        .unwrap_or_default()
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let (node, pod, port) = (query.get("node").cloned().unwrap_or_default(), query.get("pod").cloned().unwrap_or_default(), query.get("port").and_then(|p| p.parse::<u16>().ok()).unwrap_or(0));
    if !state.hub.is_connected(&node) {
        return error(StatusCode::SERVICE_UNAVAILABLE, format!("node {node} is not connected to this server"));
    }
    let Some(upgrade) = upgrade else { return error(StatusCode::BAD_REQUEST, "a tunnel needs an upgrade") };
    let stream = match crate::kube::admission::pod_stream(state, &node, &pod, port).await {
        Ok(s) => s,
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, format!("{e:#}")),
    };
    tokio::spawn(async move {
        if let Ok(up) = upgrade.await {
            let mut up = hyper_util::rt::TokioIo::new(up);
            let mut stream = stream;
            let _ = tokio::io::copy_bidirectional(&mut up, &mut stream).await;
        }
    });
    let mut resp = Response::new(full(Vec::new()));
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    resp.headers_mut().insert(hyper::header::UPGRADE, hyper::header::HeaderValue::from_static(TUNNEL_PROTOCOL));
    resp.headers_mut().insert(hyper::header::CONNECTION, hyper::header::HeaderValue::from_static("Upgrade"));
    resp
}

/// Serve a `server.litek8s.dev` request.
#[cfg(test)]
pub async fn serve(state: &Arc<ApiState>, req: Request<Incoming>) -> Response<Body> {
    serve_peer(state, req, &crate::kube::authn::Conn { encrypted: true, ..Default::default() }, true).await
}

pub(crate) async fn serve_peer(
    state: &Arc<ApiState>, mut req: Request<Incoming>, conn: &crate::kube::authn::Conn, raft_listener: bool,
) -> Response<Body> {
    let upgrade = req.headers().contains_key(hyper::header::UPGRADE).then(|| hyper::upgrade::on(&mut req));
    let (parts, body) = req.into_parts();
    let path = parts.uri.path().strip_prefix(PREFIX).unwrap_or_default().to_string();
    let method = parts.method.clone();
    let Some(cluster) = state.ha() else {
        return error(StatusCode::NOT_FOUND, "this server is not part of a cluster (start it with --cluster-init or --server)");
    };
    let public = method == Method::GET && path == "/servers";
    if raft_listener && path == "/bootstrap" {
        return error(StatusCode::NOT_FOUND, "bootstrap is served on the API port");
    }
    let raft_rpc = path.starts_with("/raft/");
    if conn.peer.is_some() && raft_rpc && !raft_listener {
        return error(StatusCode::NOT_FOUND, "Raft RPC requires the Raft listener");
    }
    let peer = conn.peer.as_ref();
    if peer.is_some_and(|peer| !peer.valid_now()) {
        return error(StatusCode::UNAUTHORIZED, "peer certificate has expired");
    }
    let sender = if raft_rpc { peer.and_then(|peer| cluster.raft_sender(&peer.name)) } else { None };
    if method == Method::POST && path == "/snapshot" {
        return cluster.snapshot_request(state, &parts, conn, raft_listener).await;
    }
    let auth = parts.headers.get(hyper::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let bearer = auth.strip_prefix("Bearer ").unwrap_or_default().trim();
    let removal = method == Method::DELETE && path.starts_with("/servers/");
    let legacy = || {
        conn.encrypted && cluster.accepts_legacy_peer()
            && crate::kube::join::Token::parse(bearer).is_ok_and(|token| {
                constant_time_eq(token.secret.as_bytes(), cluster.peers.secret().as_bytes())
            })
    };
    let transfer = method == Method::POST && path == "/handoff";
    if removal || transfer {
        // Authenticate cluster administrators at the leader using the original
        // API credential. A peer certificate only authenticates replication.
        if !conn.encrypted || raft_listener || peer.is_some() {
            return error(StatusCode::UNAUTHORIZED, "server administration requires an administrative API credential over TLS");
        }
        if !cluster.is_leader() {
            if removal && legacy() && !cluster.peers.uses_mtls() && let Some(addr) = cluster.leader_addr() {
                return relay(&cluster, &addr, Method::DELETE, &path, Default::default(), Duration::from_secs(60)).await;
            }
            return not_leader(&cluster);
        }
        if cluster.read_barrier().await.is_err() {
            return error(StatusCode::SERVICE_UNAVAILABLE, "cannot confirm server administration privileges");
        }
        if transfer || !legacy() {
            let verb = if transfer { "post" } else { "delete" };
            let attrs = crate::kube::rbac::Attributes::non_resource(verb, parts.uri.path());
            let user = crate::kube::authn::authenticate(state, &parts.headers, conn).await.ok().flatten();
            let Some(user) = user else {
                return error(StatusCode::UNAUTHORIZED, "invalid administrative API credential");
            };
            if !state.rbac.policy(state).authorize(&user, &attrs).allowed {
                return error(StatusCode::FORBIDDEN, "server administration requires authorization");
            }
        }
    } else if !public {
        let authorized = match (peer, path.as_str()) {
            (Some(_), "/bootstrap") => true, // the scoped invitation is required below
            (Some(_), "/members") => true, // request body and certificate are checked together below
            (Some(_), _) if raft_rpc => sender.is_some(),
            (Some(peer), _) => cluster.peer_member(&peer.name).is_some(),
            (None, _) => legacy(),
        };
        if !authorized {
            return error(StatusCode::UNAUTHORIZED, "invalid control-plane credential");
        }
    }
    let current_membership_required = matches!(path.as_str(), "/security" | "/tunnel" | "/status" | "/podcidr" | "/members/capability"
        | crate::obs::federate::SELECT_PATH | crate::kube::server::PEER_MACHINE_PATH);
    if let Some(peer) = peer && current_membership_required {
        if cluster.read_barrier().await.is_err() {
            return error(StatusCode::SERVICE_UNAVAILABLE, "cannot confirm peer membership");
        }
        if cluster.peer_member(&peer.name).is_none() {
            return error(StatusCode::UNAUTHORIZED, "peer is no longer a cluster member");
        }
    }
    match (method, path.as_str()) {
        (Method::GET, "/security") => json_reply(StatusCode::OK, &state.local_security()),
        (Method::POST, "/handoff") => {
            let request = match read_body(body, 4096).await.and_then(|b| parse(&b)) {
                Ok(request) => request,
                Err(response) => return response,
            };
            match tokio::time::timeout(Duration::from_secs(30), cluster.handoff(request)).await {
                Ok(Ok(status)) => json_reply(StatusCode::OK, &status),
                Ok(Err(e)) => error(StatusCode::CONFLICT, format!("{e:#}")),
                Err(_) => error(StatusCode::GATEWAY_TIMEOUT, "handoff timed out, recheck leadership"),
            }
        }
        (Method::POST, "/raft/handoff") if raft_listener => {
            let request = match read_body(body, 4096).await.and_then(|b| parse(&b)) {
                Ok(request) => request,
                Err(response) => return response,
            };
            match cluster.campaign(request, sender).await {
                Ok(()) => json_reply(StatusCode::OK, &json!({})),
                Err(e) => error(StatusCode::CONFLICT, e.to_string()),
            }
        }
        (Method::POST, "/raft/append") => {
            let bytes = match read_body(body, MAX_RPC_BYTES).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let rpc: openraft::raft::AppendEntriesRequest<TypeConfig> = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            if sender.is_some_and(|id| rpc.vote.leader_id.node_id != id) {
                return error(StatusCode::FORBIDDEN, "append sender does not match its peer certificate");
            }
            let entries = rpc.entries.len();
            let started = std::time::Instant::now();
            let result = cluster.raft.append_entries(rpc).await;
            let took = started.elapsed();
            if took > Duration::from_millis(500) {
                eprintln!("apiserver: raft: slow append ({entries} entries, {} bytes) took {took:?}", bytes.len());
            }
            if result.as_ref().is_ok_and(|r| r.is_success()) {
                cluster.leader_contact.store((cluster.started.elapsed().as_millis() as u64).max(1), Ordering::Relaxed);
            }
            json_reply(StatusCode::OK, &result)
        }
        (Method::POST, "/raft/vote") => {
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let rpc: openraft::raft::VoteRequest<u64> = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            if sender.is_some_and(|id| rpc.vote.leader_id.node_id != id) {
                return error(StatusCode::FORBIDDEN, "vote sender does not match its peer certificate");
            }
            json_reply(StatusCode::OK, &cluster.raft.vote(rpc).await)
        }
        (Method::POST, "/raft/snapshot") => receive_snapshot(&cluster, &parts.headers, body, sender).await,
        (Method::POST, "/propose" | "/propose-worker") => {
            let bytes = match read_body(body, MAX_RPC_BYTES).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let cmd: Command = match parse(&bytes) {
                Ok(c) => c,
                Err(r) => return r,
            };
            let worker = path == "/propose-worker";
            if worker && !Cluster::is_fenced_worker_write(&cmd.mutation)
                || !worker && types::mutation_generation(&cmd.mutation) != 0
            {
                return error(StatusCode::BAD_REQUEST, "invalid proposal fence for this endpoint");
            }
            if !cluster.is_leader() || *cluster.draining.borrow() {
                return not_leader(&cluster);
            }
            if worker || types::event_guard_generation(&cmd.mutation) != 0 {
                let term = cluster.raft.metrics().borrow().current_term;
                let answer = cluster.write_guarded_command(cmd, term, None).await
                    .unwrap_or_else(|error| ProposeAnswer { result: Err(error), index: 0 });
                return json_reply(StatusCode::OK, &answer);
            }
            let Ok(_permit) = cluster.transfer_permit() else {
                return not_leader(&cluster);
            };
            match cluster.raft.client_write(cmd.into()).await {
                Ok(resp) => {
                    let result = resp.data.0.unwrap_or_else(|| Err(StoreError::Unavailable("no result".into())));
                    json_reply(StatusCode::OK, &ProposeAnswer { result, index: resp.log_id.index })
                }
                Err(RaftError::APIError(ClientWriteError::ForwardToLeader(_))) => not_leader(&cluster),
                Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, e.to_string()),
            }
        }
        (Method::POST, "/readindex") => {
            if !cluster.is_leader() {
                return not_leader(&cluster);
            }
            match cluster.leader_read_index().await {
                Ok(index) => json_reply(StatusCode::OK, &json!({"index": index})),
                Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, e),
            }
        }
        (Method::POST, "/bootstrap") => {
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            if let Err(response) = compatible_request::<Value>(&bytes) {
                return response;
            }
            let bootstrap = if let Some(peer) = peer {
                let invite = match enrollment::Invitation::verify(state.token_signer(), bearer, peer) {
                    Ok(invite) => invite,
                    Err(_) => return error(StatusCode::UNAUTHORIZED, "invalid server enrollment credential"),
                };
                if cluster.read_barrier().await.is_err() {
                    return error(StatusCode::SERVICE_UNAVAILABLE, "cannot verify server enrollment");
                }
                if cluster.peer_member(&peer.name).is_some() || state.store().get(&enrollment::retired_name(&peer.name)).is_some() {
                    return error(StatusCode::FORBIDDEN, "that peer identity is already registered or retired");
                }
                let key = enrollment::key(invite.id);
                match state.store().create(key.clone(), invite.record()) {
                    Ok(_) => {}
                    Err(StoreError::AlreadyExists) => {
                        if cluster.read_barrier().await.is_err() {
                            return error(StatusCode::SERVICE_UNAVAILABLE, "cannot confirm server enrollment");
                        }
                        if !state.store().get(&key).is_some_and(|record| enrollment::permits(&record, peer)) {
                            return error(StatusCode::FORBIDDEN, "that peer enrollment is no longer active");
                        }
                    }
                    Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "cannot record server enrollment"),
                }
                Some(PeerBootstrap { id: invite.id, voters: cluster.peer_voters() })
            } else {
                None
            };
            let dir = cluster.data_dir();
            let client_ca_state = match crate::kube::tls::client_ca_rotation::read_record(dir) {
                Ok(None) => None,
                Ok(Some(record)) if peer.is_some() => Some(base64::engine::general_purpose::STANDARD.encode(record)),
                Ok(Some(_)) => return error(StatusCode::FORBIDDEN, "rotated client CA state requires secure peer enrollment"),
                Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "cannot read the human client CA state"),
            };
            match (crate::kube::server::read_private(&dir.join("tls.json")).and_then(|bytes| String::from_utf8(bytes)
                .map_err(std::io::Error::other)), crate::kube::server::read_private(&dir.join("sa.key"))) {
                (Ok(tls), Ok(sa_key)) => {
                    let sa_key = base64::engine::general_purpose::STANDARD.encode(sa_key);
                    json_reply(StatusCode::OK, &BootstrapData { plugins:(state.integrations().enable_csi,state.integrations().enable_dra), compatibility: crate::compatibility::Reader::local(), tls, sa_key, token: state.join_token(), peer: bootstrap, client_ca_state })
                }
                _ => error(StatusCode::INTERNAL_SERVER_ERROR, "this server has no TLS or service account keys to share"),
            }
        }
        (Method::POST, "/members/capability") => {
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let req: CapabilityRequest = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            if let Some(peer) = peer {
                if cluster.peer_member(&peer.name) != Some(req.id) {
                    return error(StatusCode::FORBIDDEN, "capability request does not belong to its peer certificate");
                }
                if !cluster.is_leader() {
                    return not_leader(&cluster);
                }
            }
            if let Some(addr) = cluster.leader_addr() {
                return relay(
                    &cluster,
                    &addr,
                    Method::POST,
                    "/members/capability",
                    bytes,
                    Duration::from_secs(30),
                )
                .await;
            }
            match cluster.note_precondition_support(req.id).await {
                Ok(()) => json_reply(StatusCode::OK, &cluster.status()),
                Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, format!("{e:#}")),
            }
        }
        (Method::POST, "/members") => {
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let req: MemberRequest = match compatible_request(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            if let Some(peer) = peer {
                let tls = cluster.peers.peer_tls.as_ref().expect("peer ALPN requires peer configuration");
                if req.name != peer.name || tls.verify_address(peer, &req.addr).is_err() || tls.verify_address(peer, &req.node().raft_addr()).is_err() {
                    return error(StatusCode::FORBIDDEN, "membership request does not match its peer certificate");
                }
                if !cluster.is_leader() {
                    return not_leader(&cluster);
                }
            }
            if let Some(addr) = cluster.leader_addr() {
                return relay(&cluster, &addr, Method::POST, "/members", bytes, Duration::from_secs(900)).await;
            }
            match cluster.admit_member(req, READ_TIMEOUT, peer).await {
                Ok(()) => json_reply(StatusCode::OK, &cluster.status()),
                Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, format!("{e:#}")),
            }
        }
        (Method::DELETE, p) if p.starts_with("/servers/") => {
            let name = p.trim_start_matches("/servers/").to_string();
            match cluster.remove_member(&name).await {
                Ok(()) => json_reply(StatusCode::OK, &cluster.status()),
                Err(e) => error(StatusCode::BAD_REQUEST, format!("{e:#}")),
            }
        }
        (Method::GET, "/servers") => {
            // The leader knows how far each server got.
            if let Some(addr) = cluster.leader_addr() {
                if let Ok(status) = cluster.peers.call_json::<ClusterStatus>(&addr, Method::POST, "/status", &json!({}), Duration::from_secs(3)).await {
                    return json_reply(StatusCode::OK, &status);
                }
            }
            json_reply(StatusCode::OK, &cluster.status())
        }
        (Method::POST, "/status") => json_reply(StatusCode::OK, &cluster.status()),
        (Method::POST, crate::obs::federate::SELECT_PATH) => {
            let Some(obs) = state.obs.get().cloned() else { return error(StatusCode::NOT_FOUND, "observability is off on this server") };
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let req: crate::obs::federate::SelectRequest = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            match tokio::task::spawn_blocking(move || crate::obs::federate::select_local(&obs.db, &req)).await {
                Ok(Ok(answer)) => json_reply(StatusCode::OK, &answer),
                Ok(Err(e)) => error(StatusCode::BAD_REQUEST, format!("{e:#}")),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        }
        (Method::POST, crate::kube::server::PEER_MACHINE_PATH) => {
            let bytes = match read_body(body, 1 << 16).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let req: crate::kube::server::MachineRequest = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            if !matches!(req.what.as_str(), "cpu" | "memory" | "disk") {
                return error(StatusCode::BAD_REQUEST, format!("unknown machine report {:?}", req.what));
            }
            json_reply(StatusCode::OK, &crate::kube::server::own_machine_reports(state, &req.what, req.node.as_deref()).await)
        }
        (Method::POST, "/tunnel") => serve_tunnel(state, parts.uri.query(), upgrade).await,
        // Fault injection for tests (LITEK8S_HA_FAULTS=1): cut or restore
        // this server's links to the servers at `addrs`.
        (Method::POST, "/debug/partition") if std::env::var_os("LITEK8S_HA_FAULTS").is_some() => {
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let req: Value = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let blocked = req["blocked"].as_bool().unwrap_or(true);
            let membership = cluster.raft.metrics().borrow().membership_config.membership().clone();
            for addr in req["addrs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                cluster.peers.set_blocked(addr, blocked);
                for (_, node) in membership.nodes().filter(|(_, n)| n.addr == addr) {
                    cluster.peers.set_blocked(&node.raft_addr(), blocked);
                }
            }
            json_reply(StatusCode::OK, &json!({}))
        }
        (Method::POST, "/podcidr") => {
            let bytes = match read_body(body, 1 << 20).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let req: Value = match parse(&bytes) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let node = req["node"].as_str().unwrap_or_default();
            if let Some(peer) = peer {
                if peer.name != node {
                    return error(StatusCode::FORBIDDEN, "Pod CIDR requests are restricted to the authenticated server's own node");
                }
                if !cluster.is_leader() {
                    return not_leader(&cluster);
                }
            } else if let Some(addr) = cluster.leader_addr() {
                return relay(&cluster, &addr, Method::POST, "/podcidr", bytes, Duration::from_secs(30)).await;
            }
            let provided_node_ip = req["providedNodeIP"].as_str().and_then(|ip| ip.parse().ok());
            match crate::kube::join::allocate_pod_cidr(state, node, req["requested"].as_str(), provided_node_ip) {
                Ok(cidr) => json_reply(StatusCode::OK, &json!({"cidr": cidr})),
                Err(e) => error(StatusCode::CONFLICT, e.to_string()),
            }
        }
        _ => error(StatusCode::NOT_FOUND, "not found"),
    }
}

/// Pass a `server.litek8s.dev` request on to the leader.
async fn relay(cluster: &Cluster, addr: &str, method: Method, path: &str, body: hyper::body::Bytes, timeout: Duration) -> Response<Body> {
    match cluster.peers.call(addr, method, &format!("{PREFIX}{path}"), body, timeout).await {
        Ok((status, bytes)) => {
            let mut resp = Response::new(full(bytes));
            *resp.status_mut() = status;
            resp.headers_mut().insert(hyper::header::CONTENT_TYPE, hyper::header::HeaderValue::from_static("application/json"));
            resp
        }
        Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, format!("cannot reach the leader: {e:#}")),
    }
}

async fn receive_snapshot(cluster: &Cluster, headers: &hyper::HeaderMap, mut body: Incoming, sender: Option<u64>) -> Response<Body> {
    use tokio::io::AsyncWriteExt;
    let header = headers.get(net::SNAPSHOT_HEADER).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(header) else {
        return error(StatusCode::BAD_REQUEST, "missing snapshot header");
    };
    let (vote, meta): (openraft::Vote<u64>, openraft::SnapshotMeta<u64, ServerNode>) = match parse(&raw) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if sender.is_some_and(|id| vote.leader_id.node_id != id) {
        return error(StatusCode::FORBIDDEN, "snapshot sender does not match its peer certificate");
    }
    let mut data = match cluster.raft.begin_receiving_snapshot().await {
        Ok(d) => d,
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, e.to_string()),
    };
    while let Some(frame) = body.frame().await {
        let frame = match frame {
            Ok(f) => f,
            Err(e) => return error(StatusCode::BAD_REQUEST, format!("snapshot transfer broke: {e}")),
        };
        if let Ok(chunk) = frame.into_data() {
            if let Err(e) = data.write_all(&chunk).await {
                return error(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot store the snapshot: {e}"));
            }
        }
    }
    if let Err(e) = data.flush().await {
        return error(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot store the snapshot: {e}"));
    }
    let encryption = cluster.encryption.clone();
    let expected = meta.clone();
    let mut file = data.into_std().await;
    let checked = tokio::task::spawn_blocking(move || {
        sm::validate_snapshot(&mut file, &expected, encryption.as_deref())?;
        Ok::<_, anyhow::Error>(tokio::fs::File::from_std(file))
    })
    .await;
    let data = match checked {
        Ok(Ok(file)) => Box::new(file),
        Ok(Err(e)) => return error(StatusCode::BAD_REQUEST, format!("cannot read the snapshot: {e:#}")),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot validate the snapshot: {e}")),
    };
    eprintln!("apiserver: installing a snapshot up to log index {:?}", meta.last_log_id.map(|l| l.index));
    let result: Result<openraft::raft::SnapshotResponse<u64>, RaftError<u64>> =
        cluster.raft.install_full_snapshot(vote, openraft::Snapshot { meta, snapshot: data }).await.map_err(RaftError::Fatal);
    json_reply(StatusCode::OK, &result)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
fn test_encryption(keys: &[(&str, u8)], identity: bool) -> Arc<Encryption> {
    let keys = keys
        .iter()
        .map(|(name, byte)| json!({"name": name, "secret": base64::engine::general_purpose::STANDARD.encode([*byte; 32])}))
        .collect::<Vec<_>>();
    let mut providers = vec![json!({"aesgcm": {"keys": keys}})];
    if identity {
        providers.push(json!({"identity": {}}));
    }
    let config = json!({"apiVersion": "apiserver.config.k8s.io/v1", "kind": "EncryptionConfiguration", "resources": [{"resources": ["secrets"], "providers": providers}]});
    Arc::new(Encryption::parse(&serde_json::to_vec(&config).unwrap()).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::server::serve_raft_listener;

    #[test]
    fn an_old_join_request_has_no_guard_generation() {
        let old: MemberRequest = compatible_request(br#"{"id":1,"name":"old","addr":"10.0.0.2:6443"}"#).unwrap();
        let mut offer = serde_json::to_value(Admission::local(&old)).unwrap();
        assert!(compatible_request::<MemberRequest>(&serde_json::to_vec(&offer).unwrap()).is_ok());
        offer["compatibility"]["min"] = json!(2);
        assert!(compatible_request::<MemberRequest>(&serde_json::to_vec(&offer).unwrap()).is_err());
        assert_eq!(old.mutation, 0);
        let recorded = old.node();
        assert_eq!(recorded.mutation, 0);
        assert!(!types::every_member_applies([&recorded], types::SINGLE_MUTATION_GUARD, false));
    }

    async fn start_test_cluster(
        dir: &Path,
        store: Arc<Store>,
        tls: &crate::kube::tls::ServerTls,
        raft_addr: String,
        init: bool,
    ) -> Result<Arc<Cluster>> {
        Cluster::start(&Options {
            data_dir: dir.into(),
            name: if init { "leader" } else { "learner" }.into(),
            advertise: raft_addr.clone(),
            advertise_raft: raft_addr,
            cluster_init: init,
            join: None,
            peer_tls: None,
        }, store, tls.ca_pem(), "test", None).await
    }

    async fn test_cluster(init: bool) -> Result<(tempfile::TempDir, Arc<Store>, Arc<Cluster>)> {
        let dir = tempfile::tempdir()?;
        let tls = crate::kube::tls::ServerTls::load_or_create(None, &crate::kube::sa_token::TokenSigner::load_or_create(None)?)?;
        let store = Arc::new(Store::open(None)?);
        let cluster = start_test_cluster(dir.path(), store.clone(), &tls, "127.0.0.1:0".into(), init).await?;
        Ok((dir, store, cluster))
    }

    async fn guarded_update(cluster: &Cluster) -> (crate::kube::store::ObjectKey, Mutation) {
        use crate::kube::store::{MutationKind, ObjectKey, RevisionGuard, resource_version};

        let key = ObjectKey::new("", "configmaps", "default", "target");
        let object = |value| json!({"metadata":{"name":"target"}, "data":{"value":value}});
        let created = cluster.propose(Mutation::new(MutationKind::Create, key.clone(), Some(object(1)), None).unwrap(), true).await.unwrap();
        let rv = resource_version(&created).unwrap();
        let mut update = Mutation::new(MutationKind::Update, key.clone(), Some(object(2)), Some(rv)).unwrap();
        update.guard = Some(RevisionGuard { key: key.clone(), rv });
        (key, update)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retries_ignore_old_raft_metrics_but_wake_on_a_new_leader() -> Result<()> {
        let (_dir, _store, cluster) = test_cluster(true).await?;
        let delay = Duration::from_millis(40);
        let start = tokio::time::Instant::now();
        cluster.wait_for_leader_change(Some(cluster.id), delay).await.map_err(anyhow::Error::msg)?;
        assert!(start.elapsed() >= delay);
        tokio::time::timeout(Duration::from_millis(100), cluster.wait_for_leader_change(None, READ_TIMEOUT))
            .await?.map_err(anyhow::Error::msg)?;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_closes_proposal_gate_before_controller_join() -> Result<()> {
        let (_dir, _store, cluster) = test_cluster(true).await?;
        let signal = cluster.drain_signal();
        let mut leader = cluster.leader.clone();
        assert!(cluster.transfer_permit().is_ok());
        let membership = cluster.membership_lock.lock().await;
        let (drain, exclusive, _) = cluster.drain_barrier(&membership).await?;
        cluster.shutdown().await;
        drop((exclusive, drain, membership));
        assert!(*signal.borrow());
        assert!(cluster.transfer_permit().is_err());
        // Wait for the watchdog to see the intentional stop before test teardown.
        tokio::time::timeout(Duration::from_secs(5), async {
            while leader.changed().await.is_ok() {}
        }).await?;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn handoff_barrier_includes_writes_that_were_in_flight_at_drain() -> Result<()> {
        use crate::kube::store::ObjectKey;
        let (_dir, store, cluster) = test_cluster(true).await?;
        let membership = cluster.membership_lock.lock().await;
        let permit = cluster.transfer_permit().map_err(anyhow::Error::msg)?;
        let mut signal = cluster.drain_signal();
        let key = ObjectKey::new("", "configmaps", "default", "draining");
        let submit = async {
            signal.wait_for(|d| *d).await.unwrap();
            assert!(cluster.transfer_permit().is_err());
            let mutation = Mutation::new(MutationKind::Create, key.clone(), Some(json!({"metadata":{"name":"draining"}})), None).unwrap();
            let command = Command { session: 123, seq: 1, acked: 1, mutation };
            // The caller goes away after queueing. Its write still belongs
            // to the handoff, even if no request is waiting for the reply.
            drop(cluster.raft.client_write_ff(command.into()).await.unwrap());
            drop(permit);
        };
        let (result, ()) = tokio::time::timeout(READ_TIMEOUT, async {
            tokio::join!(cluster.drain_barrier(&membership), submit)
        }).await?;
        let (drain, exclusive, index) = result?;
        assert!(store.get(&key).is_some());
        assert_eq!(Some(index), cluster.log.last_index());
        assert!(cluster.transfer_permit().is_err());
        drop((exclusive, drain));
        assert!(cluster.transfer_permit().is_ok());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_proposals_stop_without_a_local_leader_or_after_their_term() -> Result<()> {
        let (_leader_dir, store, leader) = test_cluster(true).await?;
        let (_follower_dir, _, follower) = test_cluster(false).await?;
        let (key, update) = guarded_update(&leader).await;
        let refused = tokio::time::timeout(Duration::from_secs(1), follower.propose(update.clone(), false)).await?;
        assert!(matches!(refused, Err(StoreError::Unavailable(_))));

        let term = leader.status().term;
        assert!(term > 0);
        let cmd = Command { session: 0, seq: 1, acked: 1, mutation: update };
        assert!(matches!(leader.write_guarded_command(cmd, term - 1, None).await, Err(StoreError::Unavailable(_))));
        assert_eq!(store.get(&key).unwrap()["data"]["value"], 1);
        Ok(())
    }

    fn node_port_service(name: &str, port: u16) -> (crate::kube::store::ObjectKey, Value) {
        let key = crate::kube::store::ObjectKey::new("", "services", "default", name);
        let object = json!({
            "metadata": {"name": name, "namespace": "default"},
            "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": port}]}
        });
        (key, object)
    }

    async fn peer(dir: &Path, name: &str, identity: &[u8], init: bool) -> Result<(Arc<Cluster>, Arc<ApiState>, std::net::TcpListener)> {
        std::fs::write(dir.join("tls.json"), identity)?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?.to_string();
        let api = Arc::new(ApiState::open_with(Arc::new(Store::open(None)?), Some(dir), address.clone(), false)?);
        let cluster = Cluster::start(&Options {
            data_dir: dir.into(), name: name.into(), advertise: address.clone(), advertise_raft: address,
            cluster_init: init, join: None, peer_tls: None,
        }, api.store_arc(), api.tls().unwrap().ca_pem(), "test", None).await?;
        cluster.set_elections(false);
        api.attach_ha(cluster.clone());
        Ok((cluster, api, listener))
    }

    fn member(cluster: &Cluster, mutation: u32) -> MemberRequest {
        MemberRequest {
            id: cluster.id, name: cluster.name.clone(), addr: cluster.addr.clone(), raft: cluster.raft_addr.clone(),
            mutation, enforces_precondition: true,
        }
    }

    #[tokio::test]
    async fn rejected_raft_seed_does_not_stage_a_storage_conversion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tls = crate::kube::tls::ServerTls::load_or_create(None, &crate::kube::sa_token::TokenSigner::load_or_create(None)?)?;
        crate::compatibility::record(dir.path(), crate::compatibility::Storage::WalPolicy, true)?;
        let marker = dir.path().join("compatibility.json");
        let before = std::fs::read(&marker)?;
        std::fs::write(dir.path().join("objects.wal"), b"invalid record\n")?;
        let store = Arc::new(Store::open(None)?);
        assert!(start_test_cluster(dir.path(), store, &tls, "127.0.0.1:0".into(), true).await.is_err());
        assert_eq!(before, std::fs::read(marker)?);
        assert!(!dir.path().join("raft").exists());
        Ok(())
    }

    #[test]
    fn recovered_raft_seed_reaches_a_new_voter_and_retries_after_a_crash() -> Result<()> {
        use crate::kube::{authn::Conn, rbac::UserInfo, store::ObjectKey, tls::ServerTls};

        let identity = ServerTls::generate_identity()?;
        let dir = tempfile::tempdir()?;
        let raft = dir.path().join("raft");
        let snapshots = raft.join("snapshots");
        let data = Store::open(None)?;
        let key = ObjectKey::new("", "secrets", "default", "restored");
        let secret = data.create(key.clone(), json!({
            "metadata":{"name":"restored", "namespace":"default", "uid":"retained"},
            "data":{"value":"c2VlZA=="}
        })).unwrap();
        sm::StateMachine::seed(&snapshots, &data, Default::default(), None)?;
        // Dropping the runtime models process loss without asking the
        // production Raft supervisor to terminate the test process.
        let runtime = || tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
        let id = runtime()?.block_on(async {
            let (leader, api, listener) = peer(dir.path(), "restored", &identity, true).await?;
            let first_server = tokio::spawn(serve_raft_listener(api.clone(), listener));
            let (old_id, index, counted) = sm::snapshot_stamp(&snapshots)?.unwrap();
            assert!(counted && index.is_some());
            assert!(leader.raft.metrics().borrow().purged.is_some_and(|p| Some(p.index) >= index));
            assert!(!raft.join("seed-pending").exists());
            assert_eq!(api.store().get(&key), Some(secret.clone()));

            // No further application writes. A fresh counted snapshot requires
            // admin access and leaves the Kubernetes resourceVersion unchanged.
            let revision = api.store().current_rv();
            let request = Request::post("/apis/server.litek8s.dev/v1/snapshot").body(())?.into_parts().0;
            let mut conn = Conn { encrypted: true, ..Default::default() };
            assert_eq!(leader.snapshot_request(&api, &request, &conn, false).await.status(), StatusCode::UNAUTHORIZED);
            conn.cert_user = Some(UserInfo { username: "admin".into(), groups: vec!["system:masters".into()], ..Default::default() });
            let response = leader.snapshot_request(&api, &request, &conn, false).await;
            assert_eq!(response.status(), StatusCode::OK);
            let (new_id, new_index, counted) = sm::snapshot_stamp(&snapshots)?.unwrap();
            assert!(counted && old_id != new_id && new_index > index);
            assert_eq!(revision, api.store().current_rv());

            first_server.abort();
            Ok::<_, anyhow::Error>(leader.id)
        })?;

        // Replay the window after the indexed snapshot has replaced the
        // seed but the process has not yet cleared its retry marker.
        runtime()?.block_on(async {
            std::fs::write(raft.join("seed-pending"), id.to_string())?;
            let (leader, api, listener) = peer(dir.path(), "restored", &identity, true).await?;
            assert_eq!(leader.id, id);
            assert!(!raft.join("seed-pending").exists());
            let leader_server = tokio::spawn(serve_raft_listener(api, listener));
            let other = tempfile::tempdir()?;
            let (voter, api, listener) = peer(other.path(), "new", &identity, false).await?;
            let store = api.store_arc();
            let voter_server = tokio::spawn(serve_raft_listener(api, listener));
            leader.add_member(member(&voter, types::MULTI_MUTATION_GUARD)).await?;
            assert!(leader.status().servers.iter().any(|s| s.id == voter.id && s.voter));
            assert_eq!(store.get(&key), Some(secret));
            voter_server.abort();
            leader_server.abort();
            Ok(())
        })
    }

    async fn elect(candidate: &Cluster, incumbent: &Cluster) -> Result<()> {
        incumbent.raft.runtime_config().heartbeat(false);
        let lease = Duration::from_millis(incumbent.raft.config().election_timeout_max);
        let (previous_term, last_vote) = incumbent.raft.with_raft_state(|state| {
            (state.vote_ref().leader_id.term, state.vote_last_modified())
        }).await?;
        // The incumbent must be able to grant its vote in this two-voter cluster.
        tokio::time::sleep_until(last_vote.unwrap() + lease + Duration::from_millis(10)).await;
        candidate.raft.trigger().elect().await?;
        candidate.raft.wait(Some(READ_TIMEOUT)).metrics(
            |m| m.state == ServerState::Leader && m.current_leader == Some(candidate.id) && m.current_term > previous_term,
            "the candidate becomes leader in a newer term",
        ).await?;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stale_new_learner_registration_cannot_start_replication() -> Result<()> {
        stale_learner_change(LearnerChange::Register).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stale_learner_replacement_cannot_start_replication() -> Result<()> {
        stale_learner_change(LearnerChange::Replace).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stale_capability_announcement_cannot_readmit_removed_learner() -> Result<()> {
        stale_learner_change(LearnerChange::AnnounceCapability).await
    }

    enum LearnerChange {
        Register,
        Replace,
        AnnounceCapability,
    }

    async fn stale_learner_change(change: LearnerChange) -> Result<()> {
        let identity = crate::kube::tls::ServerTls::generate_identity()?;
        let leader_dir = tempfile::tempdir()?;
        let other_dir = tempfile::tempdir()?;
        let learner_dir = tempfile::tempdir()?;
        let (first, api, listener) = peer(leader_dir.path(), "first", &identity, true).await?;
        let first_server = tokio::spawn(serve_raft_listener(api, listener));
        let (other, api, listener) = peer(other_dir.path(), "second", &identity, false).await?;
        let other_store = api.store_arc();
        let other_server = tokio::spawn(serve_raft_listener(api, listener));
        first.add_member(member(&other, types::MULTI_MUTATION_GUARD)).await?;
        let (learner, learner_api, learner_listener) = peer(learner_dir.path(), "legacy", &identity, false).await?;
        let learner_store = learner_api.store_arc();
        let request = || member(&learner, types::SINGLE_MUTATION_GUARD);
        let existing = !matches!(change, LearnerChange::Register);
        let announce = matches!(change, LearnerChange::AnnounceCapability);
        if existing {
            let mut previous = request();
            previous.raft = "127.0.0.1:0".into();
            previous.enforces_precondition = !announce;
            let error = first.add_member_wait(previous, Duration::from_millis(50)).await.unwrap_err();
            assert!(error.to_string().contains("learner catches up"), "{error:#}");
        }
        assert!(other.wait_applied(first.last_applied(), READ_TIMEOUT).await);

        let (checked, check_finished) = oneshot::channel();
        let (resume, paused) = oneshot::channel();
        *first.before_learner_registration.lock().unwrap() = Some((checked, paused));
        let mut pending = tokio::spawn({
            let (first, req) = (first.clone(), request());
            async move {
                if announce {
                    first.note_precondition_support(req.id).await
                } else {
                    first.add_member(req).await
                }
            }
        });
        tokio::select! {
            checked = tokio::time::timeout(READ_TIMEOUT, check_finished) => checked??,
            result = &mut pending => panic!("join bypassed the registration pause: {result:?}"),
        }
        let metrics = first.raft.metrics();
        assert_eq!(metrics.borrow().membership_config.membership().get_node(&learner.id).is_some(), existing);

        elect(&other, &first).await?;
        if existing {
            // The prior registration would otherwise block generation 2.
            other.remove_member(&learner.name).await?;
        }
        let (key, mut update) = guarded_update(&other).await;
        update.term = Some(other.status().term);
        other.propose(update, true).await.unwrap();
        assert!(first.wait_applied(other.last_applied(), READ_TIMEOUT).await);
        elect(&first, &other).await?;
        let generation = types::SINGLE_MUTATION_GUARD;
        let incompatible = first.log.last_incompatible(generation).context("generation 2 entry is still retained")?;
        let base_membership = *metrics.borrow().membership_config.log_id();

        resume.send(()).expect("registration is still paused");
        let error = tokio::time::timeout(READ_TIMEOUT, pending).await??.unwrap_err();
        {
            let metrics = metrics.borrow();
            assert!(metrics.membership_config.membership().get_node(&learner.id).is_none());
            assert_eq!(*metrics.membership_config.log_id(), base_membership);
            assert!(metrics.replication.as_ref().is_some_and(|peers| !peers.contains_key(&learner.id)));
        }
        assert_eq!(learner_listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(first.log.last_incompatible(generation), Some(incompatible));
        assert!(error.to_string().contains("leadership changed before registering"), "{error:#}");

        let learner_server = tokio::spawn(serve_raft_listener(learner_api, learner_listener));
        first.add_member(request()).await?;
        assert!(learner.wait_applied(first.last_applied(), READ_TIMEOUT).await);
        assert!(metrics.borrow().membership_config.membership().voter_ids().any(|id| id == learner.id));
        assert!(first.log.last_incompatible(generation).is_none());
        assert!(learner.log.last_incompatible(generation).is_none());
        assert_eq!(learner_store.get(&key), other_store.get(&key));
        assert_eq!(learner_store.get(&key).unwrap()["data"]["value"], 2);
        learner_server.abort();
        other_server.abort();
        first_server.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stale_node_port_proposal_stays_compatible_after_a_legacy_learner_joins() -> Result<()> {
        let identity = crate::kube::tls::ServerTls::generate_identity()?;
        let leader_dir = tempfile::tempdir()?;
        let other_dir = tempfile::tempdir()?;
        let learner_dir = tempfile::tempdir()?;
        let (cluster, api, listener) = peer(leader_dir.path(), "first", &identity, true).await?;
        let store = api.store_arc();
        let first_server = tokio::spawn(serve_raft_listener(api, listener));
        let (other, api, listener) = peer(other_dir.path(), "second", &identity, false).await?;
        let other_server = tokio::spawn(serve_raft_listener(api, listener));
        cluster.add_member(member(&other, types::MULTI_MUTATION_GUARD)).await?;
        assert!(other.wait_applied(cluster.last_applied(), READ_TIMEOUT).await);

        let (checked, check_finished) = oneshot::channel();
        let (resume, paused) = oneshot::channel();
        *cluster.before_guarded_write.lock().unwrap() = Some((checked, paused));
        let (stale, object) = node_port_service("stale", 32080);
        let mut pending = tokio::task::spawn_blocking({
            let (store, key) = (store.clone(), stale.clone());
            move || store.create(key, object)
        });
        tokio::select! {
            checked = tokio::time::timeout(READ_TIMEOUT, check_finished) => checked??,
            result = &mut pending => panic!("acquisition bypassed the guarded Raft submission: {result:?}"),
        }

        elect(&other, &cluster).await?;
        let (winner, object) = node_port_service("winner", 32080);
        // Model an allocation in the other leader's legacy-compatible history.
        let mutation = Mutation::new(MutationKind::Create, winner.clone(), Some(object), None).unwrap();
        other.propose(mutation, true).await.unwrap();
        let (learner, learner_api, listener) = peer(learner_dir.path(), "legacy", &identity, false).await?;
        let learner_store = learner_api.store_arc();
        let join = tokio::spawn({
            let other = other.clone();
            let request = member(&learner, types::SINGLE_MUTATION_GUARD);
            async move { other.add_member(request).await }
        });
        let admitted = other.raft.wait(Some(READ_TIMEOUT)).metrics(
            |m| m.membership_config.membership().learner_ids().any(|id| id == learner.id),
            "the second leader registers the older learner",
        ).await?;
        let registration = admitted.membership_config.log_id().unwrap().index;
        assert!(cluster.wait_applied(registration, READ_TIMEOUT).await);
        elect(&cluster, &other).await?;
        assert!(join.await?.is_err(), "the other leader must stop before promoting the learner");
        assert!(cluster.raft.metrics().borrow().membership_config.membership().learner_ids().any(|id| id == learner.id));
        let learner_server = tokio::spawn(serve_raft_listener(learner_api, listener));
        assert!(learner.wait_applied(registration, READ_TIMEOUT).await);

        resume.send(()).expect("the old proposal is still paused");
        assert_eq!(tokio::time::timeout(READ_TIMEOUT, pending).await??, Err(StoreError::Conflict));
        assert!(cluster.log.last_incompatible(types::SINGLE_MUTATION_GUARD).is_none());
        assert!(learner.wait_applied(cluster.last_applied(), READ_TIMEOUT).await);
        assert_eq!(learner_store.get(&winner), store.get(&winner));
        assert!(store.get(&winner).is_some());
        assert!(store.get(&stale).is_none());
        assert!(learner_store.get(&stale).is_none());
        let (fresh, object) = node_port_service("fresh", 32080);
        assert!(matches!(store.create(fresh, object), Err(StoreError::ServicePortInUse(32080, _))));
        learner_server.abort();
        other_server.abort();
        first_server.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn direct_service_create_cannot_reuse_a_deleted_duplicate_port_owner() -> Result<()> {
        let (_dir, store, cluster) = test_cluster(true).await?;
        let (first, object) = node_port_service("first", 32080);
        let (second, duplicate) = node_port_service("second", 32080);
        // Replay the two allocations as they could have existed before
        // numeric NodePort ownership was enforced.
        for (i, (key, object)) in [(first.clone(), object.clone()), (second.clone(), duplicate)].into_iter().enumerate() {
            let mutation = Mutation::new(MutationKind::Create, key, Some(object), None).unwrap();
            cluster.raft.client_write(Command {
                session: cluster.session.wrapping_add(1), seq: i as u64 + 1, acked: 1, mutation,
            }.into()).await?.data.0.unwrap().unwrap();
        }
        store.set_replicator(cluster.clone());
        let originally_stored = store.get(&first).unwrap();
        let (checked, check_finished) = oneshot::channel();
        let (resume, paused) = oneshot::channel();
        *cluster.before_guarded_write.lock().unwrap() = Some((checked, paused));
        let mut pending = tokio::task::spawn_blocking({
            let (store, key, object) = (store.clone(), first.clone(), object.clone());
            move || store.create(key, object)
        });
        let result = tokio::time::timeout(READ_TIMEOUT, async {
            tokio::select! {
                checked = check_finished => {
                    checked?;
                    store.delete(&first, None).unwrap();
                    resume.send(()).expect("the direct create is still paused");
                    Ok::<_, anyhow::Error>(pending.await?)
                }
                result = &mut pending => Ok(result?),
            }
        }).await??;
        assert_eq!(result, Err(StoreError::AlreadyExists));
        assert_eq!(store.get(&first), Some(originally_stored));
        assert!(store.get(&second).is_some());
        cluster.before_guarded_write.lock().unwrap().take();

        store.delete(&first, None).unwrap();
        assert_eq!(store.create(first.clone(), object), Err(StoreError::ServicePortInUse(32080, Some(0))));
        assert!(store.get(&first).is_none());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scale_and_rescale_event_cannot_submit_after_the_leader_regains_its_role() -> Result<()> {
        use hyper_util::rt::TokioIo;
        use openraft::{Vote, raft::AppendEntriesRequest};

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let dir = tempfile::tempdir()?;
        let cluster = start_test_cluster(dir.path(), api.store_arc(), api.tls().unwrap(), "127.0.0.1:0".into(), true).await?;
        api.attach_ha(cluster.clone());
        let wait = cluster.raft.wait(Some(READ_TIMEOUT));
        cluster.leader.clone().wait_for(|leading| *leading).await?;
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "metadata": {"name": "widgets.scale.example.test"},
            "spec": {"group": "scale.example.test", "scope": "Namespaced",
                "names": {"plural": "widgets", "kind": "Widget"},
                "versions": [{"name": "v1", "served": true, "storage": true,
                    "schema": {"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}},
                    "subresources": {"scale": {"specReplicasPath": ".spec.replicas", "statusReplicasPath": ".status.replicas"}}}]}
        }))?;
        api.create_object("scale.example.test", "widgets", Some("default"), json!({
            "metadata": {"name": "one"}, "spec": {"replicas": 1}
        }))?;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(crate::kube::serve_listener(api.clone(), listener));
        let patch = move |replicas| async move {
            let stream = tokio::net::TcpStream::connect(addr).await?;
            let (mut client, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
            tokio::spawn(connection);
            let response = client.send_request(Request::builder()
                .method(Method::PATCH)
                .uri("/apis/scale.example.test/v1/namespaces/default/widgets/one/scale")
                .header("host", addr.to_string())
                .header("content-type", "application/merge-patch+json")
                .body(full(json!({"spec": {"replicas": replicas}}).to_string()))?
            ).await?;
            let status = response.status();
            let body = response.into_body().collect().await?.to_bytes();
            Ok::<_, anyhow::Error>((status, serde_json::from_slice::<Value>(&body)?))
        };

        // Let the handler construct and submit its mutation, then pause
        // before the Raft membership and term checks.
        let membership = cluster.membership_lock.lock().await;
        let seq = cluster.seq.load(Ordering::Relaxed);
        let pending = tokio::spawn(patch(2));
        let epoch = api.leader_epoch();
        let event = tokio::spawn({
            let api = api.clone();
            async move {
                api.create_event_as_leader("default", json!({
                    "metadata": {"name": "completed-scale"},
                    "involvedObject": {"apiVersion": "autoscaling/v2", "kind": "HorizontalPodAutoscaler", "name": "example", "namespace": "default"},
                    "reason": "SuccessfulRescale", "message": "New size: 2", "type": "Normal",
                    "source": {"component": "horizontal-pod-autoscaler"},
                }), epoch).await
            }
        });
        tokio::time::timeout(READ_TIMEOUT, async {
            while cluster.seq.load(Ordering::Relaxed) < seq + 2 {
                assert!(!pending.is_finished(), "the HTTP request never reached Raft");
                assert!(!event.is_finished(), "the Event create bypassed the Raft term gate");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await?;
        let before = cluster.raft.metrics().borrow().clone();
        cluster.raft.append_entries(AppendEntriesRequest {
            vote: Vote::new_committed(before.current_term + 1, cluster.id + 1),
            prev_log_id: before.last_applied,
            entries: Vec::new(),
            leader_commit: before.last_applied,
        }).await?;
        wait.metrics(|m| m.current_leader != Some(cluster.id), "the first term ends").await?;
        cluster.raft.trigger().elect().await?;
        let elected = wait.metrics(
            |m| m.state == ServerState::Leader && m.current_leader == Some(cluster.id) && m.current_term > before.current_term + 1,
            "the original server leads in a new term",
        ).await?;
        drop(membership);

        let (status, body) = tokio::time::timeout(READ_TIMEOUT, pending).await???;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
        assert_eq!(tokio::time::timeout(READ_TIMEOUT, event).await??.unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        assert!(api.get_object("", "events", "default", "completed-scale").is_none());
        assert_eq!(cluster.raft.metrics().borrow().last_log_index, elected.last_log_index);
        let key = crate::kube::store::ObjectKey::new("scale.example.test", "widgets", "default", "one");
        assert_eq!(api.store().get(&key).unwrap()["spec"]["replicas"], 1);

        let (status, body) = tokio::time::timeout(READ_TIMEOUT, patch(3)).await??;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(api.store().get(&key).unwrap()["spec"]["replicas"], 3);
        assert_eq!(cluster.log.last_incompatible(types::SINGLE_MUTATION_GUARD), cluster.status().last_log_index);
        server.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn historical_generation_one_blocks_writes_until_fresh_advertisement() -> Result<()> {
        let (_dir, store, cluster) = test_cluster(true).await?;
        let (key, update) = guarded_update(&cluster).await;
        let mut legacy = cluster.raft.metrics().borrow().membership_config.membership().get_node(&cluster.id).unwrap().clone();
        legacy.mutation = types::SINGLE_MUTATION_GUARD;
        cluster.raft.change_membership(ChangeMembers::SetNodes(BTreeMap::from([(cluster.id, legacy.clone())])), false).await?;
        assert!(matches!(cluster.propose(update.clone(), true).await, Err(StoreError::Conflict)));
        assert_eq!(store.get(&key).unwrap()["data"]["value"], 1);
        cluster.add_member(MemberRequest {
            id: cluster.id, name: legacy.name, addr: legacy.addr, raft: legacy.raft,
            mutation: types::SINGLE_MUTATION_GUARD,
            enforces_precondition: true,
        }).await?;
        let mut extended = update.clone();
        extended.term = Some(cluster.status().term);
        assert!(matches!(cluster.propose(extended, true).await, Err(StoreError::Conflict)));
        cluster.propose(update, true).await.unwrap();
        assert_eq!(store.get(&key).unwrap()["data"]["value"], 2);
        cluster.advertise_mutation_guard().await?;
        assert_eq!(cluster.raft.with_raft_state(move |state| {
            state.membership_state.effective().membership().nodes().next().unwrap().1.guard_generation()
        }).await?, types::MULTI_MUTATION_GUARD);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_learner_leaves_guarded_writes_unblocked_and_cannot_promote_after_removal() -> Result<()> {
        let (_dir, store, cluster) = test_cluster(true).await?;
        let (key, update) = guarded_update(&cluster).await;
        let id = cluster.id + 1;
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = socket.local_addr()?.to_string();
        let req = MemberRequest {
            id, name: "learner".into(), addr: addr.clone(), raft: addr, mutation: types::MULTI_MUTATION_GUARD, enforces_precondition: true,
        };
        let join = tokio::spawn({
            let cluster = cluster.clone();
            async move { cluster.add_member(req).await }
        });
        cluster.raft.wait(Some(Duration::from_secs(3))).metrics(
            |m| m.membership_config.membership().learner_ids().any(|learner| learner == id),
            "learner capability is published",
        ).await?;
        assert!(!join.is_finished());
        tokio::time::timeout(Duration::from_secs(2), cluster.propose(update, true)).await?.unwrap();
        assert_eq!(store.get(&key).unwrap()["data"]["value"], 2);
        tokio::time::timeout(Duration::from_secs(2), cluster.remove_member("learner")).await??;
        assert!(tokio::time::timeout(Duration::from_secs(2), join).await??.is_err());
        assert!(cluster.raft.metrics().borrow().membership_config.membership().get_node(&id).is_none());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn learner_retry_keeps_the_snapshot_stream_and_promotes_after_catch_up() -> Result<()> {
        use hyper_util::rt::TokioIo;
        use tokio::sync::Notify;

        let leader_dir = tempfile::tempdir()?;
        let learner_dir = tempfile::tempdir()?;
        let learner_api = Arc::new(ApiState::open_with(Arc::new(Store::open(None)?), None, "127.0.0.1:0".into(), false)?);
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = socket.local_addr()?.to_string();
        let tls = learner_api.tls().unwrap();
        let learner = start_test_cluster(learner_dir.path(), learner_api.store_arc(), tls, addr, false).await?;
        learner_api.attach_ha(learner.clone());
        let leader_store = Arc::new(Store::open(None)?);
        let leader_socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let leader_addr = leader_socket.local_addr()?.to_string();
        let leader_api = Arc::new(ApiState::open_with(leader_store.clone(), None, leader_addr.clone(), false)?);
        let leader = start_test_cluster(leader_dir.path(), leader_store.clone(), tls, leader_addr, true).await?;
        leader_api.attach_ha(leader.clone());
        let (key, mutation) = guarded_update(&leader).await;
        leader.propose(mutation, true).await.expect("commit the guarded write");
        let purged = leader.prepare_learner_log(0).await?.context("the learner needs a snapshot")?;
        assert!(purged > 0);

        let snapshots = Arc::new(AtomicU64::new(0));
        let started = Arc::new(Notify::new());
        let (release, held) = watch::channel(false);
        let server = tokio::spawn({
            let (snapshots, started) = (snapshots.clone(), started.clone());
            let learner_api = learner_api.clone();
            async move {
                while let Ok((stream, _)) = socket.accept().await {
                    let (api, snapshots, started, held) = (learner_api.clone(), snapshots.clone(), started.clone(), held.clone());
                    tokio::spawn(async move {
                        let Ok(tls) = api.tls().unwrap().accept_raft(stream).await else { return };
                        let handle = hyper::service::service_fn(move |req: Request<Incoming>| {
                            let (api, snapshots, started, mut held) = (api.clone(), snapshots.clone(), started.clone(), held.clone());
                            async move {
                                if req.uri().path().ends_with("/raft/snapshot") {
                                    snapshots.fetch_add(1, Ordering::Relaxed);
                                    started.notify_one();
                                    let _ = held.wait_for(|released| *released).await;
                                }
                                Ok::<_, std::convert::Infallible>(serve(&api, req).await)
                            }
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(tls), handle).await;
                    });
                }
            }
        });
        let request = || MemberRequest {
            id: learner.id, name: learner.name.clone(), addr: learner.addr.clone(), raft: learner.raft_addr.clone(),
            mutation: types::MULTI_MUTATION_GUARD,
            enforces_precondition: true,
        };
        let first = tokio::spawn({
            let leader = leader.clone();
            let req = request();
            async move { leader.add_member_wait(req, Duration::from_secs(3)).await }
        });
        tokio::time::timeout(Duration::from_secs(3), started.notified()).await?;
        let error = first.await?.unwrap_err();
        assert!(error.to_string().contains("learner catches up"), "{error:#}");
        let registration = leader.status().last_log_index;

        let error = leader.add_member_wait(request(), Duration::from_millis(300)).await.unwrap_err();
        assert!(error.to_string().contains("learner catches up"), "{error:#}");
        assert_eq!(leader.status().last_log_index, registration, "a retry appended another membership entry");
        assert!(learner_api.store().get(&key).is_none());

        release.send(true)?;
        leader.add_member(request()).await?;
        assert_eq!(snapshots.load(Ordering::Relaxed), 1);
        assert!(leader.status().servers.iter().any(|s| s.voter && s.id == learner.id));
        assert_eq!(learner_api.store().get(&key), leader_store.get(&key));

        // An agent on the follower can use an Event guard. The leader must
        // commit the rejection and the follower must observe it.
        let learner_store = learner_api.store_arc();
        let leader_server = tokio::spawn(async move {
            while let Ok((stream, _)) = leader_socket.accept().await {
                let (leader_api, learner_api) = (leader_api.clone(), learner_api.clone());
                tokio::spawn(async move {
                    let Ok(tls) = learner_api.tls().unwrap().accept_raft(stream).await else { return };
                    let handle = hyper::service::service_fn(move |req| {
                        let api = leader_api.clone();
                        async move { Ok::<_, std::convert::Infallible>(serve(&api, req).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), handle).await;
                });
            }
        });
        let missing = crate::kube::store::ObjectKey::new("", "configmaps", "default", "missing-source");
        let mut event = Mutation::new(crate::kube::store::MutationKind::Delete, key.clone(), None, None).unwrap();
        event.precondition = Some((missing, 1));
        assert_eq!(learner.propose(event, false).await, Err(StoreError::Conflict));
        assert_eq!(leader_store.get(&key), learner_store.get(&key));
        assert_eq!(leader.last_applied(), learner.last_applied());
        leader_server.abort();
        server.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn older_learner_snapshot_covers_retained_guarded_entries() -> Result<()> {
        use crate::kube::store::{MutationKind, ObjectKey, RevisionGuard, resource_version};

        let (dir, store, cluster) = test_cluster(true).await?;
        let key = |name| ObjectKey::new("", "configmaps", "default", name);
        let object = |name, value| json!({"metadata": {"name": name}, "data": {"value": value}});
        let target = key("target");
        let dependency = key("dependency");
        let guard = cluster.propose(Mutation::new(MutationKind::Create, dependency.clone(), Some(object("dependency", "1")), None).unwrap(), true).await.unwrap();
        let created = cluster.propose(Mutation::new(MutationKind::Create, target.clone(), Some(object("target", "1")), None).unwrap(), true).await.unwrap();
        let mut single = Mutation::new(MutationKind::Update, target.clone(), Some(object("target", "2")), resource_version(&created)).unwrap();
        single.guard = Some(RevisionGuard { key: dependency, rv: resource_version(&guard).unwrap() });
        let applied = cluster.propose(single.clone(), true).await.unwrap();
        let single_index = cluster.log.last_incompatible(0).unwrap();
        assert!(cluster.log.last_incompatible(types::SINGLE_MUTATION_GUARD).is_none());

        let mut extended = single;
        extended.object = Some(serde_json::value::to_raw_value(&object("target", "3"))?);
        extended.expected_rv = resource_version(&applied);
        extended.term = Some(cluster.status().term);
        cluster.propose(extended, true).await.unwrap();
        let extended_index = cluster.log.last_incompatible(types::SINGLE_MUTATION_GUARD).unwrap();
        assert!(extended_index > single_index);

        assert!(cluster.prepare_learner_log(types::MULTI_MUTATION_GUARD).await?.is_none());
        assert_eq!(cluster.prepare_learner_log(types::SINGLE_MUTATION_GUARD).await?, Some(extended_index));
        assert!(cluster.log.last_incompatible(0).is_none());
        let restored = Arc::new(Store::open(None)?);
        sm::StateMachine::open(&dir.path().join("raft/snapshots"), restored.clone())?;
        assert_eq!(restored.get(&target), store.get(&target));
        assert_eq!(restored.current_rv(), store.current_rv());
        Ok(())
    }

    #[test]
    fn authorities() {
        assert_eq!(authority("https://10.0.0.1:6443/"), "10.0.0.1:6443");
        assert_eq!(authority("https://server"), "server:6443");
        assert_eq!(authority("10.0.0.2"), "10.0.0.2:6443");
        assert_eq!(authority("http://a:80"), "a:80");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn read_batcher_shares_fetches() {
        let batcher = Arc::new(ReadBatcher::default());
        let fetches = Arc::new(AtomicU64::new(0));
        let mut tasks = Vec::new();
        for _ in 0..50 {
            let (b, f) = (batcher.clone(), fetches.clone());
            tasks.push(tokio::spawn(async move {
                b.get(|| async {
                    let n = f.fetch_add(1, Ordering::SeqCst) + 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok(n)
                })
                .await
                .unwrap()
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert!(fetches.load(Ordering::SeqCst) <= 3, "{} fetches", fetches.load(Ordering::SeqCst));
    }

    #[test]
    fn mixed_version_raft_refuses_guarded_mutations_until_all_members_publish() -> Result<()> {
        use crate::kube::store::{MutationKind, ObjectKey};

        let dir = tempfile::tempdir()?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let result = rt.block_on(async {
            let signer = crate::kube::sa_token::TokenSigner::load_or_create(Some(dir.path()))?;
            let tls = crate::kube::tls::ServerTls::load_or_create(Some(dir.path()), &signer)?;
            let store = Arc::new(Store::open(None)?);
            let opts = Options {
                name: "s1".into(),
                advertise: "127.0.0.1:1".into(),
                advertise_raft: "127.0.0.1:2".into(),
                data_dir: dir.path().to_path_buf(),
                cluster_init: true,
                join: None,
                peer_tls: None,
            };
            let cluster = Cluster::start(&opts, store.clone(), tls.ca_pem(), "test-secret", None).await?;
            store.set_replicator(cluster.clone());
            let key_a = ObjectKey::new("", "configmaps", "default", "a");
            let key_b = ObjectKey::new("", "configmaps", "default", "b");
            let cm = |name: &str| {
                json!({"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":name,"namespace":"default","uid":name}})
            };

            // Add a baseline learner that has not published precondition support.
            cluster
                .raft
                .add_learner(
                    2,
                    ServerNode {
                        name: "baseline".into(),
                        addr: "127.0.0.1:3".into(),
                        raft: "127.0.0.1:4".into(),
                        enforces_precondition: false,
                        ..Default::default()
                    },
                    false,
                )
                .await?;

            // Unguarded mutations continue to work in a mixed cluster.
            let created = store.create(key_a.clone(), cm("a")).unwrap();
            let rv_a = crate::kube::store::resource_version(&created).unwrap();

            // Guarded mutations (precondition or absent) are refused before proposing.
            // Read the log directly from the Raft core. Published metrics
            // may still show the index before the successful create above.
            let log_ids = || cluster.raft.with_raft_state(|state| state.log_ids.clone());
            let log_before = log_ids().await?;
            let mut with_precond = Mutation::new(MutationKind::Create, key_b.clone(), Some(cm("b")), None).unwrap();
            with_precond.precondition = Some((key_a.clone(), rv_a));
            assert!(matches!(store.commit_mutation(with_precond), Err(StoreError::Unavailable(_))));
            assert_eq!(log_ids().await?, log_before);
            assert!(store.get(&key_b).is_none());

            let mut with_absent = Mutation::new(MutationKind::Create, key_b.clone(), Some(cm("b")), None).unwrap();
            with_absent.absent = Some(ObjectKey::new("", "configmaps", "default", "missing"));
            assert!(matches!(store.commit_mutation(with_absent), Err(StoreError::Unavailable(_))));
            assert_eq!(log_ids().await?, log_before);
            assert!(store.get(&key_b).is_none());

            // Once the remaining member publishes capability, guarded mutations are applied.
            cluster.note_precondition_support(2).await?;
            let mut with_precond = Mutation::new(MutationKind::Create, key_b.clone(), Some(cm("b")), None).unwrap();
            with_precond.precondition = Some((key_a.clone(), rv_a + 1));
            assert_eq!(store.commit_mutation(with_precond), Err(StoreError::Conflict));
            assert!(store.get(&key_b).is_none());

            let log_before = log_ids().await?;
            let error = cluster.add_member(MemberRequest {
                id: 3, name: "old-after-guard".into(),
                addr: "127.0.0.1:5".into(), raft: "127.0.0.1:6".into(),
                mutation: types::MULTI_MUTATION_GUARD,
                enforces_precondition: false,
            }).await.unwrap_err();
            assert!(error.to_string().contains("Raft history requires Event guard generation 1"));
            assert_eq!(log_ids().await?, log_before);
            assert!(cluster.raft.metrics().borrow().membership_config.membership().get_node(&3).is_none());

            // Simulate a membership entry written by a leader that omits
            // capability fields. The publisher has already advertised once.
            assert!(cluster.self_enforces_precondition());
            let mut metrics = cluster.raft.metrics();
            let mut node = metrics.borrow().membership_config.membership().get_node(&cluster.id).unwrap().clone();
            node.enforces_precondition = false;
            let reset = cluster.raft.change_membership(ChangeMembers::SetNodes(BTreeMap::from([(cluster.id, node)])), false).await?;
            tokio::time::timeout(Duration::from_secs(5), metrics.wait_for(|m| {
                // Ignore the original advertisement still visible before
                // the reset reaches the metrics channel.
                m.membership_config.log_id().is_some_and(|id| id.index > reset.log_id.index)
                    && m.membership_config.membership().get_node(&cluster.id).is_some_and(|node| node.enforces_precondition)
            })).await??;

            let mut with_precond = Mutation::new(MutationKind::Create, key_b.clone(), Some(cm("b")), None).unwrap();
            with_precond.precondition = Some((key_a, rv_a));
            store.commit_mutation(with_precond).unwrap();
            assert!(store.get(&key_b).is_some());
            Ok(())
        });
        rt.shutdown_background();
        result
    }

    /// A runtime whose workers are all blocked in `wait_for` as it shuts
    /// down still drops its tasks once the server stops. Without the stop
    /// signal some of these runtimes never did (their listener task, here
    /// `Sentinel`, lived on).
    #[test]
    fn wait_for_does_not_hold_a_runtime_that_shuts_down() {
        struct Sentinel(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Sentinel {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let mut stuck = 0;
        for _ in 0..300 {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let sentinel = Sentinel(dropped.clone());
            rt.spawn(async move {
                let _sentinel = sentinel;
                std::future::pending::<()>().await
            });
            let stopping = Arc::new(watch::channel(false).0);
            for _ in 0..8 {
                let stopping = stopping.clone();
                rt.spawn(async move {
                    loop {
                        wait_for(&stopping, tokio::time::sleep(Duration::from_micros(100)));
                        tokio::task::yield_now().await;
                    }
                });
            }
            std::thread::sleep(Duration::from_millis(3));
            stopping.send_replace(true);
            rt.shutdown_background();
            let start = std::time::Instant::now();
            while !dropped.load(Ordering::SeqCst) {
                if start.elapsed() > Duration::from_secs(2) {
                    stuck += 1;
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(stuck, 0, "{stuck} of 300 runtimes kept their tasks after shutting down");
    }
}
