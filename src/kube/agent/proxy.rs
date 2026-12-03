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

mod transparent;
#[cfg(target_os = "linux")]
pub(crate) use transparent::cleanup as cleanup_peer_node_ports;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::runtime::{ExecSession, PodRuntime};
use crate::integrations::LoadBalancerOwner;
use crate::kube::service::{self, PortKind, has_node_ports, port_number};

/// Connect to `ip:port` from inside the network namespace of the pod with
/// that address (set by the agent).
pub(crate) type InPodDial = Arc<dyn Fn(String, u16) -> futures_util::future::BoxFuture<'static, Option<ExecSession>> + Send + Sync>;

pub(crate) const CHAIN: &str = "LITEK8S-SERVICES";
const LOCAL_EXTERNAL_CHAIN: &str = "LITEK8S-LOCAL-EXTERNAL";
const PROXY_SYNC_DEADLINE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Services {
    entries: BTreeMap<(String, String), (Value, Option<Value>)>,
    owner: LoadBalancerOwner,
    /// Keys to remove if the initial sync on a new connection never mentions them.
    stale: HashSet<(String, String)>,
}

impl Services {
    fn port(&self, listen_port: u16, kind: PortKind) -> Option<(&Value, Option<&Value>, &Value)> {
        self.entries.values().find_map(|(svc, endpoints)| {
            let field = match kind {
                PortKind::NodePort if has_node_ports(svc) => "/nodePort",
                PortKind::LoadBalancer if service::owned_load_balancer(svc, self.owner) => "/port",
                _ => return None,
            };
            let port = svc.pointer("/spec/ports")?.as_array()?.iter()
                .find(|p| matches!(s(p, "/protocol"), "" | "TCP") && port_number(p, field) == Some(listen_port))?;
            Some((svc, endpoints.as_ref(), port))
        })
    }
}

struct PortListener {
    kind: PortKind,
    task: JoinHandle<()>,
    transparent: bool,
}

type Listeners = Mutex<HashMap<u16, PortListener>>;

#[derive(Default)]
struct PodNetworks {
    local: Vec<(u32, u8)>,
    peers: Vec<(u32, u8)>,
    node_destinations: BTreeSet<Ipv4Addr>,
    direct_peers: HashMap<String, Vec<Ipv4Addr>>,
}

#[derive(Default)]
pub(crate) struct Proxy {
    services: Mutex<Services>,
    changed: Notify,
    node: String,
    node_ip: Option<IpAddr>,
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
    affinity: Option<u64>,
    external_local: bool,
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

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

/// Ready backends for one Service port, by its name or number.
fn backends(svc_port: &Value, endpoints: Option<&Value>, node: Option<&str>) -> Vec<Backend> {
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
            if let Some(ip) = addr.get("ip").and_then(Value::as_str).filter(|_| node.is_none_or(|node| s(addr, "/nodeName") == node)) {
                let backend_node = addr.get("nodeName").and_then(Value::as_str).map(str::to_string);
                out.push(Backend { ip: ip.to_string(), port: port as u16, node: backend_node });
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
    pub(crate) fn new(node: String, node_ip: &str) -> Self {
        Self { node, node_ip: node_ip.parse().ok(), ..Self::default() }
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

    /// Replace Pod source networks, peer NodePort destinations, and direct
    /// peer node addresses at the same time as the peer list changes.
    pub(crate) fn replace_peers(&self, peer_list: &[super::overlay::NodePeer]) {
        let mut peers = Vec::new();
        let mut destinations = BTreeSet::new();
        let mut direct_peers: HashMap<String, Vec<Ipv4Addr>> = HashMap::new();
        let valid_ip = |ip: &Ipv4Addr| {
            !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast()
        };
        for peer in peer_list {
            if let Some(net) = ipv4_network(&peer.pod_cidr) && !peers.contains(&net) {
                peers.push(net);
            }
            if peer.name == self.node {
                continue;
            }
            let ips: Vec<Ipv4Addr> = peer.node_ips.iter().copied().filter(valid_ip).collect();
            destinations.extend(ips.iter().copied());
            if peer.via.is_none() && !ips.is_empty() {
                direct_peers.insert(peer.name.clone(), ips);
            }
        }
        let mut networks = self.pod_networks.lock().unwrap();
        if networks.peers != peers || networks.node_destinations != destinations || networks.direct_peers != direct_peers {
            networks.peers = peers;
            networks.node_destinations = destinations;
            networks.direct_peers = direct_peers;
            self.changed.notify_one();
        }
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

    /// The non-loopback, non-pod IPv4 address of this node to preserve as the
    /// source for same-node host traffic.
    fn preserved_host_source(&self, source: IpAddr) -> Option<Ipv4Addr> {
        if !self.local_host_source(source, None) {
            return None;
        }
        let usable = |ip: IpAddr| match ip.to_canonical() {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() && !self.is_pod_network_ip(v4) => Some(v4),
            _ => None,
        };
        usable(source).or_else(|| self.node_ip.and_then(usable))
    }

    /// The WireGuard pod route expects a pod-network source. A host client
    /// can instead use the selected peer's NodePort over the underlay. Its
    /// Local-policy DNAT delivers the connection with the originating node IP.
    fn peer_node_ports(&self, node: &str, port: u16, source: Ipv4Addr, arrived_on: Option<IpAddr>) -> Vec<SocketAddrV4> {
        let Some(peer_ips) = self.pod_networks.lock().unwrap().direct_peers.get(node).cloned() else {
            return Vec::new();
        };
        let local_ips = super::local_ipv4_addresses();
        peer_ips
            .into_iter()
            .filter(|ip| {
                let addr = IpAddr::V4(*ip);
                *ip != source && Some(addr) != self.node_ip && Some(addr) != arrived_on
                    && !local_ips.contains(ip) && !self.is_pod_network_ip(*ip)
            })
            .map(|ip| SocketAddrV4::new(ip, port))
            .collect()
    }

    pub(crate) fn welcome(&self, owner: Option<LoadBalancerOwner>) {
        let mut services = self.services.lock().unwrap();
        // Older servers send SyncDone before the Service snapshot.
        services.stale = if owner.is_some() { services.entries.keys().cloned().collect() } else { HashSet::new() };
        services.owner = owner.unwrap_or_default();
        self.changed.notify_one();
    }

    pub(crate) fn sync_done(&self) {
        let mut services = self.services.lock().unwrap();
        let stale = std::mem::take(&mut services.stale);
        if !stale.is_empty() {
            services.entries.retain(|key, _| !stale.contains(key));
            self.changed.notify_one();
        }
    }

    pub(crate) fn update(&self, namespace: String, name: String, service: Option<Value>, endpoints: Option<Value>) {
        let mut services = self.services.lock().unwrap();
        let key = (namespace, name);
        services.stale.remove(&key);
        match service {
            Some(svc) => services.entries.insert(key, (svc, endpoints)),
            None => services.entries.remove(&key),
        };
        drop(services);
        self.changed.notify_one();
    }

    /// The Services of a namespace, for pods' service environment variables.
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
    fn rules(&self, external_ports: Option<&BTreeMap<u16, PortKind>>) -> String {
        // Flush the external rules as well when a runtime stops using them.
        let mut out = format!("*nat\n:{CHAIN} - [0:0]\n:{LOCAL_EXTERNAL_CHAIN} - [0:0]\n");
        let mut reject = String::new();
        let services = self.services.lock().unwrap();
        for ((ns, name), (svc, eps)) in &services.entries {
            // Pods reach the API server at its own address (what
            // kubernetes.default.svc resolves to) on the Service's port
            // (443, in clients that hardcode https://kubernetes.default.svc).
            // When the API server does not listen there (the node leaves 443
            // to LoadBalancer Services), send that port to the one it does.
            if ns == "default" && name == "kubernetes" {
                for port in svc.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten() {
                    let Some(svc_port) = port.get("port").and_then(Value::as_u64) else { continue };
                    for b in backends(port, eps.as_ref(), None).into_iter().filter(|b| u64::from(b.port) != svc_port) {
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
                let backends = backends(port, eps.as_ref(), None);
                let matching = format!("-d {ip}/32 -p {protocol} -m {protocol} --dport {svc_port}");
                if backends.is_empty() {
                    let _ = writeln!(reject, "-A {CHAIN} {matching} -j REJECT");
                }
                dnat_backends(&mut out, CHAIN, &matching, (ip, svc_port), &backends, affinity_seconds(svc));
            }
        }
        if let Some(bound) = external_ports {
            self.local_external_rules(&mut out, &services, bound);
        }
        out.push_str("COMMIT\n");
        let _ = write!(out, "*filter\n:{CHAIN} - [0:0]\n{reject}COMMIT\n");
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
                        .filter(|backend| backend.ip.parse::<Ipv4Addr>().is_ok())
                        .collect();
                    let matching = format!("-p tcp -m tcp --dport {published}");
                    dnat_backends(out, LOCAL_EXTERNAL_CHAIN, &matching, ("external", u64::from(published)), &backends, affinity_seconds(svc));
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
        let Some((svc, endpoints, port)) = services.port(listen_port, kind) else {
            return PortTarget { backends: Vec::new(), affinity: None, external_local: false };
        };
        let external_local = service::external_traffic_local(svc);
        let local = (external_local && !self.local_traffic_source(source, arrived_on))
            .then_some(self.node.as_str());
        PortTarget {
            backends: backends(port, endpoints, local),
            affinity: affinity_seconds(svc),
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

    fn peer_node_port_rules(&self, cidr: &str, bound: &BTreeSet<u16>) -> String {
        let destinations = self.pod_networks.lock().unwrap().node_destinations.clone();
        let services = self.services.lock().unwrap();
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
    let mut applied = String::new();
    let mut applied_peer_rules = None;
    let mut retry = false;
    loop {
        if retry {
            tokio::select! {
                _ = proxy.changed.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        } else if !applied.is_empty() {
            proxy.changed.notified().await;
        }
        // Debounce: a rollout changes many endpoints at once.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let dev = crate::dev::broker::installed();
        let publish = proxy.publish_lb.load(std::sync::atomic::Ordering::Relaxed);
        let listener_retry = sync_ports(&proxy, false, !dev && publish, cidr.is_some());
        if dev {
            sync_ports(&proxy, true, true, false);
        }
        let mut failures = false;
        let bound = cidr.as_ref().map(|_| {
            proxy.node_ports.lock().unwrap().iter()
                .filter(|(_, listener)| !listener.task.is_finished())
                .map(|(port, listener)| (*port, listener.kind))
                .collect()
        });
        let rules = proxy.rules(bound.as_ref());
        // Reconcile even an empty initial snapshot after a restart. Kernel
        // rules from the previous process can outlive its listeners.
        if rules != applied {
            match rt.apply_service_rules(&rules).await {
                Ok(()) => applied = rules,
                Err(e) => {
                    eprintln!("node-agent: service rules not applied: {e:#}");
                    failures = true;
                }
            }
        }
        if let Some(cidr) = &cidr {
            let ports = proxy.node_ports.lock().unwrap().iter()
                .filter(|(_, listener)| listener.kind == PortKind::NodePort && listener.transparent && !listener.task.is_finished())
                .map(|(port, _)| *port).collect();
            let rules = proxy.peer_node_port_rules(cidr, &ports);
            if applied_peer_rules.as_ref() != Some(&rules) {
                match transparent::apply(&rules).await {
                    Ok(()) => applied_peer_rules = Some(rules),
                    Err(e) => {
                        eprintln!("node-agent: peer NodePort rules not applied: {e:#}");
                        failures = true;
                    }
                }
            }
        }
        let mut pending = proxy.pending_sync.lock().unwrap();
        if failures || listener_retry {
            pending.get_or_insert_with(Instant::now);
        } else {
            *pending = None;
        }
        retry = failures || listener_retry;
    }
}

fn sync_ports(proxy: &Arc<Proxy>, host: bool, publish_lb: bool, bundled: bool) -> bool {
    let wanted = proxy.wanted_ports(publish_lb);
    let mut retry = false;
    let mut listeners = proxy.listeners(host).lock().unwrap();
    listeners.retain(|port, listener| {
        if let Some(want) = wanted.get(port).filter(|_| !listener.task.is_finished()) {
            listener.kind = *want;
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
        slot.insert(PortListener { kind, task, transparent });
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

async fn connect_from(source: Ipv4Addr, destinations: &[SocketAddrV4]) -> Option<TcpStream> {
    // Share the timeout across all addresses so an unreachable peer does
    // not eat the client's entire connect budget before the overlay fallback.
    tokio::time::timeout(Duration::from_secs(1), async {
        for &dest in destinations {
            let socket = tokio::net::TcpSocket::new_v4().ok()?;
            socket.bind(SocketAddrV4::new(source, 0).into()).ok()?;
            if let Ok(stream) = socket.connect(dest.into()).await {
                return Some(stream);
            }
        }
        None
    }).await.ok().flatten()
}

async fn serve_port(proxy: Arc<Proxy>, listener: TcpListener, port: u16, host: bool, bundled: bool) {
    let mut next = 0usize;
    let mut sticky: HashMap<std::net::IpAddr, (Backend, std::time::Instant)> = HashMap::new();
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
        if target.backends.is_empty() {
            continue;
        }
        let remembered = target.affinity.and_then(|secs| {
            sticky
                .get(&peer.ip())
                .filter(|(b, at)| at.elapsed().as_secs() < secs && target.backends.contains(b))
                .map(|(b, _)| b.clone())
        });
        let b = match remembered {
            Some(b) => b,
            None => {
                let b = target.backends[next % target.backends.len()].clone();
                next = next.wrapping_add(1);
                b
            }
        };
        if target.affinity.is_some() {
            sticky.insert(peer.ip(), (b.clone(), std::time::Instant::now()));
        }
        let direct = proxy.direct.load(std::sync::atomic::Ordering::Relaxed);
        let host_route = if bundled && !host && kind == PortKind::NodePort && target.external_local {
            proxy.preserved_host_source(peer.ip()).zip(b.node.as_deref()).map(|(source, node)| {
                let destinations = if node == proxy.node {
                    b.ip.parse::<Ipv4Addr>().ok().map(|ip| SocketAddrV4::new(ip, b.port)).into_iter().collect()
                } else {
                    proxy.peer_node_ports(node, port, source, arrived_on)
                };
                (source, destinations)
            })
        } else {
            None
        };
        let in_pod = proxy.in_pod.get().cloned();
        tokio::spawn(async move {
            let _ = client.set_nodelay(true);
            let connect = async {
                if let Some((source, destinations)) = host_route
                    && let Some(stream) = connect_from(source, &destinations).await
                {
                    return Ok(Ok(stream));
                }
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

    fn test_peer(name: &str, pod_cidr: &str, node_ips: &[Ipv4Addr], via: Option<&str>) -> super::super::overlay::NodePeer {
        super::super::overlay::NodePeer {
            name: name.into(),
            public_key: String::new(),
            endpoint: String::new(),
            pod_cidr: pod_cidr.into(),
            node_ips: node_ips.to_vec(),
            endpoints: Vec::new(),
            via: via.map(str::to_string),
            server: false,
        }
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
    fn local_external_nat_uses_bound_ports_and_ready_local_backends() {
        let proxy = Proxy::new("local".into(), "192.0.2.10");
        proxy.recognize_pod_networks(["10.42.0.0/16"]);
        proxy.replace_peers(&[test_peer("remote", "198.18.0.0/24", &[], None)]);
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
        let handoff = proxy.rules(Some(&bound));
        assert!(!handoff.lines().any(|line| line.starts_with("-A LITEK8S-LOCAL-EXTERNAL -p tcp -m tcp --dport 80 ")));
        assert!(handoff.contains("-A LITEK8S-LOCAL-EXTERNAL -p tcp -m tcp --dport 30080 -j DNAT --to-destination 10.42.1.8:8080"));
        proxy.sync_done();
        assert!(!proxy.rules(Some(&bound)).contains(" -j DNAT "));
    }

    #[test]
    fn local_external_nat_agrees_with_the_listener_when_services_share_a_port() {
        let proxy = Proxy::new("local".into(), "192.0.2.10");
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

    #[tokio::test]
    async fn proxy_startup_reconciles_empty_rules_without_waiting_for_a_service_event() {
        let proxy = Arc::new(Proxy::default());
        let rt = Arc::new(super::super::podcert_e2e::FakeRuntime::default());
        let task = tokio::spawn(run(proxy.clone(), rt.clone()));
        let rules = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(rules) = rt.service_rules.lock().unwrap().first().cloned() {
                    return rules;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await;
        task.abort();
        assert_eq!(rules.unwrap(), proxy.rules(None));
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
        assert_eq!(proxy.wanted_ports(true), node_ports);
        proxy.update("ns".into(), "b".into(), Some(external.clone()), None);
        proxy.sync_done();
        assert_eq!(proxy.namespace_services("ns"), [external]);
        assert_eq!(proxy.wanted_ports(true), node_ports);

        proxy.welcome(Some(LoadBalancerOwner::Bundled));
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

        let proxy = Arc::new(Proxy::new("local".into(), "192.168.77.81"));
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
        let proxy = Proxy::new("local".into(), "192.168.77.81");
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
        proxy.replace_peers(&[test_peer("p1", "198.18.0.0/15", &[], None), test_peer("bad", "not-a-cidr", &[], None)]);
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, [198, 18, 1, 9].into(), None).backends, remote);
        assert!(proxy.port_target(32000, PortKind::NodePort, remote_host, Some(published)).backends.is_empty());
        proxy.replace_peers(&[test_peer("p2", "198.51.100.0/24", &[], None)]);
        assert!(proxy.port_target(32000, PortKind::NodePort, [198, 18, 1, 9].into(), None).backends.is_empty());
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, [198, 51, 100, 9].into(), None).backends, remote);
        assert_eq!(proxy.port_target(32000, PortKind::NodePort, [10, 42, 1, 9].into(), None).backends, remote);
        assert!(proxy.port_target(32000, PortKind::NodePort, lan, Some(published)).backends.is_empty());
        assert_eq!(proxy.health_check(32001).0, 0);
        assert_eq!(proxy.wanted_ports(true), BTreeMap::from([(32000, PortKind::NodePort), (32001, PortKind::HealthCheck)]));
    }

    #[test]
    fn bundled_bridge_redirects_only_pod_traffic_to_current_local_policy_node_ports() {
        let proxy = Proxy::new("local".into(), "192.168.77.81");
        let cidr = "10.42.1.0/24";
        let internal = Ipv4Addr::new(192, 168, 77, 90);
        let external = Ipv4Addr::new(203, 0, 113, 9);
        proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[internal, external], None)]);
        assert!(!proxy.local_traffic_source(internal.into(), None));
        let mut service = json!({"spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local",
            "healthCheckNodePort":32001, "ports":[{"port":80, "nodePort":32000, "protocol":"TCP"},
            {"port":53, "nodePort":32002, "protocol":"UDP"}]}});
        proxy.update("ns".into(), "front".into(), Some(service.clone()), None);
        assert!(!proxy.peer_node_port_rules(cidr, &BTreeSet::new()).contains(" -j TPROXY "));
        let bound = BTreeSet::from([32000, 32001, 32002]);
        let rules = proxy.peer_node_port_rules(cidr, &bound);
        for ip in [internal, external] {
            assert!(rules.contains(&format!(
                "-i litek8s0 -s 10.42.1.0/24 -d {ip}/32 -p tcp -m tcp --dport 32000 -j TPROXY --tproxy-mark 0x40000000/0x40000000 --on-port 32000"
            )), "{rules}");
        }
        assert!(!rules.contains("32001") && !rules.contains("32002"), "{rules}");
        assert!(!proxy.rules(None).contains("32000"));
        proxy.replace_peers(&[test_peer("remote", "10.42.2.0/24", &[external], None)]);
        let rules = proxy.peer_node_port_rules(cidr, &bound);
        assert!(!rules.contains(&internal.to_string()) && rules.contains(&external.to_string()), "{rules}");
        service["spec"]["externalTrafficPolicy"] = json!("Cluster");
        proxy.update("ns".into(), "front".into(), Some(service), None);
        assert!(!proxy.peer_node_port_rules(cidr, &bound).contains("32000"));
    }

    #[tokio::test]
    async fn node_port_bind_conflict_is_retried_without_claiming_the_port() {
        let occupied = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
        let port = occupied.local_addr().unwrap().port();
        let proxy = Arc::new(Proxy::new("local".into(), "192.168.77.81"));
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
    fn same_node_host_traffic_can_use_only_a_direct_peers_node_port() {
        let source = Ipv4Addr::new(192, 168, 77, 82);
        let internal = Ipv4Addr::new(192, 168, 77, 81);
        let external = Ipv4Addr::new(203, 0, 113, 81);
        let proxy = Proxy::new("lk2".into(), &source.to_string());
        proxy.recognize_pod_networks(["10.42.0.0/16"]);
        proxy.replace_peers(&[
            test_peer("lk1", "10.42.0.0/24", &[internal, external, source, Ipv4Addr::new(10, 42, 0, 1)], None),
            test_peer("lk3", "10.42.2.0/24", &[Ipv4Addr::new(192, 168, 77, 83)], Some("lk1")),
        ]);

        assert_eq!(proxy.preserved_host_source(source.into()), Some(source));
        assert_eq!(proxy.preserved_host_source(Ipv4Addr::LOCALHOST.into()), Some(source));
        assert_eq!(proxy.preserved_host_source([10, 42, 1, 9].into()), None);
        assert_eq!(proxy.preserved_host_source(internal.into()), None);
        assert_eq!(proxy.peer_node_ports("lk1", 30000, source, Some(source.into())), [
            SocketAddrV4::new(internal, 30000),
            SocketAddrV4::new(external, 30000),
        ]);
        assert!(proxy.peer_node_ports("lk3", 30000, source, None).is_empty());
        proxy.replace_peers(&[]);
        assert!(proxy.peer_node_ports("lk1", 30000, source, None).is_empty());
    }

    #[tokio::test]
    async fn source_bound_dial_delivers_the_configured_source_to_the_listener() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let std::net::SocketAddr::V4(dest) = listener.local_addr().unwrap() else { unreachable!() };

        // A requested source that cannot be bound must not accidentally
        // connect to the peer with the kernel's default source.
        assert!(connect_from([192, 0, 2, 5].into(), &[dest]).await.is_none());
        let source = Ipv4Addr::LOCALHOST;
        let client = connect_from(source, &[dest]).await.unwrap();
        let (_, observed) = listener.accept().await.unwrap();
        assert_eq!(observed, client.local_addr().unwrap());
        assert_eq!(observed.ip(), IpAddr::V4(source));
    }

    async fn connect_local_node_port(proxy: &Arc<Proxy>, backend_port: u16, backend_node: &str) -> (TcpStream, tokio::task::AbortHandle) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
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
                "addresses": [{"ip": "127.0.0.1", "nodeName": backend_node}],
                "ports": [{"port": backend_port}]
            }]})),
        );
        let task = tokio::spawn(serve_port(proxy.clone(), listener, addr.port(), false, true));
        let abort = task.abort_handle();
        proxy.node_ports.lock().unwrap().insert(addr.port(), PortListener {
            kind: PortKind::NodePort,
            task,
            transparent: false,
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
            if let Some(probe) = connect_from(candidate, &[dest]).await {
                let (_, peer) = backend.accept().await.unwrap();
                assert_eq!(peer, probe.local_addr().unwrap());
                usable_source = Some(candidate);
                break;
            }
        }
        let Some(source) = usable_source else { return };
        let proxy = Arc::new(Proxy::new("local".into(), &source.to_string()));
        let (_client, task) = connect_local_node_port(&proxy, dest.port(), "local").await;
        let (_, peer) = tokio::time::timeout(Duration::from_secs(3), backend.accept()).await.unwrap().unwrap();
        task.abort();
        assert_eq!(peer.ip(), IpAddr::V4(source));
    }

    #[tokio::test]
    async fn serve_port_falls_back_to_overlay_when_peer_node_port_is_unreachable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let backend_port = backend.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = backend.accept().await.unwrap();
            stream.write_all(b"overlay-ok").await.unwrap();
        });

        let proxy = Arc::new(Proxy::new("lk2".into(), "192.0.2.5"));
        proxy.replace_peers(&[test_peer("lk1", "10.42.0.0/24", &[Ipv4Addr::new(198, 51, 100, 1)], None)]);
        let (mut client, task) = connect_local_node_port(&proxy, backend_port, "lk1").await;
        let mut body = String::new();
        tokio::time::timeout(Duration::from_secs(3), client.read_to_string(&mut body)).await.unwrap().unwrap();
        task.abort();
        assert_eq!(body, "overlay-ok");
    }
}
