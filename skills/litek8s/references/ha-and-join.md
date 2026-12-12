# HA control plane and joining nodes

These are for real clusters on several machines (home servers, edge boxes,
cheap VMs), not for `litek8s dev` (whose `--nodes` already uses the join
flow inside one VM/sandbox). They change machines: run them only when the
user asks, on the hosts they name.

## A server and nodes

```bash
# server (runs pods too unless --no-node); use a scoped worker invitation
litek8s apiserver --data-dir /var/lib/litek8s/apiserver --listen 0.0.0.0:6443 --kubeconfig ~/.kube/litek8s
# every other machine (Linux, root, crun installed)
litek8s agent --join https://192.168.1.10:6443 --node-name worker-a --token "$WORKER_TOKEN"
```

- Set `WORKER_TOKEN` to the invitation for `worker-a` issued with
  `litek8s server worker-enrollment` (see `litek8s://docs/auth.md`).
  The agent pins the server CA, establishes its own password and gets a
  pod CIDR; pods talk across nodes over a WireGuard overlay (UDP 51820,
  `--wireguard-port`; `--no-wireguard` to skip).
- Nodes behind NAT work as they are: pairs with no direct path are relayed
  by a server (or nodes labeled `litek8s.dev/relay=true`). A cloud VM whose
  own address is private: `--node-external-ip <public>`. Routes per node:
  annotation `litek8s.dev/wireguard-routes` (`direct` / `via <relay>`),
  `litek8s tree`, metrics `litek8s_overlay_*` (docs/networking.md).
- `--node-grace-period 15m` for a node that sleeps (a laptop).
- `--runtime auto|crun|docker|cri` (auto: crun on Linux as root when installed).
- Node heartbeats renew Leases in `kube-node-lease`; a node silent past the
  grace period (40 s) turns NotReady, its pods are evicted after their
  tolerationSeconds.

## 3 or 5 servers (Raft)

```bash
litek8s apiserver --data-dir D --listen 0.0.0.0:6443 --node-ip 192.168.1.10 --cluster-init
litek8s apiserver --data-dir D --listen 0.0.0.0:6443 --node-ip 192.168.1.11 --server https://192.168.1.10:6443 --token K10...
litek8s server list --server https://192.168.1.10:6443 --ca-file ./cluster-ca.pem
litek8s server remove lk3 --server https://192.168.1.10:6443 --token K10...
litek8s lb --listen 127.0.0.1:6443 --server https://192.168.1.10:6443 --ca-file ./cluster-ca.pem   # one address for kubectl
```

- Raft runs on the API port + 1. Writes go to the leader (forwarded);
  reads are linearizable after a read barrier; `resourceVersion=0` reads
  may be stale.
- Any one server of 3 (two of 5) can die without losing writes. Remove a
  server before reinstalling it with an empty data directory.
- Agents learn every server and fail over by themselves.
- Slow disks (SD cards) can cause elections; see docs/ha.md "Disks".
- `litek8s ha-check` runs a linearizability workload against the servers.

## Security

Use the generated kubeconfig for HTTPS and RBAC. The shared server
join token is privileged in compatibility mode. Required peer mTLS
uses certificate-bound invitations and disables shared-token API access.
See `litek8s://docs/ha.md` before changing membership.
