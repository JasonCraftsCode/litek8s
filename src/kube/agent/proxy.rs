//! The node's service proxy (what kube-proxy does).
//!
//! The API server pushes every Service with its backends over the agent
//! connection. From them the agent keeps, after a short debounce:
//!
//! - ClusterIPs: one NAT chain of DNAT rules (spread over the ready
//!   endpoints with `statistic`), loaded atomically with `iptables-restore`
//!   into the network namespace the pods route through. The runtime decides
//!   how (for Docker, a small privileged helper container on the host
//!   network, so it also works when Docker runs inside a VM).
//! - NodePorts: plain TCP listeners on the node that relay to an endpoint,
//!   so they answer on the node's own address wherever the runtime runs.
//! - LoadBalancer ports: on a server or node (not the dev sandbox, which
//!   publishes them on the host's loopback), a LoadBalancer Service's own
//!   ports (80, 443) are listened on too, like k3s's servicelb, so its
//!   status address (a node's) answers on them. A port the node already
//!   uses (sshd's 22) is left alone and logged.
//!   When the node cannot reach the endpoint's address (Docker in a VM, see
//!   `probe.rs`), the relay goes through the pod's sandbox instead.

#[cfg(any(target_os = "linux", test))]
mod conntrack;
pub(super) mod kernel;
pub(super) mod transparent;
#[cfg(target_os = "linux")]
pub(crate) use transparent::cleanup as cleanup_peer_node_ports;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use super::overlay::{HostSourceMapping, NodePeer};
use super::runtime::{ExecSession, PodRuntime};
use crate::integrations::LoadBalancerOwner;
use crate::kube::ip::{Cidr, Family};
use crate::kube::service::{self, PortKind, has_node_ports, port_number};

/// Connect to `ip:port` from inside the network namespace of the pod with
/// that address (set by the agent).
pub(crate) type InPodDial = Arc<dyn Fn(String, u16) -> futures_util::future::BoxFuture<'static, Option<ExecSession>> + Send + Sync>;

pub(crate) const CHAIN: &str = "LITEK8S-SERVICES";
pub(super) const LOCAL_EXTERNAL_CHAIN: &str = "LITEK8S-LOCAL-EXTERNAL";
pub(super) const LOCAL_LB_CHAIN: &str = "LITEK8S-LOCAL-LB";
const PROXY_SYNC_DEADLINE: Duration = Duration::from_secs(60);

pub(super) const HAIRPIN_CHAIN: &str = "LITEK8S-SERVICE-SNAT";

/// A requested external node cannot take over while bundled chains remain,
/// or while the host rules cannot be inspected.
pub(super) fn check_external_host() -> anyhow::Result<()> {
    use anyhow::Context;

    for table in ["nat", "filter", "mangle"] {
        let out = std::process::Command::new("iptables")
            .args(["-w", "5", "-t", table, "-S"])
            .output()
            .with_context(|| format!("inspect host iptables {table} before starting external Service forwarding"))?;
        if !out.status.success() {
            return Err(super::ExternalTakeover {
                message: format!("cannot inspect host iptables {table}: {}", String::from_utf8_lossy(&out.stderr).trim()),
            }
            .into());
        }
        bundled_service_chain(table, &String::from_utf8_lossy(&out.stdout))?;
    }
    Ok(())
}

/// `iptables -S` still defines a bundled Service chain. Exact chain name:
/// a longer name is a different chain.
pub(super) fn bundled_service_chain(table: &str, rules: &str) -> anyhow::Result<()> {
    for chain in [CHAIN, HAIRPIN_CHAIN, LOCAL_EXTERNAL_CHAIN, LOCAL_LB_CHAIN, transparent::CHAIN] {
        if rules.lines().any(|line| line.strip_prefix("-N ") == Some(chain)) {
            return Err(super::ExternalTakeover {
                message: format!("bundled Service chain {chain} remains in iptables {table}; stop bundled forwarding and clean its rules before switching owners"),
            }
            .into());
        }
    }
    Ok(())
}

#[derive(Default)]
struct Services {
    entries: BTreeMap<ServiceKey, ServiceEntry>,
    owner: LoadBalancerOwner,
    staged: Option<ServiceSync>,
    ready: bool,
    /// Only a completed marked snapshot proves this process knows the
    /// whole ruleset. Legacy reconnects merge into that state.
    authoritative: bool,
}

type ServiceKey = (String, String);
type ServiceEntry = (Value, Option<Value>);

#[derive(Default)]
struct ServiceSync {
    owner: LoadBalancerOwner,
    entries: BTreeMap<ServiceKey, Option<ServiceEntry>>,
    state: SyncState,
}

#[derive(Default, PartialEq, Eq)]
enum SyncState {
    #[default]
    BeforePodSync,
    Snapshot,
    LegacyUpdates,
}

impl Services {
    fn apply(&mut self, key: ServiceKey, entry: Option<ServiceEntry>) {
        match entry {
            Some(entry) => {
                self.entries.insert(key, entry);
                self.ready = true;
            }
            None => {
                self.entries.remove(&key);
            }
        }
    }

    fn ready(&self) -> bool {
        self.ready && self.staged.is_none()
    }

    fn port(&self, listen_port: u16, kind: PortKind) -> Option<(&ServiceKey, &ServiceEntry, &Value)> {
        self.entries.iter().find_map(|(key, entry)| {
            let svc = &entry.0;
            let field = match kind {
                PortKind::NodePort if has_node_ports(svc) => "/nodePort",
                PortKind::LoadBalancer if service::owned_load_balancer(svc, self.owner) => "/port",
                _ => return None,
            };
            let port = svc.pointer("/spec/ports")?.as_array()?.iter()
                .find(|p| matches!(s(p, "/protocol"), "" | "TCP") && port_number(p, field) == Some(listen_port))?;
            Some((key, entry, port))
        })
    }
}

struct CacheInner {
    /// Published (namespace, name) → Service. Stays on the
    /// previous complete list until the next sync is finished.
    entries: BTreeMap<(String, String), Value>,
    staged: Stage,
    /// Bumped when a sync starts and when it is published, so an environment
    /// built across an await can see that its list is no longer current.
    generation: u64,
}

enum Stage {
    Ready,
    /// Batches of one [`super::protocol::Message::ServiceSnapshot`].
    Snapshot { links: BTreeMap<(String, String), Value> },
    /// [`super::protocol::Message::ServiceUpdate`]s from a server that does
    /// not send snapshots, until its [`super::protocol::Message::SyncDone`].
    Legacy { links: BTreeMap<(String, String), Value> },
}

pub(super) struct ServiceCache {
    inner: Mutex<CacheInner>,
    /// `false` while a reconnect sync has not been published. Container
    /// environment construction waits for `true`.
    published: watch::Sender<bool>,
}

impl Default for ServiceCache {
    fn default() -> Self {
        let (published, _) = watch::channel(true);
        Self {
            inner: Mutex::new(CacheInner { entries: BTreeMap::new(), staged: Stage::Ready, generation: 1 }),
            published,
        }
    }
}

impl ServiceCache {
    fn write_entry(map: &mut BTreeMap<(String, String), Value>, namespace: String, name: String, service: Option<Value>) {
        match service {
            Some(svc) => {
                map.insert((namespace, name), svc);
            }
            None => {
                map.remove(&(namespace, name));
            }
        }
    }

    /// Apply one Service change. While a sync is staged, the published list
    /// is left untouched. The server sends snapshot batches before live
    /// updates. Legacy updates wait for `SyncDone`.
    pub(crate) fn update(&self, namespace: String, name: String, service: Option<Value>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        match &mut inner.staged {
            Stage::Ready => {
                Self::write_entry(&mut inner.entries, namespace, name, service);
                true
            }
            Stage::Legacy { links } => {
                Self::write_entry(links, namespace, name, service);
                false
            }
            Stage::Snapshot { .. } => false,
        }
    }

    fn begin(&self, staged: Stage) {
        let mut inner = self.inner.lock().unwrap();
        inner.staged = staged;
        inner.generation = inner.generation.wrapping_add(1);
        drop(inner);
        self.published.send_replace(false);
    }

    /// Keep the last complete list visible, but stop container restarts
    /// until the snapshot's last batch is published.
    pub(super) fn hold_for_snapshot(&self) {
        self.begin(Stage::Snapshot { links: BTreeMap::new() });
    }

    /// Stage [`Message::ServiceUpdate`](super::protocol::Message::ServiceUpdate)
    /// from a server that does not send snapshots, until `SyncDone`.
    pub(super) fn hold_for_legacy(&self) {
        self.begin(Stage::Legacy { links: BTreeMap::new() });
    }

    /// Older bundled servers send Pod SyncDone before their incremental
    /// Service updates. Drop any interrupted sync and keep its published list.
    pub(super) fn resume_legacy_updates(&self) {
        let mut inner = self.inner.lock().unwrap();
        if matches!(inner.staged, Stage::Ready) {
            return;
        }
        inner.staged = Stage::Ready;
        inner.generation = inner.generation.wrapping_add(1);
        drop(inner);
        self.published.send_replace(true);
    }

    #[cfg(test)]
    pub(super) fn snapshot_pending(&self) -> bool {
        matches!(self.inner.lock().unwrap().staged, Stage::Snapshot { .. })
    }

    pub(super) fn ready(&self) -> bool {
        matches!(self.inner.lock().unwrap().staged, Stage::Ready)
    }

    pub(super) fn generation(&self) -> u64 {
        self.inner.lock().unwrap().generation
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<bool> {
        self.published.subscribe()
    }

    /// Publish a reconnect's Service list in one step.
    #[cfg(test)]
    pub(super) fn replace(&self, services: Vec<(String, String, Value)>) {
        let mut inner = self.inner.lock().unwrap();
        inner.entries.clear();
        for (namespace, name, service) in services {
            inner.entries.insert((namespace, name), service);
        }
        inner.staged = Stage::Ready;
        inner.generation = inner.generation.wrapping_add(1);
        drop(inner);
        self.published.send_replace(true);
    }

    /// Add one snapshot batch. `more` keeps the published list. The last
    /// batch replaces it in one step.
    pub(super) fn push_snapshot(&self, batch: Vec<super::protocol::ServiceLink>, more: bool) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let mut stage = std::mem::replace(&mut inner.staged, Stage::Ready);
        if !matches!(stage, Stage::Snapshot { .. }) {
            if more {
                stage = Stage::Snapshot { links: BTreeMap::new() };
                inner.generation = inner.generation.wrapping_add(1);
            } else {
                inner.entries.clear();
                for link in batch {
                    inner.entries.insert((link.namespace, link.name), link.service);
                }
                inner.staged = Stage::Ready;
                inner.generation = inner.generation.wrapping_add(1);
                drop(inner);
                self.published.send_replace(true);
                return true;
            }
        }
        let Stage::Snapshot { mut links } = stage else { unreachable!("snapshot stage") };
        for link in batch {
            links.insert((link.namespace, link.name), link.service);
        }
        if more {
            inner.staged = Stage::Snapshot { links };
            drop(inner);
            self.published.send_replace(false);
            return false;
        }
        inner.entries = links;
        inner.staged = Stage::Ready;
        inner.generation = inner.generation.wrapping_add(1);
        drop(inner);
        self.published.send_replace(true);
        true
    }

    /// Publish the legacy incremental list. No-op unless that sync is open.
    pub(super) fn finish_legacy(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if !matches!(inner.staged, Stage::Legacy { .. }) {
            return false;
        }
        let Stage::Legacy { links } = std::mem::replace(&mut inner.staged, Stage::Ready) else { return false };
        inner.entries = links;
        inner.generation = inner.generation.wrapping_add(1);
        drop(inner);
        self.published.send_replace(true);
        true
    }

    /// The published Services of a namespace. Unchanged while a sync is staged.
    #[cfg(test)]
    pub(crate) fn namespace_services(&self, namespace: &str) -> Vec<Value> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|((ns, _), _)| ns == namespace)
            .map(|(_, svc)| svc.clone())
            .collect()
    }

    /// Readiness and the namespace's published Services, under one lock.
    /// `None` while a sync is staged, so a container cannot build its
    /// environment from a list the reconnect has already retired.
    pub(super) fn environment(&self, namespace: &str) -> Option<(u64, Vec<Value>)> {
        let inner = self.inner.lock().unwrap();
        if !matches!(inner.staged, Stage::Ready) {
            return None;
        }
        let services = inner.entries.iter().filter(|((ns, _), _)| ns == namespace).map(|(_, svc)| svc.clone()).collect();
        Some((inner.generation, services))
    }
}

struct PortListener {
    kind: PortKind,
    task: JoinHandle<()>,
    transparent: bool,
    picker: BackendPicker,
}

type Listeners = Mutex<HashMap<u16, PortListener>>;

#[derive(Default)]
struct PodNetworks {
    local: Vec<(u32, u8)>,
    peers: Vec<(u32, u8)>,
    node_destinations: BTreeSet<Ipv4Addr>,
    source_preserving_peers: HashMap<String, (u32, u8)>,
}

#[derive(Default)]
pub(crate) struct Proxy {
    services: Mutex<Services>,
    changed: Notify,
    node: String,
    node_ip: Option<IpAddr>,
    overlay_source: Option<Ipv4Addr>,
    /// Pod networks whose clients use cluster endpoints under Local policy.
    /// `local` is this node's pod CIDR and the cluster CIDR. `peers` is the
    /// latest peer list and is replaced when that list changes. An overlay
    /// source stays inside those networks. A remote host is not a pod, even
    /// when it uses an address installed crun used to masquerade as.
    pod_networks: Mutex<PodNetworks>,
    pending_sync: Mutex<Option<Instant>>,
    node_ports: Listeners,
    /// Listeners on the dev host's loopback, see [`crate::dev::broker`].
    host_ports: Listeners,
    /// Publish bundled Service ports on the node's addresses.
    pub(crate) publish_lb: std::sync::atomic::AtomicBool,
    pub(crate) in_pod: std::sync::OnceLock<InPodDial>,
    /// The node routes to every pod address (crun, also across nodes over
    /// the overlay): a slow connect is a slow backend, not a missing route.
    pub(crate) direct: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone, PartialEq)]
struct Backend {
    ip: String,
    port: u16,
    node: Option<String>,
}

struct PortTarget {
    backends: Vec<Backend>,
    affinity: Option<AffinityPolicy>,
    external_local: bool,
}

#[derive(PartialEq)]
struct AffinityPolicy {
    service: ServiceKey,
    uid: String,
    kind: PortKind,
    external_local: bool,
    timeout: Duration,
}

#[derive(Default)]
struct BackendPicker {
    next: usize,
    policy: Option<AffinityPolicy>,
    sticky: HashMap<IpAddr, (Backend, Instant)>,
    last_sweep: Option<Instant>,
}

impl BackendPicker {
    fn sweep(&mut self, now: Instant) {
        let Some(policy) = &self.policy else { return };
        self.sticky.retain(|_, (_, at)| now.duration_since(*at) < policy.timeout);
        let target = self.sticky.len().max(16);
        if self.sticky.capacity() > target.saturating_mul(4) {
            self.sticky.shrink_to(target);
        }
        self.last_sweep = Some(now);
    }

    fn pick(&mut self, target: PortTarget, peer: IpAddr, now: Instant) -> Option<Backend> {
        if self.policy != target.affinity {
            *self = Self { policy: target.affinity, ..Self::default() };
        }
        if let Some(policy) = &self.policy {
            // Bound full scans on busy ports. Always check the caller's
            // own timeout, including between sweeps.
            let timeout = policy.timeout;
            let interval = timeout.min(Duration::from_secs(60));
            if self.last_sweep.is_none_or(|last| now.duration_since(last) >= interval) {
                self.sweep(now);
            }
            if let Some((backend, at)) = self.sticky.get_mut(&peer)
                && now.duration_since(*at) < timeout && target.backends.contains(backend)
            {
                *at = now;
                return Some(backend.clone());
            }
        }
        if target.backends.is_empty() {
            return None;
        }
        let backend = target.backends[self.next % target.backends.len()].clone();
        self.next = self.next.wrapping_add(1);
        if self.policy.is_some() {
            self.sticky.insert(peer, (backend.clone(), now));
        }
        Some(backend)
    }
}

fn ipv4_network(cidr: &str) -> Option<(u32, u8)> {
    let (addr, prefix) = cidr.split_once('/')?;
    let prefix: u8 = prefix.parse().ok().filter(|prefix| *prefix <= 32)?;
    let ip = u32::from(addr.parse::<std::net::Ipv4Addr>().ok()?);
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
    Some((ip & mask, prefix))
}

fn ipv4_network_contains(net: (u32, u8), ip: std::net::Ipv4Addr) -> bool {
    let (addr, prefix) = net;
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
    (u32::from(ip) & mask) == addr
}

impl Backend {
    fn is_ipv4(&self) -> bool {
        self.ip.parse::<Ipv4Addr>().is_ok()
    }
}

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

/// Prefer ready endpoints across all matching slices. Evaluate fallback
/// within the selected policy so remote readiness never blocks local draining.
fn backends(svc_port: &Value, endpoints: Option<&Value>, node: Option<&str>) -> Vec<Backend> {
    let Some(endpoints) = endpoints else { return Vec::new() };
    let ready = matching_backends(svc_port, &endpoints["subsets"], node);
    if ready.is_empty() {
        matching_backends(svc_port, &endpoints["servingTerminatingSubsets"], node)
    } else {
        ready
    }
}

fn matching_backends(svc_port: &Value, subsets: &Value, node: Option<&str>) -> Vec<Backend> {
    let name = s(svc_port, "/name");
    let protocol = crate::kube::store::service_port_protocol(svc_port);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for subset in subsets.as_array().into_iter().flatten() {
        let port = subset.get("ports").and_then(Value::as_array).into_iter().flatten()
            .find(|p| s(p, "/name") == name && crate::kube::store::service_port_protocol(p) == protocol)
            .and_then(|p| service::port_number(p, "/port"));
        let Some(port) = port else { continue };
        for addr in subset.get("addresses").and_then(Value::as_array).into_iter().flatten() {
            if let Some(ip) = addr.get("ip").and_then(Value::as_str).and_then(|ip| ip.parse::<IpAddr>().ok())
                && node.is_none_or(|node| s(addr, "/nodeName") == node)
                && seen.insert((ip, port))
            {
                let backend_node = addr.get("nodeName").and_then(Value::as_str).map(str::to_string);
                out.push(Backend { ip: ip.to_string(), port, node: backend_node });
            }
        }
    }
    out
}

/// The ClientIP session affinity timeout of a Service, if it has one.
fn affinity_seconds(svc: &Value) -> Option<u64> {
    (s(svc, "/spec/sessionAffinity") == "ClientIP")
        .then(|| svc.pointer("/spec/sessionAffinityConfig/clientIP/timeoutSeconds").and_then(Value::as_u64).unwrap_or(10800))
}

/// Only an absent or empty list is unrestricted. Never turn a configured
/// list into allow-all when no CIDR can match the incoming address family.
fn load_balancer_source_ranges(svc: &Value) -> Option<impl Iterator<Item = Cidr> + '_> {
    let ranges = svc.pointer("/spec/loadBalancerSourceRanges")?;
    if ranges.is_null() || ranges.as_array().is_some_and(Vec::is_empty) {
        return None;
    }
    Some(ranges.as_array().into_iter().flatten().filter_map(|v| v.as_str()?.trim().parse().ok()))
}

fn dnat_backends(out: &mut String, chain: &str, matching: &str, target: (&str, u64), backends: &[Backend], affinity: Option<u64>) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let tag = |backend: &Backend| {
        let mut hasher = DefaultHasher::new();
        (target.0, target.1, &backend.ip, backend.port).hash(&mut hasher);
        format!("LK{:016X}", hasher.finish())
    };
    if let Some(seconds) = affinity {
        for backend in backends {
            let _ = writeln!(out, "-A {chain} {matching} -m recent --name {} --rcheck --seconds {seconds} --reap --rsource -j DNAT --to-destination {}:{}", tag(backend), backend.ip, backend.port);
        }
    }
    for (index, backend) in backends.iter().enumerate() {
        let _ = write!(out, "-A {chain} {matching}");
        if index + 1 < backends.len() {
            let _ = write!(out, " -m statistic --mode random --probability {:.5}", 1.0 / (backends.len() - index) as f64);
        }
        if affinity.is_some() {
            let _ = write!(out, " -m recent --name {} --set --rsource", tag(backend));
        }
        let _ = writeln!(out, " -j DNAT --to-destination {}:{}", backend.ip, backend.port);
    }
}

impl Proxy {
    pub(crate) fn new(node: String, node_ip: &str, overlay_source: Option<Ipv4Addr>) -> Self {
        Self { node, node_ip: node_ip.parse().ok(), overlay_source, ..Self::default() }
    }

    /// Remember this node's own pod networks. A source in one of them is a
    /// pod client. Peer networks are replaced separately.
    pub(crate) fn recognize_pod_networks(&self, cidrs: impl IntoIterator<Item = impl AsRef<str>>) {
        let mut nets = self.pod_networks.lock().unwrap();
        for cidr in cidrs {
            if let Some(net) = ipv4_network(cidr.as_ref()) {
                if !nets.local.contains(&net) {
                    nets.local.push(net);
                }
            }
        }
    }

    /// Refresh the Pod source networks and the destinations used by bridge TPROXY.
    pub(crate) fn replace_peers(&self, peer_list: &[NodePeer], node_port_ips: &[Ipv4Addr], applied_session: Option<u64>) {
        let origin = applied_session.and_then(|session| {
            let IpAddr::V4(source) = self.node_ip? else { return None };
            let advertised_session = peer_list.iter().find(|peer| peer.name == self.node)?.host_source_session;
            (advertised_session == Some(session)).then_some(HostSourceMapping {
                overlay: self.overlay_source?,
                source,
                session,
            })
        });
        let mut peers = Vec::new();
        let mut destinations: BTreeSet<_> = node_port_ips.iter().copied().collect();
        let mut source_preserving_peers = HashMap::new();
        for peer in peer_list {
            if let Some(net) = ipv4_network(&peer.pod_cidr) {
                if !peers.contains(&net) {
                    peers.push(net);
                }
                if origin.is_some() && peer.confirmed_host_source == origin && (8..=30).contains(&net.1) {
                    source_preserving_peers.insert(peer.name.clone(), net);
                }
            }
            if peer.name != self.node {
                destinations.extend(peer.node_ips.iter().copied());
            }
        }
        destinations.retain(|ip| super::overlay::usable_node_ip(*ip));
        let mut networks = self.pod_networks.lock().unwrap();
        if networks.peers != peers || networks.node_destinations != destinations {
            networks.peers = peers;
            networks.node_destinations = destinations;
            self.changed.notify_one();
        }
        networks.source_preserving_peers = source_preserving_peers;
    }

    pub(crate) fn clear_confirmed_peers(&self) {
        self.pod_networks.lock().unwrap().source_preserving_peers.clear();
    }

    fn is_pod_network_ip(&self, ip: Ipv4Addr) -> bool {
        let nets = self.pod_networks.lock().unwrap();
        nets.local.iter().chain(nets.peers.iter()).any(|net| ipv4_network_contains(*net, ip))
    }

    /// True when the client is a process in this node's own network namespace
    /// (including `hostNetwork` pods), not a pod sandbox or a remote host.
    fn local_host_source(&self, source: IpAddr, arrived_on: Option<IpAddr>) -> bool {
        let source = source.to_canonical();
        if source.is_loopback() || self.node_ip == Some(source) {
            return true;
        }
        if arrived_on.is_some_and(|ip| {
            let ip = ip.to_canonical();
            !ip.is_unspecified() && ip == source
        }) {
            return true;
        }
        let IpAddr::V4(ip) = source else { return false };
        super::local_ipv4_addresses().contains(&ip)
    }

    /// Host traffic and pod clients keep cluster-wide endpoints. A LAN
    /// client, and a remote host, do not.
    ///
    /// `arrived_on` is the address the accepted socket was reached on. With
    /// `--publish all`, a Linux dev host dialing its own LAN address is
    /// that address on both sides, while the proxy's node address is the
    /// cell's. An external client of the same listener has a different peer.
    fn local_traffic_source(&self, source: IpAddr, arrived_on: Option<IpAddr>) -> bool {
        matches!(source.to_canonical(), IpAddr::V4(ip) if self.is_pod_network_ip(ip))
            || self.local_host_source(source, arrived_on)
    }

    /// Choose the source for a same-node host request to a Local NodePort.
    /// Remote runtime-owned endpoints receive the advertised node IP via
    /// conntrack on the destination node, over either WireGuard route.
    fn endpoint_source(&self, source: IpAddr, backend: &Backend, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        let node = backend.node.as_deref()?;
        if !self.local_host_source(source, None) {
            return None;
        }
        if node == self.node {
            return [Some(source), self.node_ip].into_iter().flatten().find_map(|ip| match ip.to_canonical() {
                IpAddr::V4(v4) if super::overlay::usable_node_ip(v4) && !self.is_pod_network_ip(v4) => Some(v4),
                _ => None,
            });
        }
        let overlay = self.overlay_source?;
        let networks = self.pod_networks.lock().unwrap();
        let &net = networks.source_preserving_peers.get(node)?;
        let offset = u32::from(ip).wrapping_sub(net.0);
        (ipv4_network_contains(net, ip) && offset >= 2 && offset < (1 << (32 - net.1)) - 1).then_some(overlay)
    }

    pub(crate) fn welcome(&self, owner: Option<LoadBalancerOwner>) {
        let mut services = self.services.lock().unwrap();
        // Servers without ownership send SyncDone before the Service list.
        // Pre-marker servers with ownership send the list before SyncDone.
        let state = if owner.is_some() { SyncState::BeforePodSync } else { SyncState::LegacyUpdates };
        services.staged = Some(ServiceSync { owner: owner.unwrap_or_default(), state, ..ServiceSync::default() });
    }

    pub(crate) fn disconnect(&self) {
        if let Some(stage) = self.services.lock().unwrap().staged.as_mut() {
            stage.entries.clear();
            stage.state = SyncState::LegacyUpdates;
        }
    }

    pub(crate) fn begin_sync(&self) {
        let mut services = self.services.lock().unwrap();
        let owner = services.staged.as_ref().map_or(services.owner, |stage| stage.owner);
        services.staged = Some(ServiceSync { owner, state: SyncState::Snapshot, ..ServiceSync::default() });
    }

    pub(crate) fn sync_done(&self) {
        let mut services = self.services.lock().unwrap();
        let Some(stage) = services.staged.take() else { return };
        if stage.state == SyncState::Snapshot {
            services.entries.clear();
            services.authoritative = true;
            services.ready = true;
        } else if stage.entries.is_empty() {
            // A bare Pod SyncDone has no authority to replace Service state.
            services.staged = Some(ServiceSync { state: SyncState::LegacyUpdates, ..stage });
            return;
        }
        services.owner = stage.owner;
        for (key, entry) in stage.entries {
            services.apply(key, entry);
        }
        if services.ready {
            self.changed.notify_one();
        }
    }

    pub(crate) fn update(&self, namespace: String, name: String, service: Option<Value>, endpoints: Option<Value>) {
        let mut services = self.services.lock().unwrap();
        let key = (namespace, name);
        // A proxy-name label transfers even an existing route. The separate
        // Service cache still needs the object for container environment links.
        let entry = service.filter(service::uses_default_proxy).map(|svc| (svc, endpoints));
        if let Some(stage) = services.staged.as_mut().filter(|stage| stage.state != SyncState::LegacyUpdates) {
            stage.entries.insert(key, entry);
            return;
        }
        if let Some(stage) = services.staged.take() {
            services.owner = stage.owner;
        }
        services.apply(key, entry);
        if services.ready {
            self.changed.notify_one();
        }
    }

    #[cfg(test)]
    pub(crate) fn namespace_services(&self, namespace: &str) -> Vec<Value> {
        self.services
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|((ns, _), _)| ns == namespace)
            .map(|(_, (svc, _))| svc.clone())
            .collect()
    }

    /// The NAT table for the current Services, and the filter table that
    /// rejects connections to a ClusterIP port without ready endpoints (as
    /// kube-proxy does): without it the SYN goes nowhere and the client
    /// waits for its TCP timeout (about two minutes on Linux), an app that
    /// starts before its database included.
    #[cfg(test)]
    fn rules(&self, external_ports: Option<&BTreeMap<u16, PortKind>>) -> String {
        self.service_rules(&self.services.lock().unwrap(), external_ports)
    }

    fn service_rules(&self, services: &Services, external_ports: Option<&BTreeMap<u16, PortKind>>) -> String {
        // Flush the external rules as well when a runtime stops using them.
        let mut out = format!("*nat\n:{CHAIN} - [0:0]\n:{LOCAL_EXTERNAL_CHAIN} - [0:0]\n:{LOCAL_LB_CHAIN} - [0:0]\n");
        let mut filter = String::new();
        for ((ns, name), (svc, eps)) in &services.entries {
            // Pods reach the API server at its own address (what
            // kubernetes.default.svc resolves to) on the Service's port
            // (443, in clients that hardcode https://kubernetes.default.svc).
            // When the API server does not listen there (the node leaves 443
            // to LoadBalancer Services), send that port to the one it does.
            if ns == "default" && name == "kubernetes" {
                for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                    let Some(svc_port) = port.get("port").and_then(Value::as_u64) else { continue };
                    for b in backends(port, eps.as_ref(), None).into_iter().filter(|b| u64::from(b.port) != svc_port && b.is_ipv4()) {
                        let _ = writeln!(out, "-A {CHAIN} -d {}/32 -p tcp -m tcp --dport {svc_port} -j DNAT --to-destination {}:{}", b.ip, b.ip, b.port);
                    }
                }
            }
            // Only IPv4 addresses (the rules are IPv4) and parsed ones.
            let ip = s(svc, "/spec/clusterIP");
            if ip.parse::<Ipv4Addr>().is_err() { continue; }
            let local = (s(svc, "/spec/internalTrafficPolicy") == "Local").then_some(self.node.as_str());
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                let protocol = s(port, "/protocol").to_lowercase();
                let protocol = if protocol.is_empty() { "tcp".to_string() } else { protocol };
                if protocol != "tcp" && protocol != "udp" {
                    continue;
                }
                let Some(svc_port) = port.get("port").and_then(Value::as_u64) else { continue };
                let targets: Vec<_> = backends(port, eps.as_ref(), local).into_iter().filter(Backend::is_ipv4).collect();
                let matching = format!("-d {ip}/32 -p {protocol} -m {protocol} --dport {svc_port}");
                if targets.is_empty() {
                    // Like kube-proxy, drop traffic excluded by Local and reject a port with no endpoints anywhere.
                    let remote_only = local.is_some() && backends(port, eps.as_ref(), None).iter().any(Backend::is_ipv4);
                    let action = if remote_only { "DROP" } else { "REJECT" };
                    let _ = writeln!(filter, "-A {CHAIN} {matching} -j {action}");
                }
                dnat_backends(&mut out, CHAIN, &matching, (ip, svc_port), &targets, affinity_seconds(svc));
            }
        }
        if let Some(bound) = external_ports {
            self.local_external_rules(&mut out, services, bound);
        }
        out.push_str("COMMIT\n");
        let _ = write!(out, "*filter\n:{CHAIN} - [0:0]\n{filter}COMMIT\n");
        out
    }

    /// External Local traffic to a bundled crun node can go straight to a
    /// local endpoint. Conntrack preserves its source address and reverses
    /// the destination translation on the reply. Node and pod sources
    /// continue to use the listeners' cluster-wide routing.
    fn local_external_rules(&self, out: &mut String, services: &Services, bound: &BTreeMap<u16, PortKind>) {
        if bound.is_empty() {
            return;
        }
        let _ = writeln!(out, "-A {CHAIN} -m addrtype --dst-type LOCAL ! --src-type LOCAL -j {LOCAL_EXTERNAL_CHAIN}");
        {
            let networks = self.pod_networks.lock().unwrap();
            for &(ip, bits) in networks.local.iter().chain(&networks.peers) {
                let ip = Ipv4Addr::from(ip);
                let _ = writeln!(out, "-A {LOCAL_EXTERNAL_CHAIN} -s {ip}/{bits} -j RETURN");
            }
        }
        // A bound port belongs to the first matching Service, even when
        // that Service has no local backends or uses Cluster policy.
        let mut claimed = BTreeSet::new();
        for (svc, endpoints) in services.entries.values() {
            let external_local = service::external_traffic_local(svc);
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                if !matches!(s(port, "/protocol"), "" | "TCP") {
                    continue;
                }
                let node_port = port_number(port, "/nodePort").filter(|port| {
                    has_node_ports(svc) && bound.get(port) == Some(&PortKind::NodePort)
                });
                let load_balancer = port_number(port, "/port").filter(|port| {
                    service::owned_load_balancer(svc, services.owner)
                        && bound.get(port) == Some(&PortKind::LoadBalancer)
                });
                for published in [node_port, load_balancer].into_iter().flatten() {
                    if !claimed.insert(published) || !external_local {
                        continue;
                    }
                    let backends: Vec<_> = backends(port, endpoints.as_ref(), Some(&self.node))
                        .into_iter()
                        .filter(Backend::is_ipv4)
                        .collect();
                    let matching = format!("-p tcp -m tcp --dport {published}");
                    // Direct DNAT bypasses the listener. Gate the jump by
                    // source and port, then select a backend for that same
                    // port once, without repeating its rules for every CIDR.
                    let chain = if Some(published) == load_balancer && let Some(ranges) = load_balancer_source_ranges(svc) {
                        for cidr in ranges.filter(|cidr| cidr.family == Family::V4) {
                            let _ = writeln!(out, "-A {LOCAL_EXTERNAL_CHAIN} -s {cidr} {matching} -j {LOCAL_LB_CHAIN}");
                        }
                        LOCAL_LB_CHAIN
                    } else {
                        LOCAL_EXTERNAL_CHAIN
                    };
                    dnat_backends(out, chain, &matching, ("external", u64::from(published)), &backends, affinity_seconds(svc));
                }
            }
        }
    }

    /// Resolve the current target at accept time so a listener can be reused
    /// when a different Service takes over the same port.
    fn port_target(&self, listen_port: u16, kind: PortKind, source: IpAddr, arrived_on: Option<IpAddr>) -> PortTarget {
        // Host-originated and pod-originated connections use cluster
        // endpoints even when external traffic is restricted to local
        // endpoints. A LAN client does not.
        let services = self.services.lock().unwrap();
        let Some((key, (svc, endpoints), port)) = services.port(listen_port, kind) else {
            return PortTarget { backends: Vec::new(), affinity: None, external_local: false };
        };
        let external_local = service::external_traffic_local(svc);
        let allowed = kind != PortKind::LoadBalancer || load_balancer_source_ranges(svc)
            .is_none_or(|mut ranges| ranges.any(|cidr| cidr.contains(source.to_canonical())));
        let local = (external_local && !self.local_traffic_source(source, arrived_on))
            .then_some(self.node.as_str());
        PortTarget {
            backends: if allowed { backends(port, endpoints.as_ref(), local) } else { Vec::new() },
            affinity: affinity_seconds(svc).map(|seconds| AffinityPolicy {
                service: key.clone(),
                uid: s(svc, "/metadata/uid").to_owned(),
                kind,
                external_local,
                timeout: Duration::from_secs(seconds),
            }),
            external_local,
        }
    }

    fn health_check(&self, listen_port: u16) -> (usize, bool, Value) {
        let healthy = self.pending_sync.lock().unwrap().is_none_or(|since| since.elapsed() < PROXY_SYNC_DEADLINE);
        let services = self.services.lock().unwrap();
        let svc = services.entries.iter().find(|(_, (svc, _))| {
            service::needs_health_check(svc) && port_number(svc, "/spec/healthCheckNodePort") == Some(listen_port)
        });
        let Some(((ns, name), (_, eps))) = svc else {
            return (0, healthy, serde_json::json!({"localEndpoints": 0, "serviceProxyHealthy": healthy}));
        };
        let count = eps.as_ref().and_then(|e| e.pointer("/subsets")).and_then(Value::as_array).into_iter().flatten()
            .flat_map(|subset| subset.get("addresses").and_then(Value::as_array).into_iter().flatten())
            .filter(|addr| s(addr, "/nodeName") == self.node)
            .filter_map(|addr| addr.get("ip").and_then(Value::as_str))
            .collect::<HashSet<_>>().len();
        (count, healthy, serde_json::json!({"service": {"namespace": ns, "name": name}, "localEndpoints": count, "serviceProxyHealthy": healthy}))
    }

    fn wanted_ports(&self, publish_lb: bool) -> BTreeMap<u16, PortKind> {
        let services = self.services.lock().unwrap();
        service::listener_ports(services.entries.values().map(|(svc, _)| svc), services.owner, publish_lb)
    }

    fn peer_node_port_rules(&self, services: &Services, cidr: &str, bound: &BTreeSet<u16>) -> String {
        let destinations = self.pod_networks.lock().unwrap().node_destinations.clone();
        let ports = services.entries.values().map(|(svc, _)| svc)
            .filter(|svc| service::external_traffic_local(svc) && has_node_ports(svc))
            .flat_map(|svc| svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten())
            .filter(|port| matches!(s(port, "/protocol"), "" | "TCP"))
            .filter_map(|port| port_number(port, "/nodePort"))
            .filter(|port| bound.contains(port))
            .collect::<BTreeSet<_>>();
        transparent::rules(cidr, &destinations, &ports)
    }
}

/// Keep the node's rules and listeners in line with the Services, forever.
pub(crate) async fn run<R: PodRuntime>(proxy: Arc<Proxy>, rt: Arc<R>) {
    let cidr = rt.bundled_pod_cidr();
    #[cfg(target_os = "linux")]
    let mut udp = conntrack::Cleanup::default();
    let mut service_sync = kernel::RuleSync::default();
    let mut peer_sync = kernel::RuleSync::default();
    let mut retry = false;
    let mut sweep = tokio::time::interval(Duration::from_secs(60));
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = proxy.changed.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(5)), if retry => {}
            _ = sweep.tick() => {
                // Idle listeners can outlive both traffic and Service updates.
                let now = Instant::now();
                for ports in [&proxy.node_ports, &proxy.host_ports] {
                    for listener in ports.lock().unwrap().values_mut() {
                        listener.picker.sweep(now);
                    }
                }
                continue;
            }
        }
        // Debounce: a rollout changes many endpoints at once.
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !proxy.services.lock().unwrap().ready() {
            retry = false;
            continue;
        }
        let dev = crate::dev::broker::installed();
        let publish = proxy.publish_lb.load(std::sync::atomic::Ordering::Relaxed);
        let listener_retry = sync_ports(&proxy, false, !dev && publish, cidr.is_some());
        if dev {
            sync_ports(&proxy, true, true, false);
        }
        let mut failures = false;
        #[cfg(target_os = "linux")]
        let udp_targets;
        let (authoritative, rules, peer_rules, claimed_node_ports) = {
            let services = proxy.services.lock().unwrap();
            if !services.ready() {
                retry = false;
                continue;
            }
            let listeners = proxy.node_ports.lock().unwrap();
            let bound = cidr.as_ref().map(|_| {
                listeners.iter().filter(|(_, listener)| !listener.task.is_finished())
                    .map(|(port, listener)| (*port, listener.kind)).collect()
            });
            #[cfg(target_os = "linux")]
            {
                // Only the bundled bridge routes these Services in our netns.
                udp_targets = if cidr.is_some() && !cfg!(test) { conntrack::targets(&services) } else { None };
            }
            let rules = proxy.service_rules(&services, bound.as_ref());
            let peer_rules = cidr.as_ref().map(|cidr| {
                let ports = listeners.iter().filter(|(_, listener)| {
                    listener.kind == PortKind::NodePort && listener.transparent && !listener.task.is_finished()
                }).map(|(port, _)| *port).collect();
                proxy.peer_node_port_rules(&services, cidr, &ports)
            });
            // Legacy syncs retain unrelated ports. Retire old paths for
            // known ports even when publication is disabled, a bind fails
            // or Cluster policy needs no new DNAT or TPROXY rule.
            let claimed_node_ports = if services.authoritative {
                BTreeSet::new()
            } else {
                service::listener_ports(services.entries.values().map(|(svc, _)| svc), services.owner, true)
                    .into_keys().collect()
            };
            (services.authoritative, rules, peer_rules, claimed_node_ports)
        };
        if let Some(update) = service_sync.update(&rules, authoritative, &claimed_node_ports) {
            let result = rt.apply_service_rules(update).await;
            service_sync.finish(rules, authoritative, &claimed_node_ports, result.is_ok());
            if let Err(e) = result {
                eprintln!("node-agent: service rules not applied: {e:#}");
                failures = true;
            }
        }
        // Retry cleanup independently. An unavailable conntrack interface
        // must not mark successfully installed rules unhealthy.
        #[cfg(target_os = "linux")]
        let udp_retry = udp.reconcile(&proxy, udp_targets.filter(|_| !failures)).await;
        #[cfg(not(target_os = "linux"))]
        let udp_retry = false;
        if let Some(rules) = peer_rules {
            if let Some(update) = peer_sync.update(&rules, authoritative, &claimed_node_ports) {
                let result = rt.apply_peer_node_port_rules(update).await;
                peer_sync.finish(rules, authoritative, &claimed_node_ports, result.is_ok());
                if let Err(e) = result {
                    eprintln!("node-agent: peer NodePort rules not applied: {e:#}");
                    failures = true;
                }
            }
        }
        let mut pending = proxy.pending_sync.lock().unwrap();
        if failures || listener_retry {
            pending.get_or_insert_with(Instant::now);
        } else {
            *pending = None;
        }
        retry = failures || listener_retry || udp_retry;
    }
}

fn sync_ports(proxy: &Arc<Proxy>, host: bool, publish_lb: bool, bundled: bool) -> bool {
    let wanted = proxy.wanted_ports(publish_lb);
    let mut retry = false;
    let mut listeners = proxy.listeners(host).lock().unwrap();
    let now = Instant::now();
    listeners.retain(|port, listener| {
        if let Some(want) = wanted.get(port).filter(|_| !listener.task.is_finished()) {
            if listener.kind != *want {
                listener.kind = *want;
                listener.picker = BackendPicker::default();
            } else {
                listener.picker.sweep(now);
            }
            true
        } else {
            listener.task.abort();
            false
        }
    });
    for (port, kind) in wanted {
        let std::collections::hash_map::Entry::Vacant(slot) = listeners.entry(port) else { continue };
        let proxy = proxy.clone();
        let (task, transparent) = if host {
            (tokio::spawn(async move {
                let bound = tokio::task::spawn_blocking(move || crate::dev::broker::bind_host_port(port)).await;
                if let Some(listener) = bound.ok().flatten().and_then(|l| TcpListener::from_std(l).ok()) {
                    serve_port(proxy, listener, port, true, false).await;
                }
            }), false)
        } else {
            match bind_node_port(port, bundled) {
                Ok((listener, transparent)) => (tokio::spawn(serve_port(proxy, listener, port, false, bundled)), transparent),
                Err(error) => {
                    eprintln!("node-agent: {kind:?} port {port} unavailable: {error}");
                    retry |= kind == PortKind::NodePort;
                    continue;
                }
            }
        };
        slot.insert(PortListener { kind, task, transparent, picker: BackendPicker::default() });
    }
    retry
}

fn bind_node_port(port: u16, transparent: bool) -> std::io::Result<(TcpListener, bool)> {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    #[cfg(target_os = "linux")]
    let transparent = transparent && transparent::enable(&socket);
    #[cfg(not(target_os = "linux"))]
    let transparent = { let _ = transparent; false };
    socket.bind(&std::net::SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    socket.listen(1024)?;
    Ok((TcpListener::from_std(socket.into())?, transparent))
}

impl Proxy {
    fn listeners(&self, host: bool) -> &Listeners {
        if host { &self.host_ports } else { &self.node_ports }
    }
}

async fn serve_health_check(proxy: Arc<Proxy>, stream: TcpStream, port: u16) {
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Response, StatusCode, header};
    use hyper_util::rt::TokioIo;

    let responder = service_fn(move |_| {
        let (count, healthy, body) = proxy.health_check(port);
        let status = if count > 0 && healthy { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
        let response = Response::builder().status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header("X-Load-Balancing-Endpoint-Weight", count.to_string())
            .body(Full::new(Bytes::from(body.to_string()))).unwrap();
        std::future::ready(Ok::<_, std::convert::Infallible>(response))
    });
    let mut http = http1::Builder::new();
    http.keep_alive(false);
    let _ = tokio::time::timeout(Duration::from_secs(5), http.serve_connection(TokioIo::new(stream), responder)).await;
}

async fn connect_from(source: Ipv4Addr, destination: SocketAddrV4) -> std::io::Result<TcpStream> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind(SocketAddrV4::new(source, 0).into())?;
    socket.connect(destination.into()).await
}

async fn serve_port(proxy: Arc<Proxy>, listener: TcpListener, port: u16, host: bool, bundled: bool) {
    loop {
        let Ok((mut client, peer)) = listener.accept().await else { continue };
        let arrived_on = client.local_addr().ok().map(|addr| addr.ip());
        let kind = proxy.listeners(host).lock().unwrap().get(&port).map(|listener| listener.kind);
        let Some(kind) = kind else { continue };
        if kind == PortKind::HealthCheck {
            tokio::spawn(serve_health_check(proxy.clone(), client, port));
            continue;
        }
        let target = proxy.port_target(port, kind, peer.ip(), arrived_on);
        let external_local = target.external_local;
        let backend = proxy.listeners(host).lock().unwrap().get_mut(&port)
            .filter(|listener| listener.kind == kind)
            .and_then(|listener| listener.picker.pick(target, peer.ip(), Instant::now()));
        let Some(b) = backend else { continue };
        // A bundled route may time out while NetworkPolicy denies ingress.
        // Retry it on the next connection, even after a cached Docker miss.
        let direct = bundled || proxy.direct.load(std::sync::atomic::Ordering::Relaxed);
        let source_bound = if bundled && !host && kind == PortKind::NodePort && external_local {
            b.ip.parse::<Ipv4Addr>().ok().and_then(|ip| {
                proxy.endpoint_source(peer.ip(), &b, ip).map(|source| (source, SocketAddrV4::new(ip, b.port)))
            })
        } else {
            None
        };
        let in_pod = proxy.in_pod.get().cloned();
        tokio::spawn(async move {
            let _ = client.set_nodelay(true);
            if let Some((source, destination)) = source_bound {
                if let Ok(Ok(mut upstream)) = tokio::time::timeout(Duration::from_secs(10), connect_from(source, destination)).await {
                    let _ = upstream.set_nodelay(true);
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
                return;
            }
            let connect = async {
                if !direct && super::probe::is_unroutable(&b.ip) {
                    return Err(());
                }
                let timeout = Duration::from_secs(if direct { 10 } else { 1 });
                match tokio::time::timeout(timeout, TcpStream::connect((b.ip.as_str(), b.port))).await {
                    Ok(result) => Ok(result),
                    Err(_) => {
                        if !direct {
                            super::probe::mark_unroutable(&b.ip);
                        }
                        Err(())
                    }
                }
            };
            match connect.await {
                Ok(Ok(mut upstream)) => {
                    let _ = upstream.set_nodelay(true);
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
                _ => {
                    let Some(dial) = in_pod else { return };
                    if let Some(session) = dial(b.ip.clone(), b.port).await {
                        relay_exec(client, session).await;
                    }
                }
            }
        });
    }
}

/// Copy bytes between a client connection and an exec session's stdio.
async fn relay_exec(client: TcpStream, session: ExecSession) {
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut read, mut write) = client.into_split();
    let mut input = session.input;
    let upload = async move {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n) = read.read(&mut buf).await {
            if n == 0 || input.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        let _ = input.shutdown().await;
    };
    let mut output = session.output;
    let download = async move {
        while let Some(Ok((channel, bytes))) = output.next().await {
            if channel != 2 && write.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = write.shutdown().await;
    };
    // The session ends when the pod side closes; the client may stop
    // sending long before that.
    let upload = tokio::spawn(upload);
    download.await;
    upload.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::podcert_e2e::{FakeIptables, FakeRuntime};
    use serde_json::json;

    #[test]
    fn bundled_chains_block_external_takeover() {
        let stale = bundled_service_chain("nat", "-N LITEK8S-SERVICES\n-A LITEK8S-SERVICES -j RETURN\n").unwrap_err();
        assert!(super::super::is_external_takeover(&stale));
        assert!(stale.to_string().contains("LITEK8S-SERVICES"));
        let hairpin = bundled_service_chain("filter", "-N LITEK8S-SERVICE-SNAT\n").unwrap_err();
        assert!(super::super::is_external_takeover(&hairpin));
        assert!(bundled_service_chain("nat", "-N LITEK8S-LOCAL-LB\n").is_err());
        assert!(bundled_service_chain("nat", "-N LITEK8S-SERVICES-EXTRA\n-N KUBE-SERVICES\n").is_ok());
    }

    #[test]
    fn a_snapshot_replaces_the_service_list_atomically() {
        let cache = ServiceCache::default();
        cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.1.2"}})));
        cache.update("app".into(), "db".into(), Some(json!({"spec": {"clusterIP": "10.43.1.3"}})));
        cache.hold_for_snapshot();
        assert!(cache.snapshot_pending());
        assert_eq!(cache.namespace_services("app").len(), 2, "the previous complete list stays readable");
        cache.replace(vec![
            ("app".into(), "web".into(), json!({"spec": {"clusterIP": "10.43.2.2"}})),
            ("app".into(), "db".into(), json!({"spec": {"clusterIP": "10.43.2.3"}})),
        ]);
        assert!(cache.ready());
        let ips: Vec<_> = cache.namespace_services("app").iter().map(|svc| s(svc, "/spec/clusterIP").to_string()).collect();
        assert_eq!(ips, vec!["10.43.2.3".to_string(), "10.43.2.2".to_string()]);
    }

    fn link(name: &str, ip: &str) -> super::super::protocol::ServiceLink {
        super::super::protocol::ServiceLink {
            namespace: "app".into(),
            name: name.into(),
            service: json!({"metadata": {"name": name, "namespace": "app"}, "spec": {"clusterIP": ip}}),
        }
    }

    #[test]
    fn snapshot_batches_keep_the_published_list_until_the_last_one() {
        let cache = ServiceCache::default();
        cache.update("app".into(), "db".into(), Some(json!({"spec": {"clusterIP": "10.43.1.3"}})));
        cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.1.2"}})));
        let (generation, services) = cache.environment("app").unwrap();
        assert_eq!(services.len(), 2);
        cache.hold_for_snapshot();
        assert!(cache.environment("app").is_none());
        assert_ne!(cache.generation(), generation);
        assert_eq!(cache.namespace_services("app").len(), 2);
        assert!(!cache.push_snapshot(vec![link("web", "10.43.2.2")], true));
        assert!(cache.environment("app").is_none(), "a partial batch is not the container environment");
        assert!(cache.namespace_services("app").iter().any(|svc| s(svc, "/spec/clusterIP") == "10.43.1.2"));
        // A snapshot supersedes a ServiceUpdate received before its last batch.
        assert!(!cache.update(
            "app".into(),
            "db".into(),
            Some(json!({"spec": {"clusterIP": "10.43.9.9"}})),
        ));
        assert!(cache.push_snapshot(vec![link("db", "10.43.2.3"), link("cache", "10.43.2.4")], false));
        assert!(cache.ready());
        let ips: Vec<_> = cache.namespace_services("app").iter().map(|svc| s(svc, "/spec/clusterIP").to_string()).collect();
        assert_eq!(ips, vec!["10.43.2.4".to_string(), "10.43.2.3".to_string(), "10.43.2.2".to_string()]);
        assert!(cache.environment("app").is_some());
    }

    #[test]
    fn legacy_updates_stay_staged_until_sync_done() {
        let cache = ServiceCache::default();
        cache.update("app".into(), "db".into(), Some(json!({"spec": {"clusterIP": "10.43.1.3"}})));
        cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.1.2"}})));
        cache.hold_for_legacy();
        assert!(!cache.ready());
        assert!(cache.environment("app").is_none());
        assert_eq!(cache.namespace_services("app").len(), 2);
        assert!(!cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.2.2"}}))));
        assert!(!cache.update("app".into(), "db".into(), None));
        assert!(cache.namespace_services("app").iter().any(|svc| s(svc, "/spec/clusterIP") == "10.43.1.3"));
        assert!(cache.finish_legacy());
        assert!(cache.ready());
        assert!(!cache.finish_legacy());
        let ips: Vec<_> = cache.namespace_services("app").iter().map(|svc| s(svc, "/spec/clusterIP").to_string()).collect();
        assert_eq!(ips, vec!["10.43.2.2".to_string()]);
        let (generation, _) = cache.environment("app").unwrap();
        cache.hold_for_snapshot();
        assert!(!cache.finish_legacy(), "SyncDone does not publish a snapshot that is still open");
        assert!(cache.environment("app").is_none());
        assert_ne!(cache.generation(), generation);
    }

    #[test]
    fn client_ip_affinity_expires_idle_peers_and_resets_on_service_changes() {
        let proxy = Proxy::default();
        let mut picker = BackendPicker::default();
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "10.42.0.2"}, {"ip": "10.42.0.3"}], "ports": [{"port": 8080}]
        }]});
        let update = |uid: &str, seconds: u64| {
            let service = json!({"metadata": {"uid": uid}, "spec": {
                "type": "NodePort", "ports": [{"port": 80, "nodePort": 30080}],
                "sessionAffinity": "ClientIP", "sessionAffinityConfig": {"clientIP": {"timeoutSeconds": seconds}}
            }});
            proxy.update("ns".into(), "web".into(), Some(service), Some(endpoints.clone()));
        };
        let a = [192, 0, 2, 1].into();
        let b = [192, 0, 2, 2].into();
        let target = || proxy.port_target(30080, PortKind::NodePort, a, None);
        let now = Instant::now();
        update("first", 10);
        let first = picker.pick(target(), a, now).unwrap();
        let second = picker.pick(target(), b, now).unwrap();
        assert_ne!(first, second);
        assert_eq!(picker.pick(target(), b, now + Duration::from_secs(9)), Some(second.clone()));
        let later = now + Duration::from_secs(10);
        assert_eq!(picker.pick(target(), b, later), Some(second));
        assert!(!picker.sticky.contains_key(&a));
        update("replacement", 10);
        assert_eq!(picker.pick(target(), b, later), Some(first.clone()));
        picker.pick(target(), a, later).unwrap();
        update("replacement", 30);
        assert_eq!(picker.pick(target(), a, later), Some(first));
        assert!(!picker.sticky.contains_key(&b));
        proxy.update("ns".into(), "web".into(), None, None);
        assert_eq!(picker.pick(target(), a, later), None);
        assert!(picker.sticky.is_empty());
    }

    #[tokio::test]
    async fn backend_refresh_reclaims_idle_affinity_without_new_connections() {
        let proxy = Arc::new(Proxy::default());
        let update = |ip| {
            proxy.update("ns".into(), "web".into(), Some(json!({"spec": {
                "type": "NodePort", "ports": [{"port": 80, "nodePort": 30080}],
                "sessionAffinity": "ClientIP", "sessionAffinityConfig": {"clientIP": {"timeoutSeconds": 60}}
            }})), Some(json!({"subsets": [{
                "addresses": [{"ip": "10.42.0.2"}, {"ip": ip}], "ports": [{"port": 8080}]
            }]})));
        };
        update("10.42.0.3");
        let mut picker = BackendPicker::default();
        let active = IpAddr::from([192, 0, 2, 1]);
        let now = Instant::now();
        let target = proxy.port_target(30080, PortKind::NodePort, active, None);
        let backend = picker.pick(target, active, now).unwrap();
        for peer in 1..=2048 {
            picker.sticky.insert(Ipv4Addr::from(peer).into(), (backend.clone(), now - Duration::from_secs(61)));
        }
        let capacity = picker.sticky.capacity();
        proxy.node_ports.lock().unwrap().insert(30080, PortListener {
            kind: PortKind::NodePort, task: tokio::spawn(std::future::pending()), transparent: false, picker,
        });
        update("10.42.0.4");
        assert!(!sync_ports(&proxy, false, false, false));
        let listener = proxy.node_ports.lock().unwrap().remove(&30080).unwrap();
        listener.task.abort();
        assert_eq!(listener.picker.sticky.len(), 1);
        assert_eq!(listener.picker.sticky[&active], (backend, now));
        assert!(listener.picker.sticky.capacity() < capacity / 4);
    }

    #[test]
    fn tcp_listener_selects_tcp_when_protocols_share_a_node_port() {
        let proxy = Proxy::default();
        let service = json!({"spec": {"type": "NodePort", "ports": [
            {"name": "dns-udp", "port": 53, "protocol": "UDP", "nodePort": 30053},
            {"name": "dns-tcp", "port": 53, "protocol": "TCP", "nodePort": 30053}
        ]}});
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "10.42.0.7"}],
            "ports": [{"name": "dns-udp", "port": 5353}, {"name": "dns-tcp", "port": 8053}]
        }]});
        proxy.update("ns".into(), "dns".into(), Some(service), Some(endpoints));
        assert_eq!(proxy.port_target(30053, PortKind::NodePort, [192, 0, 2, 1].into(), None).backends[0].port, 8053);
    }

    #[test]
    fn pods_reach_the_api_server_on_the_service_port_at_its_own_address() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.1", "ports": [{"name": "https", "port": 443, "protocol": "TCP"}]}});
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.1"}], "ports": [{"name": "https", "port": 6443}]}]});
        proxy.update("default".into(), "kubernetes".into(), Some(svc.clone()), Some(eps));
        let rules = proxy.rules(None);
        assert!(rules.contains("-A LITEK8S-SERVICES -d 10.42.0.1/32 -p tcp -m tcp --dport 443 -j DNAT --to-destination 10.42.0.1:6443\n"), "{rules}");
        assert!(rules.contains("-d 10.43.0.1/32 -p tcp -m tcp --dport 443 -j DNAT --to-destination 10.42.0.1:6443"));
        // Listening on 443 itself: nothing to redirect.
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.1"}], "ports": [{"name": "https", "port": 443}]}]});
        proxy.update("default".into(), "kubernetes".into(), Some(svc.clone()), Some(eps.clone()));
        assert!(!proxy.rules(None).contains("-d 10.42.0.1/32"));
        // Only the API server's Service gets this.
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.9"}], "ports": [{"name": "https", "port": 6443}]}]});
        proxy.update("ns".into(), "kubernetes".into(), Some(svc), Some(eps));
        assert!(!proxy.rules(None).contains("-d 10.42.0.9/32"));
    }

    fn test_peer(name: &str, pod_cidr: &str, node_ips: &[Ipv4Addr], via: Option<&str>) -> NodePeer {
        NodePeer {
            name: name.into(),
            public_key: String::new(),
            preshared_key: None,
            endpoint: String::new(),
            pod_cidr: pod_cidr.into(),
            node_ips: node_ips.to_vec(),
            host_source: None,
            host_source_session: None,
            confirmed_host_source: None,
            endpoints: Vec::new(),
            via: via.map(str::to_string),
            prefix_only: false,
            server: false,
        }
    }

    #[test]
    fn endpoint_addresses_and_ports_are_parsed_before_they_become_rules() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.21", "ports": [{"port": 80, "protocol": "TCP"}]}});
        let eps = json!({"subsets": [
            {"addresses": [{"ip": "10.42.0.5"}, {"ip": "10.42.0.6:1\n-A INPUT -j ACCEPT"}, {"ip": "fd00::5"}], "ports": [{"port": 8080}]},
            {"addresses": [{"ip": "10.42.0.7"}], "ports": [{"port": 70000}]},
        ]});
        proxy.update("ns".into(), "web".into(), Some(svc), Some(eps));
        let rules = proxy.rules(None);
        assert!(rules.contains("-j DNAT --to-destination 10.42.0.5:8080\n"), "{rules}");
        assert!(!rules.contains("INPUT") && !rules.contains("fd00") && !rules.contains("10.42.0.7"), "{rules}");
        let bad = json!({"spec": {"clusterIP": "10.43.0.22/32 -j ACCEPT\n-A X", "ports": [{"port": 80}]}});
        proxy.update("ns".into(), "bad".into(), Some(bad), None);
        assert!(!proxy.rules(None).contains("10.43.0.22"));
    }

    #[test]
    fn spreads_cluster_ips_over_ready_endpoints() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.20", "type": "NodePort", "ports": [{"name": "http", "port": 80, "protocol": "TCP", "nodePort": 30080}]}});
        let eps = json!({"subsets": [{"addresses": [{"ip": "192.168.1.2"}, {"ip": "192.168.1.3"}], "ports": [{"name": "http", "port": 8080}]}]});
        proxy.update("ns".into(), "web".into(), Some(svc), Some(eps));
        let rules = proxy.rules(None);
        assert!(rules.contains("-d 10.43.0.20/32 -p tcp -m tcp --dport 80 -m statistic --mode random --probability 0.50000 -j DNAT --to-destination 192.168.1.2:8080"));
        assert!(rules.contains("-j DNAT --to-destination 192.168.1.3:8080\n"));
        assert!(rules.ends_with("COMMIT\n"));
        assert!(!rules.contains("REJECT"), "{rules}");
        assert_eq!(proxy.wanted_ports(true), BTreeMap::from([(30080, PortKind::NodePort)]));
        assert_eq!(proxy.port_target(30080, PortKind::NodePort, [192, 0, 2, 1].into(), None).backends.len(), 2);
        proxy.update("ns".into(), "web".into(), None, None);
        assert!(!proxy.rules(None).contains("DNAT"));
    }

    #[test]
    fn internal_traffic_policy_local_limits_cluster_ip_but_not_node_port() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let svc = json!({"spec": {
            "clusterIP": "10.43.0.20", "type": "NodePort", "internalTrafficPolicy": "Local", "sessionAffinity": "ClientIP",
            "ports": [{"name": "http", "port": 80, "nodePort": 30080}]
        }});
        let eps = json!({"subsets": [{"addresses": [
            {"ip": "10.42.1.8", "nodeName": "local"},
            {"ip": "10.42.2.8", "nodeName": "remote"},
            {"ip": "10.42.3.8"}
        ], "ports": [{"name": "http", "port": 8080}]}]});
        proxy.update("ns".into(), "web".into(), Some(svc), Some(eps));
        let rules = proxy.rules(None);
        assert!(rules.contains("-j DNAT --to-destination 10.42.1.8:8080"), "{rules}");
        assert!(!rules.contains("10.42.2.8") && !rules.contains("10.42.3.8"), "{rules}");
        assert_eq!(proxy.port_target(30080, PortKind::NodePort, [192, 0, 2, 1].into(), None).backends.len(), 3);
    }

    #[test]
    fn internal_traffic_policy_local_drops_only_ports_with_remote_backends() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let mut svc = json!({"spec": {"clusterIP": "10.43.0.20", "internalTrafficPolicy": "Local", "ports": [
            {"name": "dns", "port": 53, "protocol": "UDP"}, {"name": "http", "port": 80}
        ]}});
        let mut eps = json!({"subsets": [{"addresses": [{"ip": "10.42.1.8", "nodeName": "local"}],
            "ports": [{"name": "dns", "port": 5353, "protocol": "UDP"}]}]});
        proxy.update("ns".into(), "dns".into(), Some(svc.clone()), Some(eps.clone()));
        assert!(proxy.rules(None).contains("-j DNAT --to-destination 10.42.1.8:5353"));

        eps["subsets"][0]["addresses"][0] = json!({"ip": "10.42.2.8", "nodeName": "remote"});
        proxy.update("ns".into(), "dns".into(), Some(svc.clone()), Some(eps.clone()));
        let rules = proxy.rules(None);
        assert!(rules.contains("-p udp -m udp --dport 53 -j DROP"), "{rules}");
        assert!(rules.contains("-p tcp -m tcp --dport 80 -j REJECT"), "{rules}");
        assert!(!rules.contains("DNAT"), "{rules}");

        svc["spec"]["internalTrafficPolicy"] = json!("Cluster");
        proxy.update("ns".into(), "dns".into(), Some(svc), Some(eps));
        let rules = proxy.rules(None);
        assert!(rules.contains("-j DNAT --to-destination 10.42.2.8:5353"), "{rules}");
        assert!(!rules.contains("DROP"), "{rules}");
    }

    #[test]
    fn terminating_endpoints_require_serving_and_stay_within_traffic_policy() {
        let api = crate::kube::ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let update = |policy: &str, slices: &[Value]| {
            let svc = json!({"spec": {"type": "LoadBalancer", "clusterIP": "10.43.0.20",
                "internalTrafficPolicy": policy, "externalTrafficPolicy": "Local", "healthCheckNodePort": 32001,
                "ports": [{"name": "http", "port": 80, "nodePort": 32000}]}});
            let eps = super::super::hub::bundled_endpoints(&api, "ns", "web", slices.iter());
            proxy.update("ns".into(), "web".into(), Some(svc), eps);
            proxy.rules(None)
        };
        let mut draining = json!({"addressType": "IPv4", "ports": [{"name": "http", "port": 8080}], "endpoints": [
            {"addresses": ["10.42.1.1"], "nodeName": "local", "conditions": {"ready": false, "serving": true, "terminating": true}},
            {"addresses": ["10.42.1.2"], "nodeName": "local", "conditions": {"ready": false, "serving": false, "terminating": true}},
            {"addresses": ["10.42.1.4"], "nodeName": "local", "conditions": {"ready": false, "serving": true}}
        ]});
        for policy in ["Cluster", "Local"] {
            let rules = update(policy, std::slice::from_ref(&draining));
            assert!(rules.contains("-j DNAT --to-destination 10.42.1.1:8080"), "{rules}");
            assert_eq!(rules.matches("DNAT").count(), 1, "{rules}");
        }
        // Serving during shutdown does not make the node healthy again.
        assert_eq!(proxy.health_check(32001).0, 0);
        let external = proxy.port_target(32000, PortKind::NodePort, [192, 0, 2, 1].into(), None);
        assert_eq!(external.backends.len(), 1);
        assert_eq!(external.backends[0].ip, "10.42.1.1");

        let ready = json!({"addressType": "IPv4", "ports": [{"name": "http", "port": 8081}], "endpoints": [
            {"addresses": ["10.42.2.1"], "nodeName": "remote", "conditions": {"ready": true}}
        ]});
        let rules = update("Cluster", &[draining.clone(), ready.clone()]);
        assert!(rules.contains("10.42.2.1:8081") && !rules.contains("10.42.1.1"), "{rules}");
        let rules = update("Local", &[draining.clone(), ready]);
        assert!(rules.contains("10.42.1.1:8080") && !rules.contains("10.42.2.1"), "{rules}");

        // kube-proxy defaults an omitted serving condition to true.
        draining["endpoints"][0]["conditions"].as_object_mut().unwrap().remove("serving");
        assert!(update("Local", std::slice::from_ref(&draining)).contains("10.42.1.1:8080"));
        draining["endpoints"][0]["nodeName"] = json!("remote");
        let rules = update("Local", std::slice::from_ref(&draining));
        assert!(rules.contains("-j DROP") && !rules.contains("DNAT"), "{rules}");
        draining["endpoints"][0]["conditions"]["serving"] = json!(false);
        let rules = update("Cluster", &[draining]);
        assert!(rules.contains("-j REJECT") && !rules.contains("DNAT"), "{rules}");
    }

    #[test]
    fn distinct_subsets_only_route_their_matching_ports() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.20", "ports": [
            {"name": "a", "port": 80}, {"name": "b", "port": 81}
        ]}});
        let endpoints = json!({"subsets": [
            {"addresses": [{"ip": "10.42.1.2"}], "ports": [{"name": "a", "port": 8090}]},
            {"addresses": [{"ip": "10.42.2.2"}], "ports": [{"name": "b", "port": 8090}]},
            {"addresses": [{"ip": "10.42.3.2"}], "ports": [{"name": "a", "port": 8090, "protocol": "UDP"}]},
            {"addresses": [{"ip": "10.42.1.2"}], "ports": [{"name": "a", "port": 8090}]},
        ]});
        proxy.update("ns".into(), "web".into(), Some(svc), Some(endpoints));
        let rules = proxy.rules(None);
        let routes: Vec<_> = rules.lines().filter(|line| line.contains("--to-destination")).collect();
        assert_eq!(routes, [
            "-A LITEK8S-SERVICES -d 10.43.0.20/32 -p tcp -m tcp --dport 80 -j DNAT --to-destination 10.42.1.2:8090",
            "-A LITEK8S-SERVICES -d 10.43.0.20/32 -p tcp -m tcp --dport 81 -j DNAT --to-destination 10.42.2.2:8090",
        ]);
    }

    #[test]
    fn service_proxy_name_transfers_and_restores_bundled_routes() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let mut svc = json!({"spec": {
            "type": "NodePort", "clusterIP": "10.43.1.1", "ports": [{"port": 80, "nodePort": 30080}]
        }});
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "10.42.1.8", "nodeName": "local"}], "ports": [{"port": 8080}]
        }]});
        let assert_routes = |svc: &Value, enabled: bool| {
            proxy.update("ns".into(), "web".into(), Some(svc.clone()), Some(endpoints.clone()));
            assert_eq!(proxy.rules(None).contains("10.43.1.1"), enabled);
            assert_eq!(service::listener_ports([svc], LoadBalancerOwner::Bundled, true).contains_key(&30080), enabled);
            assert_eq!(proxy.port_target(30080, PortKind::NodePort, [192, 0, 2, 99].into(), None).backends.len(), usize::from(enabled));
        };
        assert_routes(&svc, true);
        svc["metadata"]["labels"]["service.kubernetes.io/service-proxy-name"] = json!("foo-bar");
        assert_routes(&svc, false);
        svc["metadata"]["labels"]["service.kubernetes.io/service-proxy-name"] = json!("");
        assert_routes(&svc, false);
        svc["metadata"]["labels"] = json!({});
        assert_routes(&svc, true);
    }

    #[test]
    fn load_balancer_source_ranges_follow_updates_even_for_sticky_clients() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        proxy.recognize_pod_networks(["10.42.0.0/16"]);
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "10.42.1.8", "nodeName": "local"}], "ports": [{"port": 8080}]
        }]});
        let update = |ranges: Value| {
            proxy.update("ns".into(), "web".into(), Some(json!({"spec": {
                "type": "LoadBalancer", "sessionAffinity": "ClientIP", "loadBalancerSourceRanges": ranges,
                "ports": [{"port": 80, "nodePort": 30080}]
            }})), Some(endpoints.clone()));
        };
        let mut picker = BackendPicker::default();
        let mut connects = |source: &str| {
            let source = source.parse().unwrap();
            let target = proxy.port_target(80, PortKind::LoadBalancer, source, None);
            picker.pick(target, source, Instant::now()).is_some()
        };
        update(Value::Null);
        assert!(connects("192.0.2.99"));
        update(json!(["10.42.1.4/32", " 192.0.2.16/28 "]));
        assert!(!connects("192.0.2.99"));
        assert!(connects("10.42.1.4") && connects("::ffff:192.0.2.20"));
        assert!(!connects("10.42.2.4") && !connects("192.0.2.10"));
        assert_eq!(proxy.port_target(30080, PortKind::NodePort, [192, 0, 2, 99].into(), None).backends.len(), 1);
        update(json!(["0.0.0.0/1", "128.0.0.0/1"]));
        assert!(connects("10.42.2.4") && connects("192.0.2.99"));
        update(json!(["255.0.0.0/32"]));
        assert!(!connects("10.42.1.4") && !connects("192.0.2.99"));
        update(json!(["bad-cidr"]));
        assert!(!connects("192.0.2.99"));
        update(json!([]));
        assert!(connects("192.0.2.99"));
    }

    #[test]
    fn local_source_ranges_do_not_multiply_affinity_rules_by_client_count() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let ranges: Vec<_> = (1..=64).map(|i| format!("192.0.2.{i}/32")).collect();
        let addresses: Vec<_> = (1..=10).map(|i| json!({"ip": format!("10.42.1.{i}"), "nodeName": "local"})).collect();
        let svc = json!({"spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Local", "sessionAffinity": "ClientIP",
            "loadBalancerSourceRanges": ranges, "ports": [{"port": 80}]
        }});
        let endpoints = json!({"subsets": [{"addresses": addresses, "ports": [{"port": 8080}]}]});
        proxy.update("ns".into(), "web".into(), Some(svc), Some(endpoints));
        let rules = proxy.rules(Some(&BTreeMap::from([(80, PortKind::LoadBalancer)])));
        assert_eq!(rules.matches("-j DNAT").count(), 2 * addresses.len());
        assert_eq!(rules.matches("-s 192.0.2.").count(), ranges.len());
    }

    #[test]
    fn load_balancer_source_ranges_cover_local_dnat_and_relay() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let bound = BTreeMap::from([(80, PortKind::LoadBalancer), (30080, PortKind::NodePort)]);
        let svc = json!({"spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Local", "sessionAffinity": "ClientIP",
            "loadBalancerSourceRanges": [" 192.0.2.17/28 ", "2001:db8::/32", "bad-cidr"],
            "clusterIP": "10.43.0.4", "ports": [{"port": 80, "nodePort": 30080}]
        }});
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "10.42.1.8", "nodeName": "local"}], "ports": [{"port": 8080}]
        }]});
        proxy.update("ns".into(), "web".into(), Some(svc), Some(endpoints));
        let rules = proxy.rules(Some(&bound));
        let lb: Vec<_> = rules.lines().filter(|line| line.starts_with("-A LITEK8S-LOCAL-EXTERNAL ")
            && line.contains("--dport 80 ")).collect();
        assert_eq!(lb, ["-A LITEK8S-LOCAL-EXTERNAL -s 192.0.2.16/28 -p tcp -m tcp --dport 80 -j LITEK8S-LOCAL-LB"]);
        assert_eq!(rules.matches("-A LITEK8S-LOCAL-LB -p tcp -m tcp --dport 80 -m recent").count(), 2);
        assert!(!rules.contains("2001:db8") && !rules.contains("bad-cidr"));
        assert!(rules.contains("-A LITEK8S-LOCAL-EXTERNAL -p tcp -m tcp --dport 30080 -m recent"));
        assert!(rules.contains("-A LITEK8S-SERVICES -d 10.43.0.4/32 -p tcp -m tcp --dport 80 -m recent"));
        assert!(proxy.port_target(80, PortKind::LoadBalancer, [192, 0, 2, 99].into(), None).backends.is_empty());
        assert_eq!(proxy.port_target(80, PortKind::LoadBalancer, [192, 0, 2, 17].into(), None).backends.len(), 1);
    }

    #[test]
    fn local_external_nat_uses_bound_ports_and_ready_local_backends() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        proxy.recognize_pod_networks(["10.42.0.0/16"]);
        proxy.replace_peers(&[test_peer("remote", "198.18.0.0/24", &[], None)], &[], None);
        let svc = json!({"spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local", "clusterIP": "10.43.0.4", "ports": [
            {"name": "web", "port": 80, "nodePort": 30080}, {"name": "unbound", "port": 81, "nodePort": 30081}
        ]}});
        let endpoints = json!({"subsets": [{"addresses": [
            {"ip": "10.42.1.8", "nodeName": "local"},
            {"ip": "10.42.2.8", "nodeName": "remote"}
        ], "ports": [{"name": "web", "port": 8080}, {"name": "unbound", "port": 8081}]}]});
        proxy.update("default".into(), "web".into(), Some(svc), Some(endpoints));
        let bound = BTreeMap::from([(80, PortKind::LoadBalancer), (30080, PortKind::NodePort), (30090, PortKind::HealthCheck)]);
        let rules = proxy.rules(Some(&bound));
        assert!(rules.contains("--dst-type LOCAL ! --src-type LOCAL -j LITEK8S-LOCAL-EXTERNAL"));
        assert!(rules.contains("-A LITEK8S-LOCAL-EXTERNAL -s 10.42.0.0/16 -j RETURN"));
        assert!(rules.contains("-A LITEK8S-LOCAL-EXTERNAL -s 198.18.0.0/24 -j RETURN"));
        for port in [80, 30080] {
            assert!(rules.contains(&format!("-A LITEK8S-LOCAL-EXTERNAL -p tcp -m tcp --dport {port} -j DNAT --to-destination 10.42.1.8:8080")));
        }
        for line in rules.lines().filter(|line| line.starts_with("-A LITEK8S-LOCAL-EXTERNAL")) {
            assert!(!line.contains("10.42.2.8") && !line.contains("--dport 30081") && !line.contains("--dport 30090"));
        }
        let cleared = proxy.rules(None);
        assert!(cleared.contains(&format!(":{LOCAL_EXTERNAL_CHAIN} - [0:0]\n")));
        assert!(!cleared.contains(&format!("-j {LOCAL_EXTERNAL_CHAIN}")));
        assert!(!cleared.contains(&format!("-A {LOCAL_EXTERNAL_CHAIN}")));

        proxy.welcome(Some(LoadBalancerOwner::External));
        assert_eq!(proxy.rules(Some(&bound)), rules);
        let (svc, endpoints) = proxy.services.lock().unwrap().entries[&("default".into(), "web".into())].clone();
        proxy.update("default".into(), "web".into(), Some(svc), endpoints);
        proxy.sync_done();
        let handoff = proxy.rules(Some(&bound));
        assert!(!handoff.lines().any(|line| line.starts_with("-A LITEK8S-LOCAL-EXTERNAL -p tcp -m tcp --dport 80 ")));
        assert!(handoff.contains("-A LITEK8S-LOCAL-EXTERNAL -p tcp -m tcp --dport 30080 -j DNAT --to-destination 10.42.1.8:8080"));
        proxy.begin_sync();
        proxy.sync_done();
        assert!(!proxy.rules(Some(&bound)).contains(" -j DNAT "));
    }

    #[test]
    fn local_external_nat_agrees_with_the_listener_when_services_share_a_port() {
        let proxy = Proxy::new("local".into(), "192.0.2.10", None);
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "10.42.1.8", "nodeName": "local"}],
            "ports": [{"port": 8080}]
        }]});
        proxy.update("ns".into(), "a".into(), Some(json!({"spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Cluster", "ports": [{"port": 80}]
        }})), None);
        proxy.update("ns".into(), "b".into(), Some(json!({"spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Local", "ports": [{"port": 80}]
        }})), Some(endpoints));
        let bound = BTreeMap::from([(80, PortKind::LoadBalancer)]);
        assert!(!proxy.rules(Some(&bound)).contains(" -j DNAT "));
        proxy.update("ns".into(), "a".into(), None, None);
        assert!(proxy.rules(Some(&bound)).contains("--dport 80 -j DNAT --to-destination 10.42.1.8:8080"));
    }

    async fn wait_for_rules(kernel: &Mutex<FakeIptables>, count: usize) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while kernel.lock().unwrap().applications < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
    }

    const RETAINED_NAT: &str = "-A LITEK8S-SERVICES -d 10.43.0.99/32 -p tcp -m tcp --dport 80 -j DNAT --to-destination 10.42.1.9:8080";
    const RETAINED_FILTER: &str = "-A LITEK8S-SERVICES -d 10.43.0.98/32 -p udp -m udp --dport 53 -j REJECT";
    const RETAINED_PEER: &str = "-A LITEK8S-PEER-NODEPORTS -i litek8s0 -s 10.42.1.0/24 -d 192.0.2.11/32 -p tcp -m tcp --dport 32099 -j TPROXY --tproxy-mark 0x40000000/0x40000000 --on-port 32099";
    const LEGACY_PORT: u16 = 32020;

    fn assert_retained_kernel_rules(rt: &FakeRuntime) {
        let kernel = rt.service_rules.lock().unwrap();
        assert!(kernel.save().contains(RETAINED_NAT), "{}", kernel.save());
        assert!(kernel.save().contains(RETAINED_FILTER), "{}", kernel.save());
        let kernel = rt.peer_rules.lock().unwrap();
        assert!(kernel.save().contains(RETAINED_PEER), "{}", kernel.save());
    }

    fn test_cluster_ip(proxy: &Proxy, name: &str, ip: &str) {
        proxy.update("ns".into(), name.into(), Some(json!({"spec": {"clusterIP": ip, "ports": [{"port": 80}]}})), None);
    }

    #[tokio::test]
    async fn cold_legacy_service_sync_keeps_unrelated_kernel_rules_until_a_complete_snapshot() {
        for (owner, ip) in [(None, "10.43.0.20"), (Some(LoadBalancerOwner::Bundled), "None")] {
            let proxy = Arc::new(Proxy::new("local".into(), "192.0.2.10", None));
            let rt = Arc::new(FakeRuntime::with_bundled_pods("10.42.1.0/24"));
            rt.service_rules.lock().unwrap().restore(&format!(
                "*nat\n:{CHAIN} - [0:0]\n{RETAINED_NAT}\nCOMMIT\n*filter\n:{CHAIN} - [0:0]\n{RETAINED_FILTER}\nCOMMIT\n"
            ));
            rt.peer_rules.lock().unwrap().restore(&format!("*mangle\n:{} - [0:0]\n{RETAINED_PEER}\nCOMMIT\n", transparent::CHAIN));
            let task = tokio::spawn(run(proxy.clone(), rt.clone()));
            proxy.welcome(owner);
            proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[[192, 0, 2, 11].into()], None)], &[], None);
            // Older servers sent their initial Service updates on either side
            // of Pod SyncDone. Even a nonempty pre-SyncDone list is unmarked.
            if owner.is_none() {
                proxy.sync_done();
            }
            test_cluster_ip(&proxy, "first", ip);
            if owner.is_some() {
                proxy.sync_done();
            }
            wait_for_rules(&rt.service_rules, 2).await;
            wait_for_rules(&rt.peer_rules, 2).await;
            assert_eq!(proxy.namespace_services("ns").len(), 1);
            let installed = rt.service_rules.lock().unwrap().save();
            assert_eq!(installed.contains("-d 10.43.0.20/32"), ip != "None", "{installed}");
            assert_retained_kernel_rules(&rt);

            // The stream stalls after one Service. EOF and an interrupted
            // marked resync must both leave the installed rules in place.
            tokio::time::sleep(Duration::from_millis(220)).await;
            proxy.disconnect();
            assert_retained_kernel_rules(&rt);
            proxy.welcome(owner);
            proxy.begin_sync();
            test_cluster_ip(&proxy, "abandoned", "10.43.0.21");
            proxy.replace_peers(&[], &[], None);
            tokio::time::sleep(Duration::from_millis(220)).await;
            proxy.disconnect();
            assert_retained_kernel_rules(&rt);
            assert_eq!(rt.service_rules.lock().unwrap().save(), installed);
            assert_eq!(rt.peer_rules.lock().unwrap().applications, 2);

            proxy.welcome(owner);
            proxy.begin_sync();
            proxy.sync_done();
            wait_for_rules(&rt.service_rules, 3).await;
            wait_for_rules(&rt.peer_rules, 3).await;
            assert!(proxy.namespace_services("ns").is_empty());
            assert!(!rt.service_rules.lock().unwrap().save().contains("--dport"));
            assert!(!rt.peer_rules.lock().unwrap().save().contains("--dport"));
            task.abort();
        }
    }

    #[tokio::test]
    async fn cold_legacy_cluster_policy_removes_only_the_claimed_node_port_rules() {
        let proxy = Arc::new(Proxy::new("local".into(), "192.0.2.10", None));
        let rt = Arc::new(FakeRuntime::with_bundled_pods("10.42.1.0/24"));
        let external_rule = |port| format!("-A {LOCAL_EXTERNAL_CHAIN} -p tcp -m tcp --dport {port} -j DNAT --to-destination 10.42.1.9:8080");
        let stale = external_rule(LEGACY_PORT);
        let unrelated = external_rule(32099);
        let stale_peer = RETAINED_PEER.replace("32099", &LEGACY_PORT.to_string());
        rt.service_rules.lock().unwrap().restore(&format!(
            "*nat\n:{CHAIN} - [0:0]\n:{LOCAL_EXTERNAL_CHAIN} - [0:0]\n{RETAINED_NAT}\n{stale}\n{unrelated}\nCOMMIT\n*filter\n:{CHAIN} - [0:0]\n{RETAINED_FILTER}\nCOMMIT\n"
        ));
        rt.peer_rules.lock().unwrap().restore(&format!(
            "*mangle\n:{} - [0:0]\n{stale_peer}\n{RETAINED_PEER}\nCOMMIT\n", transparent::CHAIN
        ));
        proxy.welcome(None);
        proxy.sync_done();
        proxy.update("ns".into(), "web".into(), Some(json!({"spec": {
            "type": "NodePort", "clusterIP": "10.43.0.20", "externalTrafficPolicy": "Cluster",
            "ports": [{"port": 80, "nodePort": LEGACY_PORT}],
        }})), None);
        let task = tokio::spawn(run(proxy, rt.clone()));
        wait_for_rules(&rt.service_rules, 2).await;
        wait_for_rules(&rt.peer_rules, 2).await;
        let installed = rt.service_rules.lock().unwrap().save();
        assert!(installed.contains(&unrelated) && !installed.contains(&stale), "{installed}");
        assert!(!rt.peer_rules.lock().unwrap().save().contains(&stale_peer));
        assert_retained_kernel_rules(&rt);
        task.abort();
    }

    #[tokio::test]
    async fn load_balancer_source_ranges_replace_stale_local_rules_on_legacy_sync() {
        let proxy = Arc::new(Proxy::new("local".into(), "192.0.2.10", None));
        proxy.publish_lb.store(true, std::sync::atomic::Ordering::Relaxed);
        let occupied = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
        let conflict = occupied.local_addr().unwrap().port();
        let rt = Arc::new(FakeRuntime::with_bundled_pods("10.42.1.0/24"));
        let stale = format!("-A {LOCAL_EXTERNAL_CHAIN} -p tcp -m tcp --dport 8080 -j DNAT --to-destination 10.42.1.9:8080");
        let bypass = stale.replace("--dport 8080", &format!("--dport {conflict}"));
        let backend = stale.replace(LOCAL_EXTERNAL_CHAIN, LOCAL_LB_CHAIN);
        rt.service_rules.lock().unwrap().restore(&format!(
            "*nat\n:{CHAIN} - [0:0]\n:{LOCAL_EXTERNAL_CHAIN} - [0:0]\n:{LOCAL_LB_CHAIN} - [0:0]\n{RETAINED_NAT}\n{stale}\n{bypass}\n{backend}\nCOMMIT\n"
        ));
        proxy.welcome(None);
        proxy.sync_done();
        proxy.node_ports.lock().unwrap().insert(8080, PortListener {
            kind: PortKind::LoadBalancer, task: tokio::spawn(std::future::pending()), transparent: false,
            picker: BackendPicker::default(),
        });
        proxy.update("ns".into(), "web".into(), Some(json!({"spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Cluster", "ports": [{"port": 8080}, {"port": conflict}],
            "loadBalancerSourceRanges": ["192.0.2.10/32"]
        }})), None);
        let task = tokio::spawn(run(proxy, rt.clone()));
        wait_for_rules(&rt.service_rules, 2).await;
        let installed = rt.service_rules.lock().unwrap().save();
        assert!(installed.contains(RETAINED_NAT) && !installed.contains(&stale), "{installed}");
        assert!(!installed.contains(&bypass), "{installed}");
        assert!(!installed.contains(&backend), "{installed}");
        task.abort();
    }

    #[tokio::test]
    async fn fresh_legacy_kernel_accepts_cluster_ip_and_peer_node_port_changes() {
        let proxy = Arc::new(Proxy::new("local".into(), "192.0.2.10", None));
        let rt = Arc::new(FakeRuntime::with_bundled_pods("10.42.1.0/24"));
        proxy.welcome(None);
        proxy.sync_done();
        proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[[192, 0, 2, 11].into()], None)], &[], None);
        // Stand in for a bound transparent listener so this exercises the
        // real peer reconciliation without a privileged Linux socket.
        proxy.node_ports.lock().unwrap().insert(LEGACY_PORT, PortListener {
            kind: PortKind::NodePort, task: tokio::spawn(std::future::pending()), transparent: true,
            picker: BackendPicker::default(),
        });
        let service = |ip| json!({"spec": {"type": "NodePort", "clusterIP": ip, "externalTrafficPolicy": "Local",
            "ports": [{"port": 80, "nodePort": LEGACY_PORT}]}});
        proxy.update("ns".into(), "web".into(), Some(service("10.43.0.20")), None);
        let task = tokio::spawn(run(proxy.clone(), rt.clone()));
        wait_for_rules(&rt.service_rules, 1).await;
        wait_for_rules(&rt.peer_rules, 1).await;
        assert!(rt.service_rules.lock().unwrap().save().contains("-d 10.43.0.20/32"));
        assert!(rt.peer_rules.lock().unwrap().save().contains("--on-port 32020"));

        let endpoints = json!({"subsets": [{"addresses": [{"ip": "10.42.1.8", "nodeName": "local"}], "ports": [{"port": 8080}]}]});
        proxy.update("ns".into(), "web".into(), Some(service("10.43.0.20")), Some(endpoints));
        wait_for_rules(&rt.service_rules, 2).await;
        let installed = rt.service_rules.lock().unwrap().save();
        assert!(installed.contains("-d 10.43.0.20/32") && installed.contains("DNAT --to-destination 10.42.1.8:8080"), "{installed}");
        assert!(!installed.contains("-j REJECT"), "{installed}");

        proxy.update("ns".into(), "web".into(), None, None);
        wait_for_rules(&rt.service_rules, 3).await;
        wait_for_rules(&rt.peer_rules, 2).await;
        assert!(!rt.service_rules.lock().unwrap().save().contains("--dport"));
        assert!(!rt.peer_rules.lock().unwrap().save().contains("--dport"));
        task.abort();
    }

    #[tokio::test]
    async fn legacy_reconnect_merges_into_the_last_authoritative_snapshot() {
        let proxy = Arc::new(Proxy::default());
        let rt = Arc::new(FakeRuntime::default());
        let task = tokio::spawn(run(proxy.clone(), rt.clone()));
        proxy.welcome(Some(LoadBalancerOwner::Bundled));
        proxy.begin_sync();
        test_cluster_ip(&proxy, "web", "10.43.0.20");
        test_cluster_ip(&proxy, "db", "10.43.0.21");
        proxy.sync_done();
        wait_for_rules(&rt.service_rules, 1).await;
        let installed = rt.service_rules.lock().unwrap().save();

        proxy.welcome(Some(LoadBalancerOwner::Bundled));
        test_cluster_ip(&proxy, "db", "10.43.0.22");
        proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[], None)], &[], None);
        tokio::time::sleep(Duration::from_millis(220)).await;
        assert_eq!(rt.service_rules.lock().unwrap().save(), installed);
        proxy.sync_done();
        wait_for_rules(&rt.service_rules, 2).await;
        let installed = rt.service_rules.lock().unwrap().save();
        assert!(installed.contains("-d 10.43.0.20/32") && installed.contains("-d 10.43.0.22/32"), "{installed}");
        assert!(!installed.contains("-d 10.43.0.21/32"), "{installed}");

        proxy.welcome(None);
        proxy.sync_done();
        proxy.update("ns".into(), "db".into(), None, None);
        wait_for_rules(&rt.service_rules, 3).await;
        let installed = rt.service_rules.lock().unwrap().save();
        assert!(installed.contains("-d 10.43.0.20/32") && !installed.contains("-d 10.43.0.22/32"), "{installed}");
        task.abort();
    }

    #[test]
    fn rejects_cluster_ip_ports_without_ready_endpoints() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.11", "ports": [{"port": 5432, "protocol": "TCP"}, {"name": "dns", "port": 53, "protocol": "UDP"}]}});
        proxy.update("ns".into(), "db".into(), Some(svc.clone()), None);
        let rules = proxy.rules(None);
        assert!(rules.contains("*filter\n:LITEK8S-SERVICES - [0:0]\n-A LITEK8S-SERVICES -d 10.43.0.11/32 -p tcp -m tcp --dport 5432 -j REJECT\n"), "{rules}");
        assert!(rules.contains("-A LITEK8S-SERVICES -d 10.43.0.11/32 -p udp -m udp --dport 53 -j REJECT\n"), "{rules}");
        assert!(!rules.contains("DNAT"));
        // Ready: routed, no longer rejected.
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.7"}], "ports": [{"port": 5432}, {"name": "dns", "port": 53, "protocol": "UDP"}]}]});
        proxy.update("ns".into(), "db".into(), Some(svc), Some(eps));
        let rules = proxy.rules(None);
        assert!(rules.contains("--dport 5432 -j DNAT --to-destination 10.42.0.7:5432"), "{rules}");
        assert!(!rules.contains("REJECT"), "{rules}");
        assert!(rules.ends_with("*filter\n:LITEK8S-SERVICES - [0:0]\nCOMMIT\n"), "the filter chain is emptied: {rules}");
    }

    #[test]
    fn lists_load_balancer_ports_once_tcp_only() {
        let proxy = Proxy::default();
        let lb = |ports: serde_json::Value| json!({"spec": {"clusterIP": "10.43.0.30", "type": "LoadBalancer", "ports": ports}});
        proxy.update("traefik".into(), "traefik".into(), Some(lb(json!([
            {"name": "web", "port": 80, "protocol": "TCP", "nodePort": 31080},
            {"name": "websecure", "port": 443, "protocol": "TCP", "nodePort": 31443},
            {"name": "dns", "port": 53, "protocol": "UDP", "nodePort": 31053}
        ]))), None);
        // Two on port 80: other/web comes first by namespace and name.
        proxy.update("other".into(), "web".into(), Some(lb(json!([{"port": 80, "nodePort": 32080}]))), None);
        use PortKind::{LoadBalancer, NodePort};
        assert_eq!(proxy.wanted_ports(true), BTreeMap::from([(80, LoadBalancer), (443, LoadBalancer), (31080, NodePort), (31443, NodePort), (32080, NodePort)]));
    }

    #[test]
    fn load_balancer_ownership_applies_to_node_and_host_publication() {
        use PortKind::{HealthCheck, LoadBalancer, NodePort};
        let proxy = Proxy::default();
        let bundled = json!({"spec": {"type": "LoadBalancer", "ports": [{"port": 443}]}});
        let external = json!({"spec": {"type": "LoadBalancer", "loadBalancerClass": "example.net/front",
            "externalTrafficPolicy": "Local", "healthCheckNodePort": 32001, "ports": [{"port": 80, "nodePort": 32000}]}});
        proxy.update("ns".into(), "a".into(), Some(bundled.clone()), None);
        proxy.update("ns".into(), "b".into(), Some(external.clone()), None);
        let node_ports = BTreeMap::from([(32000, NodePort), (32001, HealthCheck)]);
        assert_eq!(proxy.wanted_ports(false), node_ports);
        let mut all_ports = node_ports.clone();
        all_ports.insert(443, LoadBalancer);
        assert_eq!(proxy.wanted_ports(true), all_ports);

        proxy.welcome(Some(LoadBalancerOwner::External));
        assert_eq!(proxy.wanted_ports(true), all_ports);
        proxy.begin_sync();
        proxy.update("ns".into(), "b".into(), Some(external.clone()), None);
        proxy.sync_done();
        assert_eq!(proxy.namespace_services("ns"), [external]);
        assert_eq!(proxy.wanted_ports(true), node_ports);

        proxy.welcome(Some(LoadBalancerOwner::Bundled));
        proxy.begin_sync();
        proxy.update("ns".into(), "a".into(), Some(bundled.clone()), None);
        proxy.sync_done();
        assert_eq!(proxy.wanted_ports(true), BTreeMap::from([(443, LoadBalancer)]));
        let mut terminating = bundled;
        terminating["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        proxy.update("ns".into(), "a".into(), Some(terminating), None);
        assert!(proxy.wanted_ports(true).is_empty());
    }

    #[tokio::test]
    async fn external_load_balancer_health_and_node_port_use_ready_local_endpoints() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let proxy = Arc::new(Proxy::new("local".into(), "192.168.77.81", None));
        let svc = json!({"spec": {"type": "LoadBalancer", "loadBalancerClass": "example.net/front",
            "externalTrafficPolicy": "Local", "healthCheckNodePort": 32001, "ports": [{"port": 80, "nodePort": 32000}]}});
        let eps = json!({"subsets": [{
            "addresses": [{"ip": "10.42.0.2", "nodeName": "remote"}],
            "notReadyAddresses": [{"ip": "10.42.1.2", "nodeName": "local"}],
            "ports": [{"port": 8080}]
        }]});
        let request = || async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve_health_check(proxy.clone(), stream, 32001));
            client.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").await.unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).await.unwrap();
            response
        };
        proxy.update("ns".into(), "front".into(), Some(svc.clone()), Some(eps.clone()));
        let external = [192, 0, 2, 1].into();
        assert!(proxy.port_target(32000, PortKind::NodePort, external, None).backends.is_empty());
        for local in [[127, 0, 0, 1], [192, 168, 77, 81]] {
            assert_eq!(
                proxy.port_target(32000, PortKind::NodePort, local.into(), None).backends,
                [Backend { ip: "10.42.0.2".into(), port: 8080, node: Some("remote".into()) }]
            );
        }
        assert!(request().await.starts_with("HTTP/1.1 503"));

        let mut ready = eps;
        let subset = &mut ready["subsets"][0];
        subset["addresses"].as_array_mut().unwrap().push(json!({"ip": "10.42.1.2", "nodeName": "local"}));
        subset.as_object_mut().unwrap().remove("notReadyAddresses");
        proxy.update("ns".into(), "front".into(), Some(svc), Some(ready));
        assert_eq!(
            proxy.port_target(32000, PortKind::NodePort, external, None).backends,
            [Backend { ip: "10.42.1.2".into(), port: 8080, node: Some("local".into()) }]
        );
        let response = request().await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("x-load-balancing-endpoint-weight: 1"), "{response}");
        assert!(response.contains("\"localEndpoints\":1"), "{response}");
        *proxy.pending_sync.lock().unwrap() = Some(Instant::now() - PROXY_SYNC_DEADLINE);
        let stale = request().await;
        assert!(stale.starts_with("HTTP/1.1 503"), "{stale}");
        assert!(stale.contains("\"serviceProxyHealthy\":false"), "{stale}");
        *proxy.pending_sync.lock().unwrap() = None;
        assert!(request().await.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn local_node_ports_send_host_and_pod_clients_to_cluster_endpoints() {
        let proxy = Proxy::new("local".into(), "192.168.77.81", None);
        proxy.recognize_pod_networks(["10.42.1.0/24", "10.42.0.0/16", "not-a-cidr"]);
        let svc = json!({"spec": {"type": "LoadBalancer", "loadBalancerClass": "example.net/front",
            "externalTrafficPolicy": "Local", "healthCheckNodePort": 32001, "ports": [{"port": 80, "nodePort": 32000}]}});
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.2.2", "nodeName": "remote"}], "ports": [{"port": 8080}]}]});
        proxy.update("ns".into(), "front".into(), Some(svc), Some(eps));
        let remote = [Backend { ip: "10.42.2.2".into(), port: 8080, node: Some("remote".into()) }];
        for source in [[127, 0, 0, 1], [192, 168, 77, 81], [10, 42, 1, 9], [10, 42, 8, 4]] {
            assert_eq!(proxy.port_target(32000, PortKind::NodePort, source.into(), None).backends, remote, "{source:?}");
        }
        // A remote host stays external, including one reached on a published
        // address. So does a LAN client.
        let published = IpAddr::from([192, 168, 1, 20]);
        let lan = IpAddr::from([203, 0, 113, 5]);
        let remote_host = IpAddr::from([192, 168, 77, 90]);
        for source in [remote_host, lan] {
            assert!(proxy.port_target(32000, PortKind::NodePort, source, Some(published)).backends.is_empty(), "{source}");
        }
        // The dev host dialing its own published LAN address is host traffic
        // even though that address is not the cell's node IP.
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, published, Some(published)).backends, remote);
        // A peer pod CIDR covers an overlay source the cluster CIDR was not
        // given. The next peer list drops it. The remote host address is
        // never treated as a pod.
        proxy.replace_peers(&[test_peer("p1", "198.18.0.0/15", &[], None), test_peer("bad", "not-a-cidr", &[], None)], &[], None);
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, [198, 18, 1, 9].into(), None).backends, remote);
        assert!(proxy.port_target(32000, PortKind::NodePort, remote_host, Some(published)).backends.is_empty());
        proxy.replace_peers(&[test_peer("p2", "198.51.100.0/24", &[], None)], &[], None);
        assert!(proxy.port_target(32000, PortKind::NodePort, [198, 18, 1, 9].into(), None).backends.is_empty());
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, [198, 51, 100, 9].into(), None).backends, remote);
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, [10, 42, 1, 9].into(), None).backends, remote);
        assert!(proxy.port_target(32000, PortKind::NodePort, lan, Some(published)).backends.is_empty());
        assert_eq!(proxy.health_check(32001).0, 0);
        assert_eq!(proxy.wanted_ports(true), BTreeMap::from([(32000, PortKind::NodePort), (32001, PortKind::HealthCheck)]));
    }

    #[test]
    fn bundled_bridge_redirects_only_pod_traffic_to_current_local_policy_node_ports() {
        let proxy = Proxy::new("local".into(), "192.168.77.81", None);
        let cidr = "10.42.1.0/24";
        let peer_rules = |ports: &BTreeSet<u16>| proxy.peer_node_port_rules(&proxy.services.lock().unwrap(), cidr, ports);
        let internal = Ipv4Addr::new(192, 168, 77, 90);
        let external = Ipv4Addr::new(203, 0, 113, 9);
        proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[internal, external], None)], &[], None);
        assert!(!proxy.local_traffic_source(internal.into(), None));
        let mut service = json!({"spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local",
            "healthCheckNodePort":32001, "ports":[{"port":80, "nodePort":32000, "protocol":"TCP"},
            {"port":53, "nodePort":32002, "protocol":"UDP"}]}});
        proxy.update("ns".into(), "front".into(), Some(service.clone()), None);
        assert!(!peer_rules(&BTreeSet::new()).contains(" -j TPROXY "));
        let bound = BTreeSet::from([32000, 32001, 32002]);
        let rules = peer_rules(&bound);
        for ip in [internal, external] {
            assert!(rules.contains(&format!(
                "-i litek8s0 -s 10.42.1.0/24 -d {ip}/32 -p tcp -m tcp --dport 32000 -j TPROXY --tproxy-mark 0x40000000/0x40000000 --on-port 32000"
            )), "{rules}");
        }
        assert!(!rules.contains("32001") && !rules.contains("32002"), "{rules}");
        assert!(!proxy.rules(None).contains("32000"));
        proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[external], None)], &[], None);
        let rules = peer_rules(&bound);
        assert!(!rules.contains(&internal.to_string()) && rules.contains(&external.to_string()), "{rules}");
        service["spec"]["externalTrafficPolicy"] = json!("Cluster");
        proxy.update("ns".into(), "front".into(), Some(service), None);
        assert!(!peer_rules(&bound).contains("32000"));
    }

    #[tokio::test]
    async fn external_pod_routes_configure_bundled_local_node_ports() {
        use super::super::{Agent, AgentConfig, Link, ServiceDataplane, protocol::Message};

        let root = tempfile::tempdir().unwrap();
        let cidr = "10.42.1.0/24";
        let agent = Agent::new(FakeRuntime::with_bundled_pods(cidr), AgentConfig {
            node_name: "local".into(),
            root_dir: root.path().to_owned(),
            node: json!({"metadata": {"name": "local"}}),
            node_ip: "192.0.2.10".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: ServiceDataplane::Builtin,
        });
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let link = Arc::new(Link::new(tx));
        let proxy = agent.proxy.as_ref().unwrap();
        proxy.recognize_pod_networks([cidr, "10.42.0.0/16"]);
        let peer: Ipv4Addr = "192.0.2.11".parse().unwrap();
        let snapshot = |node_port_ips, service_sync| {
            Message::Peers { peers: vec![], relay: false, node_port_ips, service_sync }
        };
        agent.handle(&link, snapshot(vec![peer], true)).await;
        agent.handle(&link, Message::ServiceUpdate {
            namespace: "ns".into(),
            name: "front".into(),
            service: Some(json!({"spec": {"type": "NodePort", "externalTrafficPolicy": "Local",
                "ports": [{"port": 80, "nodePort": 32000}]}})),
            endpoints: Some(json!({"subsets": [{"addresses": [{"ip": "10.42.2.2", "nodeName": "remote"}],
                "ports": [{"port": 8080}]}]})),
        }).await;
        agent.handle(&link, Message::SyncDone).await;

        let rules = || proxy.peer_node_port_rules(&proxy.services.lock().unwrap(), cidr, &BTreeSet::from([32000]));
        assert!(rules().contains("-i litek8s0 -s 10.42.1.0/24 -d 192.0.2.11/32 -p tcp -m tcp --dport 32000 -j TPROXY"));
        for source in [[10, 42, 1, 9], [10, 42, 2, 9]] {
            let target = proxy.port_target(32000, PortKind::NodePort, source.into(), None);
            assert_eq!(target.backends, [Backend { ip: "10.42.2.2".into(), port: 8080, node: Some("remote".into()) }]);
        }
        assert!(proxy.port_target(32000, PortKind::NodePort, peer.into(), None).backends.is_empty());
        assert!(agent.overlay_updates.borrow().is_none());

        agent.handle(&link, snapshot(vec![], false)).await;
        assert!(!rules().contains(" -j TPROXY "));
    }

    #[tokio::test]
    async fn node_port_bind_conflict_is_retried_without_claiming_the_port() {
        let occupied = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
        let port = occupied.local_addr().unwrap().port();
        let proxy = Arc::new(Proxy::new("local".into(), "192.168.77.81", None));
        proxy.update("ns".into(), "front".into(), Some(json!({
            "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": port}]}
        })), None);
        assert!(sync_ports(&proxy, false, false, false));
        assert!(!proxy.node_ports.lock().unwrap().contains_key(&port));
        drop(occupied);
        assert!(!sync_ports(&proxy, false, false, false));
        assert!(proxy.node_ports.lock().unwrap().contains_key(&port));
    }

    #[test]
    fn host_source_selection_requires_the_current_origin_mapping_on_either_route() {
        let local = Ipv4Addr::new(192, 168, 77, 82);
        let overlay = Ipv4Addr::new(10, 42, 1, 0);
        let proxy = Proxy::new("lk2".into(), &local.to_string(), Some(overlay));
        proxy.recognize_pod_networks(["10.42.0.0/16"]);
        let dest = Ipv4Addr::new(10, 42, 2, 11);
        let endpoint = Backend { ip: dest.to_string(), port: 8080, node: Some("lk3".into()) };
        let mut origin = test_peer("lk2", "10.42.1.0/24", &[local], None);
        origin.host_source = Some(local);
        origin.host_source_session = Some(2);
        let mapping = origin.host_source_mapping().unwrap();

        for via in [None, Some("lk1")] {
            let mut peer = test_peer("lk3", "10.42.2.0/24", &[], via);
            peer.host_source = Some([192, 168, 77, 83].into());
            for confirmation in [
                None,
                Some(HostSourceMapping { session: 1, ..mapping }),
                Some(HostSourceMapping { source: [192, 168, 77, 81].into(), ..mapping }),
                Some(HostSourceMapping { overlay: [10, 42, 3, 0].into(), ..mapping }),
            ] {
                peer.confirmed_host_source = confirmation;
                proxy.replace_peers(&[origin.clone(), peer.clone()], &[], Some(2));
                assert_eq!(proxy.endpoint_source(local.into(), &endpoint, dest), None);
            }

            peer.confirmed_host_source = Some(mapping);
            proxy.replace_peers(&[origin.clone(), peer.clone()], &[], None);
            assert_eq!(proxy.endpoint_source(local.into(), &endpoint, dest), None);
            let mut superseding = origin.clone();
            superseding.host_source_session = Some(3);
            peer.confirmed_host_source = superseding.host_source_mapping();
            proxy.replace_peers(&[superseding, peer.clone()], &[], Some(2));
            assert_eq!(proxy.endpoint_source(local.into(), &endpoint, dest), None);

            peer.confirmed_host_source = Some(mapping);
            proxy.replace_peers(&[origin.clone(), peer], &[], Some(2));
            assert_eq!(proxy.endpoint_source(local.into(), &endpoint, dest), Some(overlay));
            assert_eq!(proxy.endpoint_source(Ipv4Addr::LOCALHOST.into(), &endpoint, dest), Some(overlay));
            assert_eq!(proxy.endpoint_source([192, 168, 77, 83].into(), &endpoint, dest), None);
            assert_eq!(proxy.endpoint_source([10, 42, 1, 9].into(), &endpoint, dest), None);
            assert_eq!(proxy.endpoint_source(local.into(), &endpoint, [10, 42, 2, 0].into()), None);
            assert_eq!(proxy.endpoint_source(local.into(), &endpoint, [192, 168, 77, 83].into()), None);
        }
        proxy.replace_peers(&[], &[], None);
        assert_eq!(proxy.endpoint_source(local.into(), &endpoint, dest), None);
    }

    #[tokio::test]
    async fn peer_confirmations_are_cleared_when_a_session_ends_or_is_dropped_for_failover() {
        use super::super::{Agent, AgentConfig, OverlayUpdate, protocol::{Frame, Message, read_frame, write_frame}};
        use tokio::io::AsyncWriteExt;

        let root = tempfile::tempdir().unwrap();
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "origin".into(),
            node_ip: "192.0.2.1".into(),
            node: json!({"metadata": {"name": "origin"}}),
            root_dir: root.path().to_owned(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let welcome: Message = serde_json::from_value(json!({
            "type": "welcome", "node": "origin", "api_host": "192.0.2.2", "api_port": 6443,
        })).unwrap();

        for failover in [false, true] {
            let (client, server) = tokio::io::duplex(1024);
            let (mut reader, mut writer) = tokio::io::split(server);
            let mut links = agent.link.subscribe();
            let server = async {
                assert!(matches!(read_frame(&mut reader).await.unwrap(), Some(Frame::Control(Message::Hello { .. }))));
                write_frame(&mut writer, &Frame::Control(welcome.clone())).await.unwrap();
                let link = links.wait_for(Option::is_some).await.unwrap().clone().unwrap();
                // Seed the state an applied WireGuard update would leave.
                agent.overlay_updates.send_replace(Some(Arc::new(OverlayUpdate { peers: Vec::new(), relay: false, link })));
                agent.proxy.as_ref().unwrap().pod_networks.lock().unwrap().source_preserving_peers.insert("remote".into(), (0x0a2a0200, 24));
                if !failover {
                    writer.shutdown().await.unwrap();
                    std::future::pending::<()>().await;
                }
            };
            tokio::time::timeout(Duration::from_secs(2), async {
                let session = agent.session(client);
                tokio::pin!(session);
                tokio::select! {
                    result = &mut session => {
                        assert!(!failover);
                        result.unwrap();
                    }
                    _ = server => assert!(failover),
                }
            }).await.unwrap();

            // The HA probe makes the same select-and-drop transition.
            assert!(agent.overlay_updates.borrow().is_none());
            assert!(agent.proxy.as_ref().unwrap().pod_networks.lock().unwrap().source_preserving_peers.is_empty());
            assert!(agent.link().is_none());
            tokio::time::timeout(Duration::from_secs(2), async {
                while read_frame(&mut reader).await.unwrap().is_some() {}
            }).await.unwrap();
        }
    }

    async fn connect_local_node_port(proxy: &Arc<Proxy>, listener: TcpListener, backend: SocketAddrV4, backend_node: &str) -> (TcpStream, tokio::task::AbortHandle) {
        let addr = listener.local_addr().unwrap();
        proxy.update(
            "default".into(),
            "web".into(),
            Some(json!({"spec": {
                "type": "LoadBalancer",
                "externalTrafficPolicy": "Local",
                "ports": [{"port": 80, "nodePort": addr.port()}]
            }})),
            Some(json!({"subsets": [{
                "addresses": [{"ip": backend.ip().to_string(), "nodeName": backend_node}],
                "ports": [{"port": backend.port()}]
            }]})),
        );
        let task = tokio::spawn(serve_port(proxy.clone(), listener, addr.port(), false, true));
        let abort = task.abort_handle();
        proxy.node_ports.lock().unwrap().insert(addr.port(), PortListener {
            kind: PortKind::NodePort,
            task,
            transparent: false,
            picker: BackendPicker::default(),
        });
        // The listener task owns a proxy reference. Abort it through this
        // handle when the test completes.
        (TcpStream::connect(addr).await.unwrap(), abort)
    }

    #[tokio::test]
    async fn local_node_port_binds_the_host_source_when_the_endpoint_is_local() {
        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let std::net::SocketAddr::V4(dest) = backend.local_addr().unwrap() else { unreachable!() };
        let mut usable_source = None;
        // A runnable fixture needs a second local address. Check that the
        // host permits connections from that address to the loopback socket.
        for candidate in super::super::local_ipv4_addresses() {
            if let Ok(probe) = connect_from(candidate, dest).await {
                let (_, peer) = backend.accept().await.unwrap();
                assert_eq!(peer, probe.local_addr().unwrap());
                usable_source = Some(candidate);
                break;
            }
        }
        let Some(source) = usable_source else { return };
        let proxy = Arc::new(Proxy::new("local".into(), &source.to_string(), None));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (_client, task) = connect_local_node_port(&proxy, listener, dest, "local").await;
        let (_, peer) = tokio::time::timeout(Duration::from_secs(3), backend.accept()).await.unwrap().unwrap();
        task.abort();
        assert_eq!(peer.ip(), IpAddr::V4(source));
    }

    #[tokio::test]
    async fn remote_service_dial_uses_the_selected_endpoint_and_binds_its_overlay_source() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut fixture = None;
        let source = Ipv4Addr::LOCALHOST;
        for ip in super::super::local_ipv4_addresses() {
            if !super::super::overlay::usable_node_ip(ip) || !(2..0x00ff_ffff).contains(&(u32::from(ip) & 0x00ff_ffff)) {
                continue;
            }
            let backend = TcpListener::bind((ip, 0)).await.unwrap();
            let std::net::SocketAddr::V4(dest) = backend.local_addr().unwrap() else { unreachable!() };
            if let Ok(probe) = connect_from(source, dest).await {
                let (_, observed) = backend.accept().await.unwrap();
                assert_eq!(observed, probe.local_addr().unwrap());
                fixture = Some((backend, dest));
                break;
            }
        }
        let Some((backend, dest)) = fixture else { return };
        for (via, confirmed) in [(None, true), (Some("relay"), true), (None, false), (Some("relay"), false)] {
            // The two sockets represent the selected Pod target and a
            // conflicting peer listener on the Service's NodePort.
            let mut attempts = 0;
            let (listener, unrelated) = loop {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                let port = listener.local_addr().unwrap().port();
                match TcpListener::bind((*dest.ip(), port)).await {
                    Ok(unrelated) => break (listener, unrelated),
                    Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && attempts < 15 => {
                        attempts += 1;
                    }
                    Err(error) => panic!("could not bind the peer NodePort listener: {error}"),
                }
            };
            let proxy = Arc::new(Proxy::new("origin".into(), "192.0.2.5", Some(source)));
            let cidr = format!("{}.0.0.0/8", dest.ip().octets()[0]);
            let mut origin = test_peer("origin", "127.0.0.0/24", &[], None);
            origin.host_source = Some([192, 0, 2, 5].into());
            origin.host_source_session = Some(1);
            let mut peer = test_peer("remote", &cidr, &[*dest.ip()], via);
            peer.host_source = Some([192, 0, 2, 6].into());
            peer.confirmed_host_source = confirmed.then_some(HostSourceMapping {
                overlay: source, source: [192, 0, 2, 5].into(), session: 1,
            });
            proxy.replace_peers(&[origin, peer], &[], Some(1));
            let (mut client, task) = connect_local_node_port(&proxy, listener, dest, "remote").await;
            client.write_all(b"request").await.unwrap();
            let (mut upstream, observed) = tokio::time::timeout(Duration::from_secs(3), backend.accept()).await.unwrap().unwrap();
            assert_eq!(observed.ip(), if confirmed { source } else { *dest.ip() });
            let mut body = [0; 7];
            upstream.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"request");
            assert!(tokio::time::timeout(Duration::from_millis(25), unrelated.accept()).await.is_err());
            task.abort();
        }
    }
}
