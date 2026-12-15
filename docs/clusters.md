# Clusters of machines over SSH

Set up and keep a cluster of real machines (a Raspberry Pi, an old laptop, a
cheap cloud VM) from your laptop, without logging in to each one:

- `litek8s install server|agent --ssh user@host` installs one machine;
- `litek8s cluster apply -f cluster.yaml` installs or updates every machine
  of a file, and does nothing when nothing changed.

Both run your own `ssh`, so `~/.ssh/config` (Host aliases, `ProxyJump`,
ports, keys), the SSH agent and `known_hosts` apply as for any `ssh` you
type. The machines need Linux (x86_64 or aarch64) with systemd, and root or
sudo. Nothing is needed on them beforehand: litek8s, crun and iptables are
installed when missing.

## One machine

```bash
# a server (it runs pods too); adds the kubeconfig context and prints the join command
litek8s install server --ssh pi@192.168.1.10

# Set AGENT_TOKEN to the agent token printed by the server
litek8s install agent --ssh me@old-laptop --join https://192.168.1.10:6443 --token "$AGENT_TOKEN"

litek8s uninstall --ssh me@old-laptop [--purge]
```

What happens, one `ssh` command per step, its output streamed back:

1. **Probe**: OS and architecture (`uname -s -m`), whether sudo needs a
   password, systemd, and which litek8s (if any) is installed.
2. **Binary**: kept if `/usr/local/bin/litek8s` there is already the one
   wanted. Otherwise, in this order: `--binary PATH` (a Linux build, checked
   to match the machine's architecture) is uploaded; this litek8s itself is
   uploaded when it is a static Linux build of the same architecture; else
   the machine downloads the GitHub release archive of this version with its
   own `curl` and checks it against the release's `SHA256SUMS`
   (`--release v0.2.0` picks another release; `LITEK8S_DOWNLOAD_URL` points
   at a mirror). A development build (`litek8s --version` says `DEV`) has no
   release, so it needs `--binary` (`bench/build-linux.sh arm64` builds one).
3. **Packages**: crun and iptables from the machine's package manager when
   they are missing and the node will run pods with crun.
4. **Install**: `sudo litek8s install server|agent <flags>` on the machine,
   exactly as [the local install](multi-node.md) would run
   it: the same defaults, checks and systemd unit. The join token goes in a
   0600 file (then `/etc/litek8s/<role>.env`), never on a command line.
5. **Kubeconfig** (server): the context is added to your kubeconfig
   (`$KUBECONFIG` or `~/.kube/config`) and made current, with the cluster's
   CA (checked against the join token) and `tls-server-name:
   kubernetes.default.svc`, so the API is reached over verified TLS at the
   machine's own address.

Re-running with the same binary and flags leaves the service running
(`... already runs this binary with these flags: nothing to change`); other
flags or another binary rewrite the unit and restart it, and pods keep
running across the restart.

The flags for the SSH side may go anywhere after `server`/`agent`; all the
others are the service's (`litek8s apiserver --help`, `litek8s agent
--help`):

| Flag | |
|---|---|
| `--ssh USER@HOST` | the machine (or a Host of `~/.ssh/config`) |
| `-i FILE`, `--ssh-port N`, `--ssh-option K=V` | passed to `ssh` (`-i`, `-p`, `-o`) |
| `--binary PATH`, `--release TAG` | where the binary comes from (above) |
| `--context NAME` | server: the kubeconfig context (default: its node name) |
| `--api-address HOST[:PORT]` | server: the address for the kubeconfig (default: the host `ssh` connects to, after `~/.ssh/config`; else `--advertise-address`) |

**sudo with a password**: litek8s asks for it once per machine, without
echo, and hands it to `sudo -S` over the SSH connection. Without a terminal
(CI, a pipe) it stops with the line to add to `/etc/sudoers.d/` for
passwordless sudo instead of hanging.

## A cluster file

```yaml
apiVersion: litek8s.dev/v1
kind: Cluster
metadata:
  name: home                        # the kubeconfig context
servers:                            # 1, or 3 or 5 for an HA control plane
  - ssh: pi@192.168.1.10
agents:
  - ssh: me@old-laptop
    labels: {disk: ssd}
  - ssh: ubuntu@ec2-host
    name: ec2                       # the Node's name (default: its hostname)
    nodeIp: 10.0.0.7                # the address other nodes reach it at
    taints: ["gpu=true:NoSchedule"] # or {key, value, effect}
    args: [--node-grace-period, 10m]
```

```bash
litek8s cluster apply -f cluster.yaml           # install or update the cluster
litek8s cluster status -f cluster.yaml          # service, version, node, readiness, pods per machine
litek8s cluster apply -f cluster.yaml --prune   # also remove agents taken out of the file
litek8s cluster delete -f cluster.yaml --yes [--purge]
```

`apply`:

1. probes every machine (and asks for sudo passwords, one at a time);
2. installs the servers in order. With several, the first gets
   `--cluster-init` and the others `--server <first> --token <its token>`
   ([docs/ha.md](ha.md));
3. adds or updates the kubeconfig context `<metadata.name>`;
4. installs the agents, all at once, with `--join <first server>` and its
   agent token (which joins nodes only; servers before 0.2.24 have none, and
   then it is the join token);
5. sets each Node's labels and taints through the API, and annotates the
   Node with the cluster, its role and its SSH destination
   (`cluster.litek8s.dev/*`);
6. reports what changed, or `cluster home is up to date: nothing changed`.

Reapplying the same file with the same binary renews the administrator's
client certificate. You may see the kubeconfig context listed as the only
change. Renewal alone does not restart the services or upload the binary.

Labels and taints that `apply` did not set (by hand, by the node lifecycle
controller) are left alone; ones it set and that left the file are removed.
An agent removed from the file is reported; with `--prune` it is cordoned,
and its Pods are evicted through the Eviction API, except DaemonSet and mirror
Pods. A refusal pauses removal. After draining, litek8s is uninstalled (`--purge` also deletes its data) and its Node deleted.
`apply` never removes servers: take one out of an HA control plane with
`litek8s server remove` first ([docs/ha.md](ha.md)).

All the fields:

| Field | |
|---|---|
| `servers[]`, `agents[]` | `ssh` (required), `name`, `nodeIp`, `labels`, `taints`, `args`, and `sshPort`, `identityFile`, `sshOptions` for that machine |
| `serverArgs`, `agentArgs` | flags every server / agent gets, before its own `args` |
| `sshPort`, `identityFile`, `sshOptions` | for every machine (`sshOptions: [StrictHostKeyChecking=accept-new]`) |
| `apiAddress` | where this machine reaches the API (`host[:port]`; default: the first server's SSH host) |
| `joinUrl` | where agents and other servers join (default: the first server's node IP, `https://<ip>:6443`) |
| `binary`, `release` | the binary to install (as `--binary` / `--release`, which override them) |
| `registries` | a registry configuration (mirrors, CAs, credentials; relative to the cluster file) every machine gets as `/etc/litek8s/registries.yaml` ([registries.md](registries.md)) |

`args` may not set `--token`, `--join`, `--server`, `--cluster-init`,
`--node-name`, `--node-ip` or `--registries`: `apply` sets them from the fields. Unknown
fields are errors, and `apply` lists every problem of a file at once.

### Networks

The laptop needs SSH to every machine and HTTPS to the first server's port
6443 (behind NAT or a jump host: forward it and set `apiAddress`). Agents
need the first server's `joinUrl`. Pods on different nodes talk over the
WireGuard overlay (UDP 51820 between nodes). The API authenticates clients and
enforces RBAC ([Authentication and RBAC](auth.md)); still, keep 6443 on a
trusted network or a tailnet.

### Moving a volume to another node

litek8s's `local-path` volumes live on one node: a PersistentVolume's node
affinity pins the pods that use it there, and its data is a directory on that
node (`<node dir>/crun/volumes/litek8s-pv-<pv>`). To take a node out, or to
balance the nodes, move the volume:

```bash
litek8s volume move db/data-postgres-0 --to node-2 --scale
```

- Upgrade the API server and both agents before moving a volume. Both nodes
  must use the bundled crun runtime and have a `kubernetes.io/hostname` label
  equal to their Node name. litek8s checks the destination again before deleting
  the original claim. The API server must finish reconciling the claim and
  record its bound PV UID.
- `--scale` pauses StatefulSets and Deployments using the claim and restores
  their replica counts after verification. Stop other consumers yourself.
  Delete any scheduled finished Pods that still reference the claim. Pause
  autoscalers, GitOps and other reconcilers that can restart consumers during
  the move.
- The data travels over SSH through this machine using the
  `cluster.litek8s.dev/ssh` annotations set by `cluster apply`. Use the actual
  agent data directory on both nodes with `--node-dir`. The destination volume
  directory must be absent. The SSH user needs access to the volume
  directories and the verifier's mount under `/proc/<pid>/root` on both nodes,
  and needs permission to read and restore file ownership, POSIX ACLs and
  extended attributes. Both nodes need Bash, GNU tar with ACL and xattr
  support, and `sha256sum`. The command needs permission to create and delete
  temporary Pods in the claim's namespace. Both nodes need the
  `busybox:1.36.1` image available locally or from a registry.
- litek8s hashes the source claim through a read-only Pod mount and verifies
  the copy. The archive hashes cover file contents, POSIX ACLs and readable
  xattrs. A tar diagnostic or a checksum mismatch during copy verification
  stops the move before deletion of the original claim. litek8s sets
  the original PV to `Retain` and checks the source again after the old claim
  drains. It then recreates the PV and PVC with the same names and hashes the
  new claim through a read-only mount on the destination. Only after
  verification does it resume workloads. `--delete-source` also rechecks the
  retained data and metadata before removing the source.
- If copying fails, litek8s resumes scaled workloads after confirming the
  original binding. If cutover or mount verification fails, it leaves them
  paused and reports where it saved the original manifests. Use those
  manifests and the retained source to recover before resuming writers.

For permanent node loss, see [Backing up and restoring local volumes](local-volumes.md).

## Rolling maintenance

Use one operator and one node at a time. Keep the original cluster file and
set `joinUrl` to the installed HTTPS join endpoint. The context named by
`metadata.name` must verify TLS. Use an administrator credential and SSH
access to the Linux systemd hosts. Review [release compatibility](release-compatibility.md)
and verify the target package before starting. The example uses a Linux
release build with the new features. The existing tag alone does not
identify that build. Keep its companion helpers alongside the binary.
The installer checks the staged version and the supplied binary's SHA-256
before running the installer as root. The upgrade workflow needs a managed
Node. Dedicated servers using `--no-node` need separate maintenance.

```sh
litek8s cluster upgrade -f cluster.yaml --node worker --sequence 1 \
  --release v0.2.29 --binary ./bin/litek8s
litek8s cluster upgrade -f cluster.yaml --node worker --sequence 2 \
  --release v0.2.29 --reboot
litek8s cluster upgrade -f cluster.yaml --node server-b --sequence 3 \
  --release v0.2.29 --binary ./bin/litek8s --backup /mnt/backup/set --key-file /secure/offline.key
```

Repeat the **same command** after a pause or interruption. Advance the
cluster-wide sequence only after `Complete`. Read the JSON in `data.plan`
of ConfigMap `kube-system/litek8s-maintenance` for fleet coordination.
Restrict writes to administrators. Its resource version fences concurrent
plan changes. It records the Node UID, machine fingerprint, boot ID,
original cordon, release, optional binary digest and phase. A changed host
or target stops the operation. Keep this record until recovery is complete.

- In-place replacement cordons the node, runs the SSH installer when the
  release or supplied binary digest differs and checks the active executable,
  runtime, Node readiness and running container IDs. Avoid concurrent rollouts.
- For a reboot, move local data first. The client checks spare placement for
  ReplicaSets, ReplicationControllers and StatefulSets and refuses unmanaged
  Pods, local and ephemeral data, shared VMs and unsupported placement
  constraints. It requests one UID-bound eviction and waits for a new Ready
  replica before continuing. A refusal, including HTTP 429, leaves the node
  cordoned. Resolve the budget or capacity issue and retry. At
  `AwaitingReboot`, the command exits nonzero. Have the host manager reboot
  the drained machine into the requested version. Repeat to verify a new
  Linux boot ID reported by both SSH and the agent and restore the original
  scheduling state.
- For [HA](ha.md), use a separate stable `apiAddress` and a verified
  [Raft recovery set](recovery.md) no older than `--max-backup-age`
  (default 24h). Roll followers first. All voters must be healthy and caught
  up. Finish adding learners before maintenance. When the selected node
  leads, the leader and successor must already support planned handoff.
  The administrator needs `post` on `/apis/server.litek8s.dev/v1/handoff`
  through the leader. The old leader stops controller work and new writes,
  waits for in-flight proposals and the target to apply the final log entry,
  drains TLS keep-alive connections and waits out its lease. Voter catch-up
  is bounded by `--timeout` (default 3m) at each check. The chosen
  follower campaigns without a membership change. Expect a write gap and
  reconnect watches and long-lived streams. Stop on a failed probe or
  unexpected leader. A legacy leader without the endpoint needs a separate
  maintenance window. Single-server upgrades and HA downgrades also require
  a separate recovery procedure.

This workflow does not qualify uninterrupted availability. Before rollout
in production, exercise the exact artifacts on spare hosts and measure
application requests, acknowledged writes, controller effects and stream
reconnection independently. Never delete the record or force uncordon to
bypass a failed verification.

## Testing

`bench/cluster-e2e.sh` boots three Ubuntu 24.04 VMs (`bench/vm.sh`) and
runs the whole cycle from the Mac: apply (binary downloaded as a release
from a local HTTP server), a re-apply that restarts nothing, pods on all
three nodes and across the overlay, `status`, an agent removed with
`--prune`, and `delete --yes --purge`.
