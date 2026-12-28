//! Source preservation for TCP connections originated by a node's Service proxy.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::Ipv4Addr;

use super::{IFACE, NodePeer, parse_cidr, sh};
use crate::kube::agent::crun::net::BRIDGE;
use crate::vpn::PublicKey;

const CHAIN: &str = "LITEK8S-HOST-SOURCE";
const MARK: &str = "0x20000000/0x20000000";

pub(super) fn sources(own: Ipv4Addr, peers: &[NodePeer]) -> BTreeMap<Ipv4Addr, &NodePeer> {
    peers.iter().filter_map(|peer| {
        let (net, prefix) = parse_cidr(&peer.pod_cidr)?;
        // Spoke destinations have a prefix on the hub instead of a key.
        if !peer.prefix_only {
            PublicKey::parse(&peer.public_key).ok()?;
        }
        ((8..=30).contains(&prefix) && net != own).then_some((net, peer))
    }).collect()
}

pub(super) fn rules(own: Ipv4Addr, pod_cidr: &str, peers: &[NodePeer]) -> String {
    let sources = sources(own, peers);
    let mut mangle = format!("*mangle\n:{CHAIN} - [0:0]\n");
    let mut nat = format!("*nat\n:{CHAIN} - [0:0]\n");

    // These addresses are reserved by the Pod IP allocator. Only a local
    // host socket or a WireGuard peer may originate them into the overlay.
    for ip in std::iter::once(&own).chain(sources.keys()) {
        let _ = writeln!(
            mangle,
            "-A {CHAIN} ! -i {IFACE} -o {IFACE} -s {ip}/32 -j DROP"
        );
    }
    for (overlay, peer) in sources {
        let Some(node) = peer.host_source.filter(|ip| super::usable_node_ip(*ip)) else { continue };
        let _ = writeln!(
            mangle,
            "-A {CHAIN} -i {IFACE} -o {BRIDGE} -s {overlay}/32 -d {pod_cidr} -j MARK --set-xmark {MARK}"
        );
        let _ = writeln!(
            nat,
            "-A {CHAIN} -o {BRIDGE} -s {overlay}/32 -d {pod_cidr} -m mark --mark {MARK} -j SNAT --to-source {node}"
        );
    }
    // Conntrack reverses SNAT before routing the Pod's reply. The reply
    // goes to the originating overlay address even across overlapping LANs.
    format!("{mangle}COMMIT\n{nat}COMMIT\n")
}

pub(super) async fn apply(rules: &str) -> anyhow::Result<()> {
    sh(&format!(
        "set -e; \
         iptables -w -t mangle -N {CHAIN} 2>/dev/null || iptables -w -t mangle -S {CHAIN} >/dev/null; \
         iptables -w -t nat -N {CHAIN} 2>/dev/null || iptables -w -t nat -S {CHAIN} >/dev/null; \
         iptables -w -t mangle -C FORWARD -p tcp -j {CHAIN} 2>/dev/null || iptables -w -t mangle -I FORWARD 1 -p tcp -j {CHAIN}; \
         iptables -w -t nat -C POSTROUTING -p tcp -j {CHAIN} 2>/dev/null || iptables -w -t nat -I POSTROUTING 1 -p tcp -j {CHAIN}"
    )).await?;
    super::super::runtime::restore_rules(rules).await
}
