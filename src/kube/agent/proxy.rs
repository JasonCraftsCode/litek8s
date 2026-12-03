//! The node's service proxy (what kube-proxy does).
//!
//! The API server pushes every Service with its Endpoints over the agent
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

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use super::runtime::{ExecSession, PodRuntime};

/// Connect to `ip:port` from inside the network namespace of the pod with
/// that address (set by the agent).
pub(crate) type InPodDial = Arc<dyn Fn(String, u16) -> futures_util::future::BoxFuture<'static, Option<ExecSession>> + Send + Sync>;

pub(crate) const CHAIN: &str = "LITEK8S-SERVICES";
pub(super) const HAIRPIN_CHAIN: &str = "LITEK8S-SERVICE-SNAT";

/// A requested external node cannot take over while bundled chains remain,
/// or while the host rules cannot be inspected.
pub(super) fn check_external_host() -> anyhow::Result<()> {
    use anyhow::Context;

    for table in ["nat", "filter"] {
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
    for chain in [CHAIN, HAIRPIN_CHAIN] {
        if rules.lines().any(|line| line.strip_prefix("-N ") == Some(chain)) {
            return Err(super::ExternalTakeover {
                message: format!("bundled Service chain {chain} remains in iptables {table}; stop bundled forwarding and clean its rules before switching owners"),
            }
            .into());
        }
    }
    Ok(())
}

type ServiceEntry = (Value, Option<Value>);

struct CacheInner {
    /// Published (namespace, name) → (Service, Endpoints). Stays on the
    /// previous complete list until the next sync is finished.
    entries: BTreeMap<(String, String), ServiceEntry>,
    staged: Stage,
    /// Bumped when a sync starts and when it is published, so an environment
    /// built across an await can see that its list is no longer current.
    generation: u64,
}

enum Stage {
    Ready,
    /// Batches of one [`super::protocol::Message::ServiceSnapshot`].
    Snapshot { links: BTreeMap<(String, String), ServiceEntry> },
    /// [`super::protocol::Message::ServiceUpdate`]s from a server that does
    /// not send snapshots, until its [`super::protocol::Message::SyncDone`].
    Legacy { links: BTreeMap<(String, String), ServiceEntry> },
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

#[derive(Default)]
pub(crate) struct Proxy {
    pub(super) services: Arc<ServiceCache>,
    pub(super) changed: Notify,
    node_ports: Mutex<HashMap<u16, JoinHandle<()>>>,
    /// Listeners on the host's loopback when the node runs in the dev
    /// sandbox (host port → task), see [`crate::dev::broker`].
    host_ports: Mutex<HashMap<u16, JoinHandle<()>>>,
    /// LoadBalancer ports listened on the node's addresses (port → task).
    lb_ports: Mutex<HashMap<u16, JoinHandle<()>>>,
    /// Listen on LoadBalancer Services' own ports (servers and nodes; off
    /// with --disable-loadbalancer-ports).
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
}

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

/// Ready backends for one Service port, by its name or number.
fn backends(svc_port: &Value, endpoints: Option<&Value>) -> Vec<Backend> {
    let name = s(svc_port, "/name");
    let mut out = Vec::new();
    for subset in endpoints.and_then(|e| e.get("subsets")).and_then(Value::as_array).into_iter().flatten() {
        let ports = subset.get("ports").and_then(Value::as_array).cloned().unwrap_or_default();
        let port = ports
            .iter()
            .find(|p| s(p, "/name") == name)
            .or_else(|| (ports.len() == 1).then(|| &ports[0]))
            .and_then(|p| p.get("port").and_then(Value::as_u64));
        let Some(port) = port else { continue };
        for addr in subset.get("addresses").and_then(Value::as_array).into_iter().flatten() {
            if let Some(ip) = addr.get("ip").and_then(Value::as_str) {
                out.push(Backend { ip: ip.to_string(), port: port as u16 });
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

impl ServiceCache {
    fn write_entry(map: &mut BTreeMap<(String, String), ServiceEntry>, namespace: String, name: String, service: Option<Value>, endpoints: Option<Value>) {
        match service {
            Some(svc) => {
                map.insert((namespace, name), (svc, endpoints));
            }
            None => {
                map.remove(&(namespace, name));
            }
        }
    }

    /// Apply one Service change. While a sync is staged, the published list
    /// is left untouched. The server sends snapshot batches before live
    /// updates. Legacy updates wait for `SyncDone`.
    pub(crate) fn update(&self, namespace: String, name: String, service: Option<Value>, endpoints: Option<Value>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        match &mut inner.staged {
            Stage::Ready => {
                Self::write_entry(&mut inner.entries, namespace, name, service, endpoints);
                true
            }
            Stage::Legacy { links } => {
                Self::write_entry(links, namespace, name, service, endpoints);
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
            inner.entries.insert((namespace, name), (service, None));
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
                    inner.entries.insert((link.namespace, link.name), (link.service, None));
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
            links.insert((link.namespace, link.name), (link.service, None));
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
            .map(|(_, (svc, _))| svc.clone())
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
        let services = inner.entries.iter().filter(|((ns, _), _)| ns == namespace).map(|(_, (svc, _))| svc.clone()).collect();
        Some((inner.generation, services))
    }
}

impl Proxy {
    /// The NAT table for the current Services, and the filter table that
    /// rejects connections to a ClusterIP port without ready endpoints (as
    /// kube-proxy does): without it the SYN goes nowhere and the client
    /// waits for its TCP timeout (about two minutes on Linux), an app that
    /// starts before its database included.
    fn rules(&self) -> String {
        let mut out = format!("*nat\n:{CHAIN} - [0:0]\n");
        let mut reject = String::new();
        let published = self.services.inner.lock().unwrap();
        for ((ns, name), (svc, eps)) in published.entries.iter() {
            // Pods reach the API server at its own address (what
            // kubernetes.default.svc resolves to) on the Service's port
            // (443, in clients that hardcode https://kubernetes.default.svc).
            // When the API server does not listen there (the node leaves 443
            // to LoadBalancer Services), send that port to the one it does.
            if ns == "default" && name == "kubernetes" {
                for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                    let Some(svc_port) = port.get("port").and_then(Value::as_u64) else { continue };
                    for b in backends(port, eps.as_ref()).into_iter().filter(|b| u64::from(b.port) != svc_port) {
                        let _ = writeln!(out, "-A {CHAIN} -d {}/32 -p tcp -m tcp --dport {svc_port} -j DNAT --to-destination {}:{}", b.ip, b.ip, b.port);
                    }
                }
            }
            let ip = s(svc, "/spec/clusterIP");
            if ip.is_empty() || ip == "None" {
                continue;
            }
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                let protocol = s(port, "/protocol").to_lowercase();
                let protocol = if protocol.is_empty() { "tcp".to_string() } else { protocol };
                if protocol != "tcp" && protocol != "udp" {
                    continue;
                }
                let Some(svc_port) = port.get("port").and_then(Value::as_u64) else { continue };
                let backends = backends(port, eps.as_ref());
                let n = backends.len();
                if n == 0 {
                    let _ = writeln!(reject, "-A {CHAIN} -d {ip}/32 -p {protocol} -m {protocol} --dport {svc_port} -j REJECT");
                }
                // sessionAffinity ClientIP: a client sticks to the backend it
                // was first sent to (xt_recent, as kube-proxy does).
                let affinity = affinity_seconds(svc);
                let tag = |b: &Backend| {
                    use std::hash::{DefaultHasher, Hash, Hasher};
                    let mut h = DefaultHasher::new();
                    (ip, svc_port, &b.ip, b.port).hash(&mut h);
                    format!("LK{:016X}", h.finish())
                };
                if let Some(secs) = affinity {
                    for b in &backends {
                        let _ = writeln!(
                            out,
                            "-A {CHAIN} -d {ip}/32 -p {protocol} -m {protocol} --dport {svc_port} -m recent --name {} --rcheck --seconds {secs} --reap --rsource -j DNAT --to-destination {}:{}",
                            tag(b), b.ip, b.port
                        );
                    }
                }
                for (i, b) in backends.iter().enumerate() {
                    let _ = write!(out, "-A {CHAIN} -d {ip}/32 -p {protocol} -m {protocol} --dport {svc_port}");
                    if i + 1 < n {
                        let _ = write!(out, " -m statistic --mode random --probability {:.5}", 1.0 / (n - i) as f64);
                    }
                    if affinity.is_some() {
                        let _ = write!(out, " -m recent --name {} --set --rsource", tag(b));
                    }
                    let _ = writeln!(out, " -j DNAT --to-destination {}:{}", b.ip, b.port);
                }
            }
        }
        out.push_str("COMMIT\n");
        let _ = write!(out, "*filter\n:{CHAIN} - [0:0]\n{reject}COMMIT\n");
        out
    }

    /// NodePort → backends, for the userspace listeners.
    #[cfg(test)]
    fn node_port_backends(&self, node_port: u16) -> Vec<Backend> {
        self.node_port_target(node_port).0
    }

    /// NodePort → (backends, ClientIP affinity timeout).
    fn node_port_target(&self, node_port: u16) -> (Vec<Backend>, Option<u64>) {
        let published = self.services.inner.lock().unwrap();
        for (svc, eps) in published.entries.values() {
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                if matches!(s(port, "/protocol"), "" | "TCP")
                    && port.get("nodePort").and_then(Value::as_u64) == Some(node_port as u64)
                {
                    return (backends(port, eps.as_ref()), affinity_seconds(svc));
                }
            }
        }
        (Vec::new(), None)
    }

    fn wanted_node_ports(&self) -> Vec<u16> {
        let mut ports = Vec::new();
        let published = self.services.inner.lock().unwrap();
        for (svc, _) in published.entries.values() {
            if !matches!(s(svc, "/spec/type"), "NodePort" | "LoadBalancer") {
                continue;
            }
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                let tcp = matches!(s(port, "/protocol"), "" | "TCP");
                if let (true, Some(np)) = (tcp, port.get("nodePort").and_then(Value::as_u64)) {
                    ports.push(np as u16);
                }
            }
        }
        ports
    }

    /// (port, NodePort) of every LoadBalancer Service's TCP port whose own
    /// port is not its NodePort, for the node's listeners.
    fn wanted_lb_ports(&self) -> Vec<(u16, u16)> {
        let mut ports = Vec::new();
        let published = self.services.inner.lock().unwrap();
        for (svc, _) in published.entries.values() {
            if s(svc, "/spec/type") != "LoadBalancer" {
                continue;
            }
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                if !matches!(s(port, "/protocol"), "" | "TCP") {
                    continue;
                }
                let (Some(p), Some(np)) = (port.get("port").and_then(Value::as_u64), port.get("nodePort").and_then(Value::as_u64)) else { continue };
                if p != np {
                    ports.push((p as u16, np as u16));
                }
            }
        }
        // Two Services on one port: the first by namespace and name keeps it
        // (a second bind would fail anyway). A stable sort keeps that order.
        ports.sort_by_key(|(p, _)| *p);
        ports.dedup_by_key(|(p, _)| *p);
        ports
    }

    /// (host port, NodePort) pairs to expose on the host's loopback in the
    /// dev sandbox: every NodePort, and a LoadBalancer's own ports (as
    /// Docker Desktop's Kubernetes does on localhost).
    fn wanted_host_ports(&self) -> Vec<(u16, u16)> {
        let mut ports = Vec::new();
        let published = self.services.inner.lock().unwrap();
        for (svc, _) in published.entries.values() {
            let kind = s(svc, "/spec/type");
            if !matches!(kind, "NodePort" | "LoadBalancer") {
                continue;
            }
            for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                if !matches!(s(port, "/protocol"), "" | "TCP") {
                    continue;
                }
                let Some(np) = port.get("nodePort").and_then(Value::as_u64) else { continue };
                ports.push((np as u16, np as u16));
                if kind == "LoadBalancer" {
                    if let Some(p) = port.get("port").and_then(Value::as_u64).filter(|p| *p != np) {
                        ports.push((p as u16, np as u16));
                    }
                }
            }
        }
        ports.sort();
        ports.dedup_by_key(|(host, _)| *host);
        ports
    }
}

/// Keep the node's rules and listeners in line with the Services, forever.
pub(crate) async fn run<R: PodRuntime>(proxy: Arc<Proxy>, rt: Arc<R>) {
    let mut applied = String::new();
    loop {
        proxy.changed.notified().await;
        // Debounce: a rollout changes many endpoints at once.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let rules = proxy.rules();
        // Nothing to route yet: do not set anything up on the node.
        if applied.is_empty() && !rules.contains(" -j DNAT ") && !rules.contains(" -j REJECT") {
            sync_node_ports(&proxy);
            continue;
        }
        if rules != applied {
            match rt.apply_service_rules(&rules).await {
                Ok(()) => applied = rules,
                Err(e) => {
                    eprintln!("node-agent: service rules not applied: {e:#}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    proxy.changed.notify_one();
                }
            }
        }
        sync_node_ports(&proxy);
    }
}

fn sync_node_ports(proxy: &Arc<Proxy>) {
    let wanted = proxy.wanted_node_ports();
    let mut listeners = proxy.node_ports.lock().unwrap();
    listeners.retain(|port, task| {
        let keep = wanted.contains(port);
        if !keep {
            task.abort();
        }
        keep
    });
    for port in wanted {
        if listeners.contains_key(&port) {
            continue;
        }
        let proxy = proxy.clone();
        listeners.insert(port, tokio::spawn(async move { serve_node_port(proxy, port).await }));
    }
    drop(listeners);
    let dev = crate::dev::broker::installed();
    if !dev && proxy.publish_lb.load(std::sync::atomic::Ordering::Relaxed) {
        let wanted = proxy.wanted_lb_ports();
        let mut lb = proxy.lb_ports.lock().unwrap();
        // A port that failed to bind (its task ended) is tried again at the
        // next change: whatever held it may have let it go.
        lb.retain(|port, task| {
            let keep = wanted.iter().any(|(p, _)| p == port) && !task.is_finished();
            if !keep {
                task.abort();
            }
            keep
        });
        for (port, node_port) in wanted {
            if lb.contains_key(&port) {
                continue;
            }
            let proxy = proxy.clone();
            lb.insert(
                port,
                tokio::spawn(async move {
                    match TcpListener::bind(("0.0.0.0", port)).await {
                        Ok(listener) => relay_node_port(proxy, listener, node_port).await,
                        Err(e) => eprintln!("node-agent: LoadBalancer port {port} unavailable on this node ({e}); its NodePort {node_port} still answers"),
                    }
                }),
            );
        }
    }
    if dev {
        let wanted = proxy.wanted_host_ports();
        let mut host = proxy.host_ports.lock().unwrap();
        host.retain(|port, task| {
            let keep = wanted.iter().any(|(h, _)| h == port);
            if !keep {
                task.abort();
            }
            keep
        });
        for (host_port, node_port) in wanted {
            if host.contains_key(&host_port) {
                continue;
            }
            let proxy = proxy.clone();
            host.insert(
                host_port,
                tokio::spawn(async move {
                    let bound = tokio::task::spawn_blocking(move || crate::dev::broker::bind_host_port(host_port)).await;
                    if let Some(listener) = bound.ok().flatten().and_then(|l| TcpListener::from_std(l).ok()) {
                        relay_node_port(proxy, listener, node_port).await;
                    }
                }),
            );
        }
    }
}

async fn serve_node_port(proxy: Arc<Proxy>, port: u16) {
    let listener = match TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => return eprintln!("node-agent: NodePort {port} unavailable: {e}"),
    };
    relay_node_port(proxy, listener, port).await
}

/// Accept on `listener` and relay each connection to a backend of
/// `port`'s Service.
async fn relay_node_port(proxy: Arc<Proxy>, listener: TcpListener, port: u16) {
    let mut next = 0usize;
    let mut sticky: HashMap<std::net::IpAddr, (Backend, std::time::Instant)> = HashMap::new();
    loop {
        let Ok((mut client, peer)) = listener.accept().await else { continue };
        let (backends, affinity) = proxy.node_port_target(port);
        if backends.is_empty() {
            continue;
        }
        let remembered = affinity.and_then(|secs| {
            sticky
                .get(&peer.ip())
                .filter(|(b, at)| at.elapsed().as_secs() < secs && backends.contains(b))
                .map(|(b, _)| b.clone())
        });
        let b = match remembered {
            Some(b) => b,
            None => {
                let b = backends[next % backends.len()].clone();
                next = next.wrapping_add(1);
                b
            }
        };
        if affinity.is_some() {
            sticky.insert(peer.ip(), (b.clone(), std::time::Instant::now()));
        }
        let in_pod = proxy.in_pod.get().cloned();
        let direct = proxy.direct.load(std::sync::atomic::Ordering::Relaxed);
        tokio::spawn(async move {
            let _ = client.set_nodelay(true);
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
    use serde_json::json;

    #[test]
    fn bundled_chains_block_external_takeover() {
        let stale = bundled_service_chain("nat", "-N LITEK8S-SERVICES\n-A LITEK8S-SERVICES -j RETURN\n").unwrap_err();
        assert!(super::super::is_external_takeover(&stale));
        assert!(stale.to_string().contains("LITEK8S-SERVICES"));
        let hairpin = bundled_service_chain("filter", "-N LITEK8S-SERVICE-SNAT\n").unwrap_err();
        assert!(super::super::is_external_takeover(&hairpin));
        assert!(bundled_service_chain("nat", "-N LITEK8S-SERVICES-EXTRA\n-N KUBE-SERVICES\n").is_ok());
    }

    #[test]
    fn a_snapshot_replaces_the_service_list_atomically() {
        let cache = ServiceCache::default();
        cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.1.2"}})), None);
        cache.update("app".into(), "db".into(), Some(json!({"spec": {"clusterIP": "10.43.1.3"}})), None);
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
        cache.update("app".into(), "db".into(), Some(json!({"spec": {"clusterIP": "10.43.1.3"}})), None);
        cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.1.2"}})), None);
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
            None,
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
        cache.update("app".into(), "db".into(), Some(json!({"spec": {"clusterIP": "10.43.1.3"}})), None);
        cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.1.2"}})), None);
        cache.hold_for_legacy();
        assert!(!cache.ready());
        assert!(cache.environment("app").is_none());
        assert_eq!(cache.namespace_services("app").len(), 2);
        assert!(!cache.update("app".into(), "web".into(), Some(json!({"spec": {"clusterIP": "10.43.2.2"}})), None));
        assert!(!cache.update("app".into(), "db".into(), None, None));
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
    fn pods_reach_the_api_server_on_the_service_port_at_its_own_address() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.1", "ports": [{"name": "https", "port": 443, "protocol": "TCP"}]}});
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.1"}], "ports": [{"name": "https", "port": 6443}]}]});
        proxy.services.update("default".into(), "kubernetes".into(), Some(svc.clone()), Some(eps));
        let rules = proxy.rules();
        assert!(rules.contains("-A LITEK8S-SERVICES -d 10.42.0.1/32 -p tcp -m tcp --dport 443 -j DNAT --to-destination 10.42.0.1:6443\n"), "{rules}");
        assert!(rules.contains("-d 10.43.0.1/32 -p tcp -m tcp --dport 443 -j DNAT --to-destination 10.42.0.1:6443"));
        // Listening on 443 itself: nothing to redirect.
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.1"}], "ports": [{"name": "https", "port": 443}]}]});
        proxy.services.update("default".into(), "kubernetes".into(), Some(svc.clone()), Some(eps.clone()));
        assert!(!proxy.rules().contains("-d 10.42.0.1/32"));
        // Only the API server's Service gets this.
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.9"}], "ports": [{"name": "https", "port": 6443}]}]});
        proxy.services.update("ns".into(), "kubernetes".into(), Some(svc), Some(eps));
        assert!(!proxy.rules().contains("-d 10.42.0.9/32"));
    }

    #[test]
    fn spreads_cluster_ips_over_ready_endpoints() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.20", "type": "NodePort", "ports": [{"name": "http", "port": 80, "protocol": "TCP", "nodePort": 30080}]}});
        let eps = json!({"subsets": [{"addresses": [{"ip": "192.168.1.2"}, {"ip": "192.168.1.3"}], "ports": [{"name": "http", "port": 8080}]}]});
        proxy.services.update("ns".into(), "web".into(), Some(svc), Some(eps));
        let rules = proxy.rules();
        assert!(rules.contains("-d 10.43.0.20/32 -p tcp -m tcp --dport 80 -m statistic --mode random --probability 0.50000 -j DNAT --to-destination 192.168.1.2:8080"));
        assert!(rules.contains("-j DNAT --to-destination 192.168.1.3:8080\n"));
        assert!(rules.ends_with("COMMIT\n"));
        assert!(!rules.contains("REJECT"), "{rules}");
        assert_eq!(proxy.wanted_node_ports(), vec![30080]);
        assert!(proxy.wanted_lb_ports().is_empty(), "a NodePort Service has no LoadBalancer port");
        assert_eq!(proxy.node_port_backends(30080).len(), 2);
        proxy.services.update("ns".into(), "web".into(), None, None);
        assert!(!proxy.rules().contains("DNAT"));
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
        proxy.services.update("ns".into(), "dns".into(), Some(service), Some(endpoints));
        assert_eq!(proxy.node_port_backends(30053)[0].port, 8053);
    }

    #[test]
    fn rejects_cluster_ip_ports_without_ready_endpoints() {
        let proxy = Proxy::default();
        let svc = json!({"spec": {"clusterIP": "10.43.0.11", "ports": [{"port": 5432, "protocol": "TCP"}, {"name": "dns", "port": 53, "protocol": "UDP"}]}});
        proxy.services.update("ns".into(), "db".into(), Some(svc.clone()), None);
        let rules = proxy.rules();
        assert!(rules.contains("*filter\n:LITEK8S-SERVICES - [0:0]\n-A LITEK8S-SERVICES -d 10.43.0.11/32 -p tcp -m tcp --dport 5432 -j REJECT\n"), "{rules}");
        assert!(rules.contains("-A LITEK8S-SERVICES -d 10.43.0.11/32 -p udp -m udp --dport 53 -j REJECT\n"), "{rules}");
        assert!(!rules.contains("DNAT"));
        // Ready: routed, no longer rejected.
        let eps = json!({"subsets": [{"addresses": [{"ip": "10.42.0.7"}], "ports": [{"port": 5432}, {"name": "dns", "port": 53, "protocol": "UDP"}]}]});
        proxy.services.update("ns".into(), "db".into(), Some(svc), Some(eps));
        let rules = proxy.rules();
        assert!(rules.contains("--dport 5432 -j DNAT --to-destination 10.42.0.7:5432"), "{rules}");
        assert!(!rules.contains("REJECT"), "{rules}");
        assert!(rules.ends_with("*filter\n:LITEK8S-SERVICES - [0:0]\nCOMMIT\n"), "the filter chain is emptied: {rules}");
    }

    #[test]
    fn lists_load_balancer_ports_once_tcp_only() {
        let proxy = Proxy::default();
        let lb = |ports: serde_json::Value| json!({"spec": {"clusterIP": "10.43.0.30", "type": "LoadBalancer", "ports": ports}});
        proxy.services.update("traefik".into(), "traefik".into(), Some(lb(json!([
            {"name": "web", "port": 80, "protocol": "TCP", "nodePort": 31080},
            {"name": "websecure", "port": 443, "protocol": "TCP", "nodePort": 31443},
            {"name": "dns", "port": 53, "protocol": "UDP", "nodePort": 31053}
        ]))), None);
        // Two on port 80: other/web comes first by namespace and name.
        proxy.services.update("other".into(), "web".into(), Some(lb(json!([{"port": 80, "nodePort": 32080}]))), None);
        assert_eq!(proxy.wanted_lb_ports(), vec![(80, 32080), (443, 31443)]);
        assert_eq!(proxy.wanted_node_ports().len(), 3, "the NodePorts stay (TCP only)");
    }
}
