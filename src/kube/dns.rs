//! Cluster DNS, answered from the object store (what CoreDNS does in k3s).
//!
//! - `<service>.<ns>.svc.cluster.local`: the ClusterIP (each node's service
//!   proxy routes it), or the ready pod IPs for a headless Service.
//! - `<pod>.<service>.<ns>.svc.cluster.local` (StatefulSet pods, `hostname`
//!   plus `subdomain`) and `<a-b-c-d>.<ns>.pod.cluster.local`.
//! - SRV `_<port>._<proto>.<service>.<ns>.svc.cluster.local`, PTR for service
//!   and pod addresses, a CNAME for ExternalName Services; UDP and TCP.
//! - Everything else is forwarded to the host's resolver.
//!
//! Pods reach it through the node agent's sandbox (`--dns`); Docker's
//! embedded resolver forwards to it whatever it cannot answer itself.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;
use tokio::net::{TcpListener, UdpSocket};

use super::ip::{Cidr, pod_ips, service_ips};
use super::controllers::util;
use super::server::ApiState;
use super::service::{endpoint_port, port_number, port_protocol, same_protocol};

pub const DOMAIN: &str = "cluster.local";
const TTL: u32 = 5;
const TYPE_A: u16 = 1;
const CLASS_IN: u16 = 1;

/// Answers some clients get before cluster names and the upstream
/// resolver (Docker containers' names on their networks, see
/// `crate::docker::network::DnsTable`): `None` passes.
pub type ExtraResolver = Box<dyn Fn(std::net::IpAddr, &str) -> Option<Vec<Ipv4Addr>> + Send + Sync>;

static EXTRA_RESOLVER: std::sync::OnceLock<ExtraResolver> = std::sync::OnceLock::new();

pub fn set_extra_resolver(r: ExtraResolver) {
    let _ = EXTRA_RESOLVER.set(r);
}

pub enum Listen {
    Default,
    Address(SocketAddr),
    Disabled,
}

pub(super) async fn bind(
    listen: Listen,
    run_node: bool,
    fallback: impl FnOnce() -> Option<IpAddr>,
) -> Result<Option<(UdpSocket, Option<TcpListener>)>> {
    let addr = match listen {
        Listen::Disabled => return Ok(None),
        Listen::Address(addr) => return bind_at(addr, !run_node, false).await.map(Some),
        Listen::Default => SocketAddr::from(([0, 0, 0, 0], 53)),
    };
    bind_default(addr, run_node, fallback).await.map(Some)
}

async fn bind_default(
    addr: SocketAddr,
    run_node: bool,
    fallback: impl FnOnce() -> Option<IpAddr>,
) -> Result<(UdpSocket, Option<TcpListener>)> {
    // A resolver stub on loopback can prevent the wildcard bind. On a
    // dedicated server both protocols must use the address sent to workers.
    match bind_at(addr, !run_node, run_node).await {
        Ok(listeners) => Ok(listeners),
        Err(wildcard_error) => {
            let Some(ip) = fallback() else { return Err(wildcard_error) };
            bind_at(SocketAddr::new(ip, addr.port()), !run_node, false)
                .await
                .with_context(|| format!("fallback after default bind failed ({wildcard_error:#})"))
        }
    }
}

async fn bind_at(
    addr: SocketAddr,
    require_tcp: bool,
    loopback_tcp_fallback: bool,
) -> Result<(UdpSocket, Option<TcpListener>)> {
    let udp = UdpSocket::bind(addr).await.with_context(|| format!("cannot listen on udp {addr}"))?;
    let addr = udp.local_addr()?;
    let mut tcp = TcpListener::bind(addr).await;
    // macOS's mDNSResponder can occupy tcp *:53 while VM-backed Docker
    // forwards pod traffic to a more specific loopback listener.
    if tcp.is_err() && loopback_tcp_fallback {
        tcp = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], addr.port()))).await;
    }
    match tcp.with_context(|| format!("cannot listen on tcp {addr}")) {
        Ok(tcp) => Ok((udp, Some(tcp))),
        Err(error) if require_tcp => Err(error),
        Err(error) => {
            eprintln!("apiserver: cluster DNS over TCP disabled: {error:#}");
            Ok((udp, None))
        }
    }
}

pub async fn serve(api: Arc<ApiState>, socket: UdpSocket) {
    serve_udp(api, socket, false).await
}

pub(super) async fn serve_restricted(api: Arc<ApiState>, socket: UdpSocket) {
    serve_udp(api, socket, true).await
}

async fn serve_udp(api: Arc<ApiState>, socket: UdpSocket, restricted: bool) {
    let socket = Arc::new(socket);
    // Bound tasks and open upstream sockets even when all resolvers stall.
    let slots = Arc::new(tokio::sync::Semaphore::new(256));
    let mut buf = vec![0u8; 1500];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut buf).await else { continue };
        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
        let query = buf[..n].to_vec();
        let (api, socket) = (api.clone(), socket.clone());
        tokio::spawn(async move {
            let _slot = slot;
            if let Some(mut reply) = answer(&api, &query, peer.ip(), restricted).await {
                if reply.len() > 65_507 {
                    let Some((_, _, end)) = parse_question(&query) else { return };
                    reply.truncate(end);
                    reply[2] |= 0x02;
                    reply[6..12].fill(0);
                }
                let _ = socket.send_to(&reply, peer).await;
            }
        });
    }
}

/// DNS over TCP (length-prefixed messages) on the same address.
pub async fn serve_tcp(api: Arc<ApiState>, listener: TcpListener) {
    serve_tcp_view(api, listener, false).await
}

pub(super) async fn serve_restricted_tcp(api: Arc<ApiState>, listener: TcpListener) {
    serve_tcp_view(api, listener, true).await
}

async fn serve_tcp_view(api: Arc<ApiState>, listener: TcpListener, restricted: bool) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let slots = Arc::new(tokio::sync::Semaphore::new(128));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else { return };
        let Ok((mut conn, peer)) = listener.accept().await else { continue };
        let api = api.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let idle = Duration::from_secs(30);
            loop {
                let mut len = [0u8; 2];
                if !matches!(tokio::time::timeout(idle, conn.read_exact(&mut len)).await, Ok(Ok(_))) {
                    return;
                }
                let mut query = vec![0u8; u16::from_be_bytes(len) as usize];
                if !matches!(tokio::time::timeout(idle, conn.read_exact(&mut query)).await, Ok(Ok(_))) {
                    return;
                }
                let Some(reply) = answer(&api, &query, peer.ip(), restricted).await else { return };
                let mut out = (reply.len() as u16).to_be_bytes().to_vec();
                out.extend_from_slice(&reply);
                if !matches!(tokio::time::timeout(idle, conn.write_all(&out)).await, Ok(Ok(_))) {
                    return;
                }
            }
        });
    }
}

async fn answer(api: &ApiState, query: &[u8], client: IpAddr, restricted: bool) -> Option<Vec<u8>> {
    let (name, qtype, end) = parse_question(query)?;
    if query[2] & 0x80 != 0 { return None; }
    if restricted {
        // This separate listener cannot fall through to Docker or the host
        // resolver, even if the peer has no current assignment. No cache:
        // revocation takes effect on the next query.
        let records = if (name.ends_with(".svc.cluster.local") || name.ends_with(".pod.cluster.local"))
            && let Some(gateway) = api.egress.get()
            && gateway.allows_dns(api, client, &name).await
        {
            resolve(api, &name, qtype).filter(|records| records.iter().all(|r| matches!(r, Record::A(_))))
        } else {
            None
        };
        let mut reply = build_reply(query, end, qtype, records);
        reply[3] &= !0x80; // No recursive service.
        return Some(reply);
    }
    if let Some(answers) = EXTRA_RESOLVER.get().and_then(|r| r(client, &name)) {
        // A name known here: its addresses for A (and ANY), no records for
        // other types (AAAA), never NXDOMAIN.
        let records = if matches!(qtype, TYPE_A | TYPE_ANY) { answers.into_iter().map(Record::A).collect() } else { Vec::new() };
        return Some(build_reply(query, end, qtype, Some(records)));
    }
    if name.strip_suffix(DOMAIN).is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
        || reverse_ip(&name).is_some_and(|ip| reverse_ours(api, ip)) {
        let records = resolve(api, &name, qtype);
        Some(build_reply(query, end, qtype, records))
    } else {
        // Read per query: the host's resolver can change (DHCP in the dev
        // VM finishes after the API server starts, VPNs).
        let conf = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
        for upstream in upstream_resolvers(&conf) {
            if let Some(reply) = forward(query, end, upstream).await {
                return Some(reply);
            }
        }
        None
    }
}

/// The host's nameservers (loopback stubs left out), IPv4 first, or a
/// public resolver when none is left. Each is tried in turn: the first one
/// can be unreachable from here (an IPv6 address first in the list, as on
/// some cloud images, or a resolver that is down).
fn upstream_resolvers(conf: &str) -> Vec<SocketAddr> {
    let mut ips: Vec<std::net::IpAddr> = conf
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|ip| ip.trim().parse::<std::net::IpAddr>().ok())
        .filter(|ip| !ip.is_loopback())
        .collect();
    ips.sort_by_key(|ip| ip.is_ipv6());
    if ips.is_empty() {
        ips.push(std::net::IpAddr::from([1, 1, 1, 1]));
    }
    ips.into_iter().map(|ip| SocketAddr::new(ip, 53)).collect()
}

async fn forward(query: &[u8], end: usize, upstream: SocketAddr) -> Option<Vec<u8>> {
    let local: SocketAddr = if upstream.is_ipv6() { (Ipv6Addr::UNSPECIFIED, 0).into() } else { (Ipv4Addr::UNSPECIFIED, 0).into() };
    let socket = UdpSocket::bind(local).await.ok()?;
    socket.connect(upstream).await.ok()?;
    socket.send(query).await.ok()?;
    let mut buf = vec![0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let n = tokio::time::timeout_at(deadline, socket.recv(&mut buf)).await.ok()?.ok()?;
        // The connected socket fixes the peer. Also bind the answer to this
        // transaction, opcode, question name, type and class.
        if n >= end && buf[..2] == query[..2] && buf[2] & 0xf8 == (0x80 | (query[2] & 0x78))
            && buf[4..6] == [0, 1] && buf[12..end - 4].eq_ignore_ascii_case(&query[12..end - 4])
            && buf[end - 4..end] == query[end - 4..end]
        {
            buf.truncate(n);
            return Some(buf);
        }
    }
}

/// (lowercased name without the trailing dot, qtype, offset after the question)
fn parse_question(packet: &[u8]) -> Option<(String, u16, usize)> {
    if packet.len() < 12 || u16::from_be_bytes([packet[4], packet[5]]) != 1 {
        return None;
    }
    let mut pos = 12;
    let mut labels = Vec::new();
    loop {
        let len = *packet.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        if len & 0xc0 != 0 || pos + len - 12 >= 255 {
            return None;
        }
        labels.push(String::from_utf8_lossy(packet.get(pos..pos + len)?).to_ascii_lowercase());
        pos += len;
    }
    let question = packet.get(pos..pos + 4)?;
    let qtype = u16::from_be_bytes([question[0], question[1]]);
    Some((labels.join("."), qtype, pos + 4))
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Record {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Cname(String),
    Srv { port: u16, target: String },
    Ptr(String),
}

const TYPE_CNAME: u16 = 5;
const TYPE_AAAA: u16 = 28;
const TYPE_PTR: u16 = 12;
const TYPE_SRV: u16 = 33;
const TYPE_ANY: u16 = 255;

impl From<IpAddr> for Record {
    fn from(ip: IpAddr) -> Self {
        match ip {
            IpAddr::V4(ip) => Self::A(ip),
            IpAddr::V6(ip) => Self::Aaaa(ip),
        }
    }
}

fn reverse_ip(name: &str) -> Option<IpAddr> {
    if let Some(rev) = name.strip_suffix(".in-addr.arpa") {
        return rev.split('.').rev().collect::<Vec<_>>().join(".").parse().ok();
    }
    let rev = name.strip_suffix(".ip6.arpa")?;
    let mut digits = rev.split('.').rev();
    let mut number = 0u128;
    for _ in 0..32 {
        let d = digits.next()?.as_bytes();
        if d.len() != 1 { return None; }
        number = (number << 4) | u128::from(char::from(d[0]).to_digit(16)?);
    }
    digits.next().is_none().then(|| Ipv6Addr::from(number).into())
}

/// Reverse lookups this server answers: service and pod addresses.
fn reverse_ours(api: &ApiState, ip: IpAddr) -> bool {
    let network = api.cluster_network();
    network.service_cidrs().into_iter()
        .chain(std::iter::once(network.cluster_cidr.as_str()))
        .chain(network.cluster_cidr_v6.as_deref())
        .filter_map(|cidr| cidr.parse::<Cidr>().ok())
        .any(|range| range.contains(ip))
}

fn dashed_ip(ip: IpAddr) -> String {
    ip.to_string().replace(['.', ':'], "-")
}

fn fqdn(parts: &[&str]) -> String {
    format!("{}.{DOMAIN}", parts.join("."))
}

/// The records of `name` for `qtype`; `None` is NXDOMAIN, an empty list a
/// name that exists without records of that type.
fn resolve(api: &ApiState, name: &str, qtype: u16) -> Option<Vec<Record>> {
    if let Some(ip) = reverse_ip(name) {
        return reverse(api, ip).map(|n| if matches!(qtype, TYPE_PTR | TYPE_ANY) { vec![Record::Ptr(n)] } else { Vec::new() });
    }
    let all = records(api, name, qtype)?;
    // A CNAME answers every type; otherwise only matching records.
    if let Some(c) = all.iter().find(|r| matches!(r, Record::Cname(_))) {
        return Some(vec![c.clone()]);
    }
    Some(
        all.into_iter()
            .filter(|r| {
                qtype == TYPE_ANY
                    || matches!((r, qtype), (Record::A(_), TYPE_A) | (Record::Aaaa(_), TYPE_AAAA) | (Record::Srv { .. }, TYPE_SRV) | (Record::Ptr(_), TYPE_PTR))
            })
            .collect(),
    )
}

/// The name a service or pod address has.
fn reverse(api: &ApiState, ip: IpAddr) -> Option<String> {
    let (services, _) = api.store().list("", "services", None);
    if let Some(svc) = services.iter().find(|s| service_ips(s).any(|addr| addr == ip)) {
        let (ns, name) = util::ns_name(svc);
        return Some(fqdn(&[&name, &ns, "svc"]));
    }
    let (eps, _) = api.store().list("", "endpoints", None);
    for ep in &eps {
        let (ns, svc) = util::ns_name(ep);
        for a in ep.get("subsets").and_then(Value::as_array).into_iter().flatten().flat_map(|s| array(s, "/addresses")) {
            if a.get("ip").and_then(Value::as_str).and_then(|s| s.parse::<IpAddr>().ok()) == Some(ip) {
                if let Some(h) = a.get("hostname").and_then(Value::as_str) {
                    return Some(fqdn(&[h, &svc, &ns, "svc"]));
                }
            }
        }
    }
    let (pods, _) = api.store().list("", "pods", None);
    pods.iter()
        .find(|p| pod_ips(p).any(|address| address == ip))
        .map(|p| fqdn(&[&dashed_ip(ip), util::s(p, "/metadata/namespace"), "pod"]))
}

/// Only look up the endpoint data needed by this question.
fn records(api: &ApiState, name: &str, qtype: u16) -> Option<Vec<Record>> {
    let rest = name.strip_suffix(DOMAIN)?.trim_end_matches('.');
    let parts: Vec<&str> = rest.split('.').collect();
    match parts.as_slice() {
        [port, proto, svc, ns, "svc"] if port.starts_with('_') && proto.starts_with('_') => {
            let service = api.get_object("", "services", ns, svc)?;
            let slices = headless_slices(api, &service, ns, svc);
            let named = srv_records(api, &service, &slices, Some((&port[1..], &proto[1..])));
            (!named.is_empty()).then_some(named)
        }
        [svc, ns, "svc"] => {
            let service = api.get_object("", "services", ns, svc)?;
            if util::s(&service, "/spec/type") == "ExternalName" {
                return Some(vec![Record::Cname(util::s(&service, "/spec/externalName").trim_end_matches('.').to_string())]);
            }
            if !matches!(qtype, TYPE_A | TYPE_AAAA | TYPE_SRV | TYPE_ANY) {
                return Some(Vec::new());
            }
            let slices = headless_slices(api, &service, ns, svc);
            let mut out = Vec::new();
            if qtype != TYPE_SRV {
                if util::s(&service, "/spec/clusterIP") == "None" {
                    out.extend(endpoint_ips(api, ns, svc, &slices, None).into_iter().map(Record::from));
                } else {
                    out.extend(service_ips(&service).map(Record::from));
                }
            }
            if matches!(qtype, TYPE_SRV | TYPE_ANY) {
                out.extend(srv_records(api, &service, &slices, None));
            }
            Some(out)
        }
        [host, svc, ns, "svc"] => {
            api.get_object("", "services", ns, svc)?;
            let slices = api.store().service_slices(ns, svc);
            let ips = endpoint_ips(api, ns, svc, &slices, Some(host));
            // Endpoint readiness (including publishNotReadyAddresses) and
            // membership are decided by the publisher, not by Pod subdomain.
            (!ips.is_empty()).then(|| ips.into_iter().map(Record::from).collect())
        }
        [dashed, _ns, "pod"] => dashed.replace('-', ".").parse().ok().map(|ip| vec![Record::A(ip)])
            .or_else(|| dashed.replace('-', ":").parse().ok().map(|ip| vec![Record::Aaaa(ip)])),
        [_, "svc"] | ["svc"] | [_, "pod"] | ["pod"] | [] => Some(Vec::new()),
        _ => None,
    }
}

fn headless_slices(api: &ApiState, service: &Value, ns: &str, svc: &str) -> Vec<Value> {
    if util::s(service, "/spec/clusterIP") == "None" {
        api.store().service_slices(ns, svc)
    } else {
        Vec::new()
    }
}

fn srv_records(api: &ApiState, service: &Value, slices: &[Value], named: Option<(&str, &str)>) -> Vec<Record> {
    let (ns, svc) = util::ns_name(service);
    let headless = util::s(service, "/spec/clusterIP") == "None";
    let ports = array(service, "/spec/ports");
    let matches_query = |port: &&Value| {
        let name = util::s(port, "/name");
        !name.is_empty() && named.is_none_or(|(n, proto)| n == name && port_protocol(port).eq_ignore_ascii_case(proto))
    };
    let mut out = Vec::new();
    if !headless {
        for port in ports.iter().filter(matches_query) {
            if let Some(port) = port_number(port, "/port") {
                out.push(Record::Srv { port, target: fqdn(&[&svc, &ns, "svc"]) });
            }
        }
    } else if !slices.is_empty() {
        let selectorless = service.pointer("/spec/selector").and_then(Value::as_object).is_none_or(|s| s.is_empty());
        for slice in slices {
            for published in array(slice, "/ports").iter().filter(matches_query) {
                // Manual slices can advertise additional named ports. Honor
                // the Service protocol for names it explicitly declares.
                let declared = ports.iter().find(|p| util::s(p, "/name") == util::s(published, "/name"));
                if !declared.map_or(selectorless, |p| same_protocol(p, published)) {
                    continue;
                }
                let Some(port) = port_number(published, "/port") else { continue };
                for endpoint in ready_slice_endpoints(slice) {
                    for ip in slice_ips(endpoint) {
                        let host = endpoint["hostname"].as_str().map(str::to_string).unwrap_or_else(|| dashed_ip(ip));
                        out.push(Record::Srv { port, target: fqdn(&[&host, &svc, &ns, "svc"]) });
                    }
                }
            }
        }
    } else if let Some(ep) = api.get_object("", "endpoints", &ns, &svc) {
        for port in ports.iter().filter(matches_query) {
            for subset in array(&ep, "/subsets") {
                let Some(port) = endpoint_port(subset, port) else { continue };
                for address in array(subset, "/addresses") {
                    let host = address["hostname"].as_str().map(str::to_string)
                        .unwrap_or_else(|| util::s(address, "/ip").replace(['.', ':'], "-"));
                    out.push(Record::Srv { port, target: fqdn(&[&host, &svc, &ns, "svc"]) });
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn array<'a>(obj: &'a Value, path: &str) -> &'a [Value] {
    obj.pointer(path).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn ready_slice_endpoints(slice: &Value) -> impl Iterator<Item = &Value> {
    array(slice, "/endpoints").iter().filter(|ep| ep.pointer("/conditions/ready").and_then(Value::as_bool).unwrap_or(true))
}

pub(super) fn slice_ips(endpoint: &Value) -> impl Iterator<Item = IpAddr> {
    array(endpoint, "/addresses").iter().filter_map(|a| a.as_str()?.parse().ok())
}

/// Ready addresses of a Service's Endpoints, optionally for one hostname.
fn endpoint_ips(api: &ApiState, ns: &str, svc: &str, slices: &[Value], host: Option<&str>) -> Vec<IpAddr> {
    if !slices.is_empty() {
        let mut ips: Vec<_> = slices.iter().flat_map(ready_slice_endpoints).flat_map(|ep| {
            slice_ips(ep).filter(move |ip| host.is_none_or(|h| {
                ep["hostname"].as_str() == Some(h) || util::s(ep, "/targetRef/name") == h || dashed_ip(*ip) == h
            }))
        }).collect();
        ips.sort_unstable();
        ips.dedup();
        return ips;
    }
    let Some(ep) = api.get_object("", "endpoints", ns, svc) else { return Vec::new() };
    ep.get("subsets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|s| array(s, "/addresses"))
        .filter(|a| {
            host.is_none_or(|h| {
                a.get("hostname").and_then(Value::as_str) == Some(h)
                    || a.pointer("/targetRef/name").and_then(Value::as_str) == Some(h)
            })
        })
        .filter_map(|a| a.get("ip").and_then(Value::as_str).and_then(|ip| ip.parse().ok()))
        .collect()
}

fn encode_name(out: &mut Vec<u8>, name: &str) {
    for label in name.split('.').filter(|l| !l.is_empty()) {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

fn build_reply(query: &[u8], question_end: usize, _qtype: u16, answers: Option<Vec<Record>>) -> Vec<u8> {
    let mut out = Vec::with_capacity(question_end + 64);
    out.extend_from_slice(&query[0..2]);
    let rd = query[2] & 0x01;
    let rcode = if answers.is_none() { 3 } else { 0 };
    out.push(0x84 | rd); // QR, AA, RD copied
    out.push(0x80 | rcode); // RA
    let records = answers.unwrap_or_default();
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(records.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&query[12..question_end]);
    for (index, r) in records.into_iter().enumerate() {
        out.extend_from_slice(&[0xc0, 0x0c]);
        let (rtype, data) = match r {
            Record::A(ip) => (TYPE_A, ip.octets().to_vec()),
            Record::Aaaa(ip) => (TYPE_AAAA, ip.octets().to_vec()),
            Record::Cname(n) => {
                let mut d = Vec::new();
                encode_name(&mut d, &n);
                (TYPE_CNAME, d)
            }
            Record::Ptr(n) => {
                let mut d = Vec::new();
                encode_name(&mut d, &n);
                (TYPE_PTR, d)
            }
            Record::Srv { port, target } => {
                let mut d = vec![0, 0, 0, 100];
                d.extend_from_slice(&port.to_be_bytes());
                encode_name(&mut d, &target);
                (TYPE_SRV, d)
            }
        };
        // Keep the TCP length prefix representable, even with thousands of
        // addresses. Truncate only between whole resource records.
        if out.len() + 10 + data.len() > u16::MAX as usize {
            out.truncate(out.len() - 2);
            out[2] |= 0x02;
            out[6..8].copy_from_slice(&(index as u16).to_be_bytes());
            break;
        }
        out.extend_from_slice(&rtype.to_be_bytes());
        out.extend_from_slice(&CLASS_IN.to_be_bytes());
        out.extend_from_slice(&TTL.to_be_bytes());
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(&data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dedicated_dns_recovers_from_wildcard_bind_conflicts() {
        let stub_addr = SocketAddr::from(([127, 0, 0, 53], 0));
        // A conflict on either protocol must select the same fallback for both.
        let check_fallback = |port| async move {
            let wildcard = SocketAddr::from(([0, 0, 0, 0], port));
            let expected = SocketAddr::from(([127, 0, 0, 1], port));
            let (udp, tcp) = bind_default(wildcard, false, || Some(expected.ip())).await.unwrap();
            assert_eq!(udp.local_addr().unwrap(), expected);
            assert_eq!(tcp.unwrap().local_addr().unwrap(), expected);
        };
        let udp_stub = UdpSocket::bind(stub_addr).await.unwrap();
        check_fallback(udp_stub.local_addr().unwrap().port()).await;
        drop(udp_stub);
        let tcp_stub = TcpListener::bind(stub_addr).await.unwrap();
        let addr = tcp_stub.local_addr().unwrap();
        check_fallback(addr.port()).await;

        let error = bind(Listen::Address(addr), false, || panic!("explicit DNS must not retry"))
            .await.unwrap_err();
        assert!(error.to_string().contains(&format!("cannot listen on tcp {addr}")), "{error:#}");
        // The failed pair released its UDP socket.
        UdpSocket::bind(addr).await.unwrap();
    }

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&CLASS_IN.to_be_bytes());
        q
    }

    #[tokio::test]
    async fn restricted_egress_dns_never_recurses_or_defaults_to_the_cluster_view() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        for name in ["external.example", "kubernetes.default.svc.cluster.local", "1.0.0.127.in-addr.arpa"] {
            let reply = answer(&api, &query(name, TYPE_A), "10.42.0.2".parse().unwrap(), true).await.unwrap();
            assert_eq!(reply[3], 3); // NXDOMAIN, no RA
            assert_eq!(&reply[6..8], &[0, 0]);
        }
    }

    #[test]
    fn upstreams_skip_loopback_and_put_ipv4_first() {
        let conf = "nameserver 2a01:4ff:ff00::add:2\nnameserver 127.0.0.53\nnameserver 185.12.64.2\nsearch .\n";
        let got: Vec<String> = upstream_resolvers(conf).iter().map(|a| a.to_string()).collect();
        assert_eq!(got, ["185.12.64.2:53", "[2a01:4ff:ff00::add:2]:53"]);
        assert_eq!(upstream_resolvers("nameserver 127.0.0.53\n"), [SocketAddr::from(([1, 1, 1, 1], 53))]);
    }

    #[test]
    fn service_names_starting_with_a_digit_resolve_to_their_cluster_ip() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let service = api.create_object("", "services", Some("default"), serde_json::json!({
            "metadata": {"name": "1gateway"}, "spec": {"ports": [{"port": 443}]},
        }))?;
        let ip = util::s(&service, "/spec/clusterIP").parse()?;
        assert_eq!(resolve(&api, "1gateway.default.svc.cluster.local", TYPE_A), Some(vec![Record::A(ip)]));
        Ok(())
    }

    #[test]
    fn dual_stack_dns_answers_vips_and_headless_slices_by_query_type() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        let vip = api.create_object("", "services", Some("default"), serde_json::json!({
            "metadata": {"name": "vip"}, "spec": {"ports": [{"port": 80}], "ipFamilyPolicy": "RequireDualStack"},
        })).unwrap();
        let a: Ipv4Addr = vip["spec"]["clusterIPs"][0].as_str().unwrap().parse().unwrap();
        let aaaa: Ipv6Addr = vip["spec"]["clusterIPs"][1].as_str().unwrap().parse().unwrap();
        let name = "vip.default.svc.cluster.local";
        assert_eq!(resolve(&api, name, TYPE_A), Some(vec![Record::A(a)]));
        assert_eq!(resolve(&api, name, TYPE_AAAA), Some(vec![Record::Aaaa(aaaa)]));
        let q = query(name, TYPE_AAAA);
        let answer = build_reply(&q, q.len(), TYPE_AAAA, resolve(&api, name, TYPE_AAAA));
        assert!(answer.ends_with(&aaaa.octets()));

        let ip = "fd42::2";
        api.create_object("", "services", Some("default"), serde_json::json!({
            "metadata": {"name": "headless"}, "spec": {"clusterIP": "None"},
        })).unwrap();
        api.create_object("discovery.k8s.io", "endpointslices", Some("default"), serde_json::json!({
            "metadata": {"name": "headless-v6", "labels": {"kubernetes.io/service-name": "headless"}},
            "addressType": "IPv6",
            "endpoints": [
                {"addresses": [ip], "hostname": "web", "conditions": {"ready": true}},
                {"addresses": ["fd42::3"], "conditions": {"ready": false}},
            ],
        })).unwrap();
        for name in ["headless.default.svc.cluster.local", "web.headless.default.svc.cluster.local"] {
            assert_eq!(resolve(&api, name, TYPE_AAAA), Some(vec![Record::Aaaa(ip.parse().unwrap())]));
            assert_eq!(resolve(&api, name, TYPE_A), Some(vec![]));
        }
        let reverse = format!("{:032x}", u128::from(aaaa)).chars().rev().map(|c| c.to_string()).collect::<Vec<_>>().join(".") + ".ip6.arpa";
        assert_eq!(reverse_ip(&reverse), Some(aaaa.into()));
        assert_eq!(resolve(&api, &reverse, TYPE_PTR), Some(vec![Record::Ptr("vip.default.svc.cluster.local".into())]));
    }

    #[test]
    fn selectorless_headless_srv_uses_each_slices_own_ready_addresses_and_ports() -> anyhow::Result<()> {
        use serde_json::json;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for (svc, selector) in [("manual", Value::Null), ("selected", json!({"app": "web"}))] {
            api.create_object("", "services", Some("default"), json!({
                "metadata": {"name": svc},
                "spec": {"clusterIP": "None", "selector": selector, "ports": [{"name": "http", "port": 80}]}
            }))?;
            for (name, number, ip) in [("http", 8080, "10.0.0.1"), ("https", 443, "10.0.0.2")] {
                api.create_object("discovery.k8s.io", "endpointslices", Some("default"), json!({
                    "metadata": {"name": format!("{svc}-{name}"), "labels": {"kubernetes.io/service-name": svc}},
                    "addressType": "IPv4", "ports": [{"name": name, "port": number, "protocol": "TCP"}],
                    "endpoints": [
                        {"addresses": [ip], "conditions": {"ready": true}},
                        {"addresses": ["10.0.0.3"], "conditions": {"ready": false}}
                    ]
                }))?;
            }
        }
        let suffix = "manual.default.svc.cluster.local";
        assert_eq!(resolve(&api, suffix, TYPE_A),
            Some(vec![Record::A("10.0.0.1".parse()?), Record::A("10.0.0.2".parse()?)]));
        for (name, port, host) in [("http", 8080, "10-0-0-1"), ("https", 443, "10-0-0-2")] {
            let target = format!("{host}.{suffix}");
            assert_eq!(resolve(&api, &format!("_{name}._tcp.{suffix}"), TYPE_SRV),
                Some(vec![Record::Srv { port, target }]));
        }
        assert_eq!(resolve(&api, "_https._udp.manual.default.svc.cluster.local", TYPE_SRV), None);
        assert_eq!(resolve(&api, "_https._tcp.selected.default.svc.cluster.local", TYPE_SRV), None);
        Ok(())
    }

    #[test]
    fn headless_records_use_published_members_and_matching_ports() {
        use serde_json::json;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.create_object("", "services", Some("default"), json!({
            "metadata":{"name":"db"}, "spec":{"clusterIP":"None","ports":[{"name":"sql","port":5432}]}
        })).unwrap();
        for (name, port) in [
            ("one", json!({"name":"sql","port":5433})),
            ("two", json!({"name":"sql","protocol":"TCP","port":5433})),
            ("udp", json!({"name":"sql","protocol":"UDP","port":53})),
            ("absent", json!({"name":"sql"})),
        ] {
            api.create_object("discovery.k8s.io", "endpointslices", Some("default"), json!({
                "metadata":{"name":name,"labels":{"kubernetes.io/service-name":"db"}},
                "addressType":"IPv4", "ports":[port],
                "endpoints":[{"addresses":["10.1.0.1"],"hostname":"primary"}]
            })).unwrap();
        }
        let target = "primary.db.default.svc.cluster.local".to_string();
        assert_eq!(resolve(&api, "_sql._tcp.db.default.svc.cluster.local", TYPE_SRV),
            Some(vec![Record::Srv { port: 5433, target }]));
        assert_eq!(resolve(&api, "_sql._udp.db.default.svc.cluster.local", TYPE_SRV), None);
        assert_eq!(resolve(&api, "db.default.svc.cluster.local", TYPE_A),
            Some(vec![Record::A(Ipv4Addr::new(10, 1, 0, 1))]));
        api.store().create(super::super::store::ObjectKey::new("", "pods", "default", "other"), json!({
            "metadata":{"name":"other"}, "spec":{"hostname":"extra","subdomain":"db"},
            "status":{"podIP":"10.1.0.2"}
        })).unwrap();
        assert_eq!(resolve(&api, "extra.db.default.svc.cluster.local", TYPE_A), None);
    }

    #[tokio::test]
    async fn forwarding_ignores_unrelated_datagrams() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let upstream = server.local_addr().unwrap();
        let q = query("example.org", TYPE_A);
        let expected = build_reply(&q, q.len(), TYPE_A, Some(vec![]));
        let respond = async {
            let mut buf = [0; 512];
            let (_, peer) = server.recv_from(&mut buf).await.unwrap();
            for index in [0, 2, 13, q.len() - 3, q.len() - 1] {
                let mut invalid = expected.clone();
                invalid[index] ^= 0x80;
                server.send_to(&invalid, peer).await.unwrap();
            }
            server.send_to(&expected, peer).await.unwrap();
        };
        let (_, reply) = tokio::join!(respond, forward(&q, q.len(), upstream));
        assert_eq!(reply, Some(expected));
    }

    #[test]
    fn rejects_incomplete_questions_and_bounds_large_responses() {
        let q = query("db.default.svc.cluster.local", TYPE_A);
        for end in 0..q.len() {
            assert!(parse_question(&q[..end]).is_none());
        }
        let long = vec!["x".repeat(63); 4].join(".");
        assert!(parse_question(&query(&long, TYPE_A)).is_none());
        let reply = build_reply(&q, q.len(), TYPE_A, Some(vec![Record::A(Ipv4Addr::LOCALHOST); 5000]));
        assert_ne!(reply[2] & 0x02, 0);
        assert!(reply.len() <= u16::MAX as usize);
        assert_eq!(reply.len(), q.len() + 16 * usize::from(u16::from_be_bytes([reply[6], reply[7]])));
    }

    #[test]
    fn parses_and_answers() {
        let q = query("Web.Default.svc.cluster.local", TYPE_A);
        let (name, qtype, end) = parse_question(&q).unwrap();
        assert_eq!((name.as_str(), qtype, end), ("web.default.svc.cluster.local", TYPE_A, q.len()));
        let reply = build_reply(&q, end, qtype, Some(vec![Record::A(Ipv4Addr::new(10, 0, 0, 7))]));
        assert_eq!(&reply[0..2], &[0x12, 0x34]);
        assert_eq!(reply[3] & 0x0f, 0, "NOERROR");
        assert_eq!(u16::from_be_bytes([reply[6], reply[7]]), 1, "one answer");
        assert_eq!(&reply[reply.len() - 4..], &[10, 0, 0, 7]);
        let nx = build_reply(&q, end, qtype, None);
        assert_eq!(nx[3] & 0x0f, 3, "NXDOMAIN");
        let srv = build_reply(&q, end, TYPE_SRV, Some(vec![Record::Srv { port: 80, target: "a.b".into() }]));
        assert!(srv.ends_with(&[0, 0, 0, 100, 0, 80, 1, b'a', 1, b'b', 0]));
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        assert!(reverse_ours(&api, reverse_ip("13.0.43.10.in-addr.arpa").unwrap()));
        assert!(!reverse_ours(&api, reverse_ip("1.1.1.1.in-addr.arpa").unwrap()));
    }
}
