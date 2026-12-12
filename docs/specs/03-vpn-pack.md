# Spec 03: VPN Package

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P0
- Status: Draft (completed/finalized)
- Depends on: optionally `01-security-baseline`
- Blocks: `07-vpc-lite`

## Context

Current connectivity between remote nodes relies on SSH and published ports. However, for cross-cloud clusters (AWS + Civo + machines behind NAT), this doesn’t scale: each node operates on a separate network, without a consistent IP address, and necessitates exposing ports individually within each cloud.

## Problem

Without `VPN pack`:

- Nodes in different VPCs cannot see each other (AWS EC2 ↔ Civo VM ↔ home machine).
- A machine behind a NAT (Network Address Translation) cannot receive connections from the cluster.
- The terms “`service`” and “`proxy`” do not have a stable IP address to connect to.
- The daemon's API is exposed at `0.0.0.0` or forced to use SSH tunneling.
- “`07-vpc-lite`” cannot exist because there is no underlying private network.

## Objectives

- A private network using the IP address range `10.42.0.0/24`, traversing clouds and utilizing NAT.
- Each node receives a stable IP address (`10.42.0.N`) that can be used by control planes, services, and health checks.
- Bootstrap is operational in under 5 minutes for a 3-node setup (1 hub + 2 spokes).
- The API rebinds to the VPN's IP address automatically when the mesh is active.

## Non-goals

- No overlapping for individual podcasts.
- There will not be a complete replacement of SSH. SSH will continue to be used for `agent install` and initial bootstrapping.
- No full mesh peer-to-peer functionality is planned for the MVP (this is deferred to Phase 3).
- The system does not support multi-hub/HA (High Availability) for the hub in MVP.

## Decisions

| # | Decision | Reason |
|---|---|---|
| 1 | Provider: WireGuard managed by litek8s | Zero external dependency, aligned with “single binary”. |
| 2 | Backend WireGuard: **boringtun (in user space)** via the `boringtun` crate. | Without a root or kernel module; portable for macOS/Linux; sufficient performance for a demo. |
| 3 | Topology: hub-and-spoke | The spokes behind NAT function using keepalive signals; a full mesh requires inbound reachability. |
| 4 | CIDR: `10.42.0.0/24` | Predictable, outside of AWS (`10.0.x.x`) and Civo default ranges. |
| 5 | IP assignment: hub `10.42.0.1`, spokes sequential `10.42.0.2+` from the raft store. | Collision-free, deterministic |
| 6 | Keys: Each node generates a local private key; the public key is published via Raft. | The private key never crosses the network. |
| 7 | Spoke bootstrap: **Connect to the hub using a token** → hub registers the public key in Raft → distributes the peer list. | Reuse existing SSH transport; a single step for the operator. |
| 8 | API for the daemon: automatically rebind to `10.42.0.N` when VPN is active. | Reduce exposure without requiring explicit configuration. |
| 9 | Tailscale/Headscale: **Optional Phase 3** | Avoid external dependencies in the MVP. |

## UX

### CLI

```bash
# Hub (typically EC2 with a stable Elastic IP)
litek8s vpn init --cidr 10.42.0.0/24 --public-endpoint 54.123.45.67:51820
# prints token: litek8s-vpn-<base64>

# Spoke (Civo VM or a local machine behind NAT)
litek8s join --vpn-token litek8s-vpn-<base64> --ssh-hub ec2-user@54.123.45.67
# 1. SSH to the hub with a token → the hub verifies it, assigns 10.42.0.2 and returns the peer list
# 2. spoke generates its private key locally and writes the WireGuard config
# 3. boringtun brings up interface `lk-wg0`
# 4. outbound keepalive to the hub opens the NAT mapping

litek8s vpn status
# shows peers, lastHandshake, latency
```

### `vpn` command (subcommands)

```
litek8s vpn init        # turns the daemon into a hub
litek8s vpn status      # peers + handshakes
litek8s vpn peers       # detailed table
litek8s vpn rotate-key  # regenerates the local private key (Phase 2)
litek8s vpn down        # brings down the interface (debug)
```

### Metadata per node

The “`Node`” resource has fields:

```rust
pub struct VpnMembership {
    pub role: VpnRole,          // Hub | Spoke
    pub ip: IpAddr,             // 10.42.0.N
    pub pubkey: String,         // base64
    pub endpoint: Option<String>, // Hub only: public ip:port
    pub last_handshake: Option<u64>, // unix ts
    pub status: VpnStatus,      // Up | Degraded | Down
}
```

## Technical design

### Bootstrap sequence for a joining spoke

```
spoke                          hub (via SSH)              raft store
  |                                 |                          |
  |--- ssh <token> agent vpn-attach -->                        |
  |                                 |                          |
  |                                 |--- propose Peer{...} --->|
  |                                 |<-- committed ------------|
  |                                 |                          |
  |<-- VpnConfig{ip, peers, cidr} --|                          |
  |                                 |                          |
[generate private key, write wg config, boringtun up]                |
  |                                                            |
  |--- WireGuard handshake with hub (UDP 51820) ---------------->|
```

The token includes: public hub key + endpoint + signed nonce (short-lived, 10 minutes).

### Code components

- `src/vpn/mod.rs` — Orchestration: generate keys, write configuration, set up BoringTun, query status.
- `src/vpn/config.rs` — serialization of a configuration file similar to `wg0.conf`, with CIDR validation.
- `src/vpn/tunnel.rs` — a wrapper around `boringtun::device`. Handles the tunnel's lifecycle.
- `src/vpn/bootstrap.rs` — initiates the `vpn init` process and joins using a `join --vpn-token`.
- `src/node.rs` — extends `ClusterNode` with `vpn: Option<VpnMembership>`
- `src/cli.rs` — subcommands `vpn` plus the `--vpn-token` flag in the `join` subcommand.
- `src/daemon.rs` — When uploading, if the node has a `vpn` configuration, it creates an interface; and rebinds the API.
- `src/control_plane/raft.rs` — commands `RegisterVpnPeer`, `UpdateVpnStatus`.

### Persistence

Peer table within a raft store (not on a local file), so that any node can regenerate its `wg.conf` from a replicated state.

```rust
ClusterCommand::RegisterVpnPeer {
    node_name: String,
    pubkey: String,
    vpn_ip: IpAddr,
    endpoint: Option<String>,
}
```

### Rebinding the daemon API

Today: `Unix socket` for local access + (future) TCP API. When VPN is active:

- “`Unix socket`s” continue for the local command-line interface.
- TCP API (when available) routes to `vpn.ip:port`, never `0.0.0.0`.
- Health checks between nodes use `10.42.0.N` instead of the cloud IP.

## Phases

### Phase 1 (MVP) – this specification

- WireGuard using boringtun.
- Hub-and-spoke, using a bootstrap approach via SSH and a token.
- Peer table within a raft.
- `vpn init` / `vpn status` / `join --vpn-token`.
- Self-rebind API for VPN IP.

### Phase 2

- `vpn rotate-key` with re-distribution.
- Automatic reconnection after restart.
- Mesh metrics (handshake age, bytes transmitted/received) exposed for observability.
- Events in `describe node` (Up/Degraded/Down).

### Phase 3

- Provider abstraction real → `tailscale` / `headscale` as alternative backend.
- Multi-hub (achieving a full mesh network – connecting all hubs – plus assigning spokes to the nearest hub).
- Direct NAT traversal between spokes using STUN (when possible, fallback hub).

## Security

- The private key never leaves the node. It was generated using `boringtun::x25519`.
- A join token has been created and signed using the hub’s private key, and it expires in 10 minutes.
- WireGuard provides native encryption and peer authentication.
- If the hub fails, the attacker can create fake nodes → `vpn rotate-key` + revoke list (Phase 2).
- The API daemon does not rely solely on being within the VPN: the `01-security-baseline` specification still requires auth/mTLS.

## Risks

- boringtun perf is smaller than WireGuard kernel. It may not be sufficient for speeds over 100 Mbps. Demo is available.
- macOS requires a `utun` device – BoringTun supports it, but permissions can be problematic.
- UDP port 51820 is blocked on some networks (cafés, corporate environments). Without TCP fallback in MVP, the connection fails. Document this.
- Hub SPOF. A failed hub results in the entire cluster losing mesh connectivity. Acceptable for demos.
- “Token replay” works correctly when the nonce is not invalidated. Mitigation: maintain a set of used nonces with a TTL.

## Open decisions

- Hub port: Fixed `51820` (default WireGuard) or configurable? – I recommend configurable, with the default set to `51820`.
- `lk-wg0` versus `wg0` for interface name → `lk-wg0` to avoid conflicts with the user’s WireGuard interface.
- If the SSH bootstrap fails (due to the Corp firewall), → Yes, use a manual method with `vpn add-peer --pubkey ... --ip ...` on the hub as a backup.

## Definition of Done

- `litek8s vpn init` on EC2 prints token.
- `litek8s join --vpn-token X --ssh-hub Y`: Establish a tunnel on Civo and locally, behind a NAT, to enable VPN and SSH access.
- `ping 10.42.0.1` from Spoke to Hub responds.
- `ping 10.42.0.2` between spokes (through the hub) responds.
- `litek8s vpn status` shows the 3 peers with recent `lastHandshake`.
- The `litek8s get nodes` command displays the `VPN-IP` column with values like `10.42.0.N`.
- The Daemon API automatically binds to `10.42.0.N` (verifiable with `lsof -i` or `ss -tlnp`).

## Next recommended step

Create a scaffolding `src/vpn/` with stubs for `VpnConfig` and `VpnMembership` in `Node`, and a minimal `vpn init` command (which generates keys and prints a token, without establishing a tunnel yet). Proceed iteratively: keys → configuration → Boringtun setup → SSH bootstrapping → peer replication.
