# Spec 16n · Pod routes and WireGuard gateways

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md), [16c](16c-namespace-isolation.md)

## Select a topology

Keep route ownership separate from encryption and topology. The [current mesh](../networking.md) keeps every node as a peer even when traffic uses a relay. [External Pod routes](../cloud-controller-manager.md) already disable that overlay. A private LAN still needs routes to the Pod CIDRs, as in the [kube-router example](../kube-router.md).

| Environment | Proposed operator choice |
| --- | --- |
| Small cluster or nodes behind NAT | Retain the direct WireGuard mesh and relay fallback. Tune probes and keepalives together with reachability detection. |
| Trusted routed LAN | Allow explicit direct routing without tunnels. Reuse external routes or offer a lightweight same-subnet route manager. Verify bidirectional Pod reachability before admitting traffic. |
| Hub and spoke | Give each spoke only its configured hubs as peers. Forward approved prefixes through the active hub. Keep a standby with a tested route switch. |
| Multiple sites | Route locally within each site and encrypt traffic between designated WireGuard gateways. Advertise only approved, non-overlapping prefixes. Use a standby gateway for sites that need failover. |

Treat site gateways as trusted forwarding nodes. Keep remote-client VPN access and Internet exit routing separate opt-ins. Never infer trust from a private address or fall back to plaintext when a tunnel fails. Preserve source addresses and NetworkPolicy across hops. Reject isolated workloads where enforcement is unqualified.

For migration, inventory current routes, check prefix overlap, return paths and MTU, then follow the existing drain and rejoin procedure when changing route ownership. Test DNS, Services, allowed and denied Pod traffic, gateway loss and rollback. Compare peer count, idle traffic, latency and gateway throughput with the full mesh.

Implement an inspectable route plan per node. Start by exposing the current route owner, peer count and active paths. Then add direct LAN routes, followed by a hub profile and hybrid site routing. Keep a single route owner per prefix. Reject ambiguous overlaps and verify both directions before switching. Preserve the previous plan for a drained rollback.

**Exit test.** A spoke should have a bounded number of peers as other sites join. Test split links, a gateway reboot, expired client access and exit-node loss. Confirm isolated workloads cannot acquire an alternate egress path. Measure the added hop and capacity of the busiest gateway.

## Code and tests

[`src/kube/agent/overlay.rs`](../../src/kube/agent/overlay.rs) · [`src/kube/agent/relay.rs`](../../src/kube/agent/relay.rs) · [`src/kube/join.rs`](../../src/kube/join.rs) · [`bench/nat-e2e.sh`](../../bench/nat-e2e.sh)
