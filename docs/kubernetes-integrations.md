# Opt-in Kubernetes integrations

A standalone server uses its WAL, or embedded Raft if configured for HA.
The default agent selects crun on a supported Linux host and Docker
otherwise. Pod networking, NetworkPolicy, resource metrics, local
volumes and Deployment reconciliation have built-in implementations.
Each option below selects a specific external dependency or controller.

| Setting | Service | Default |
| --- | --- | --- |
| `--storage-backend=etcd` | apiserver | WAL or embedded Raft |
| `--runtime=cri --cri-endpoint=unix:///run/containerd/containerd.sock` | apiserver with a local node, agent | auto |
| `--pod-network=builtin\|cni\|runtime` | apiserver, agent | builtin |
| `--policy-provider=builtin\|external\|none` | apiserver, agent | builtin |
| `--enable-csi` | apiserver and each participating agent | off |
| `--local-provisioner=enabled\|disabled` | apiserver | enabled |
| `--hpa-controller=disabled\|builtin` | apiserver | disabled |
| `--enable-rollout-policy` | apiserver | off |

Use the service flags with `litek8s install server|agent`. In cluster
files, put shared flags in `serverArgs` and `agentArgs`, and node-specific
paths or addresses in that host's `args`. Paths refer to the host
running the service. Provision its certificates, sockets and plugin
files there before installation. The API's `/litek8s/v1/integrations`
reports the selected server and network modes. Nodes report runtime
version in `status.nodeInfo` and dependency health through `Ready`.

For a local dev cluster, `config.yaml` accepts the controller and local
provisioner settings. Start or restart the dev cluster to apply them.

```yaml
integrations:
  hpaController: builtin
  enableRolloutPolicy: true
  localProvisioner: enabled
```

Use privileged Linux hosts or isolated Linux guests for the external node
profiles. Keep the node runtime and networking mode through restarts.
To change them, drain the node, finish Pod and network teardown, then
replace its node data directory and rejoin. The API server and all
joining nodes must agree on the Pod-network and policy profile.

## External etcd

Use etcd 3.6 with verified mutual TLS and a dedicated key prefix. etcd
owns revisions and consensus, and a lease-backed writer key fences the
API server's writes. Each API server keeps an in-memory indexed view fed
by a prefix watch.
`/readyz` waits for a linearizable revision and for that view to catch up.
Clients relist after a watch cursor expires. An indeterminate write
response calls for reading the object before retrying the change.
Continued lists read the first page's etcd revision. If compaction has
removed that revision, the server returns HTTP 410 so the client can relist.

Enable etcd authentication and give the client certificate's identity
read-write access to the dedicated prefix including its trailing slash.
For example, an etcd administrator can run the following with its
maintenance credentials. The client certificate's common name is
`litek8s`.

```sh
etcdctl user add litek8s --no-password
etcdctl role add litek8s
etcdctl role grant-permission litek8s readwrite /clusters/lab/ --prefix
etcdctl user grant-role litek8s litek8s

litek8s apiserver --data-dir /srv/litek8s/lab \
  --storage-backend=etcd --etcd-endpoints=https://etcd1.example:2379,https://etcd2.example:2379 \
  --etcd-prefix=/clusters/lab --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
  --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key
```

This command runs a single API server. Protect the client key with mode `0600`. Keep the data directory for
the local API certificate authority, signer and join identity. Back it up
separately from etcd using the same protection as the server's private
keys. The identity files include `tls.json`, `sa.key` and
`join-token`. Use a separate operator identity for etcd member health,
compaction, snapshots and maintenance. [etcd authentication and authorization](https://etcd.io/docs/v3.6/op-guide/authentication/rbac/)

### Redundant API frontends

Place two or more frontends behind a stable TCP load balancer that passes
TLS and HTTP upgrades through. Give each frontend its own data directory
and an API address reachable from the others. Use the same etcd endpoints
and dedicated prefix, the same load balancer IPv4 address and port, and
matching cluster settings and authentication configuration. For example,
on the first frontend add these flags to the etcd command above:

```text
--no-node --listen=0.0.0.0:6443 --in-cluster-port=0
--advertise-address=api1.example:6443 --etcd-api-endpoint=192.0.2.40:6443
```

Run node agents separately and join them through the load balancer. The
writer owns their live connections and publishes the load balancer as the
`default/kubernetes` Service's endpoint. For built-in cluster DNS, configure
a routable `--cluster-dns` listener on each frontend or forward TCP and UDP
port 53 through the load balancer when binding DNS to a wildcard address. Point
client kubeconfigs at the load balancer and use
`tls-server-name: kubernetes.default.svc`. Probe `/readyz` and use
`--authorization-mode=RBAC` with the same authentication settings on each
frontend. Keep at least one compatible writer and standby during upgrades.
A standby using a different internal readiness protocol from its writer
reports unready until both run the same protocol.

The first frontend persists the serving certificate and CA, service-account
signing key, and join secret under the dedicated etcd prefix. Every frontend
derives the same client CA from the signing key. A replacement with an empty
data directory loads the same identity and accepts existing credentials.
Treat etcd snapshots and prefix access as access to cluster private keys
and Kubernetes Secrets.

To convert an existing single-server etcd prefix, stop that server and
start the first multi-server frontend using its data directory and
identity files. Start other frontends with empty directories after the
first initializes the prefix. Upgrade all API server binaries before
enabling this mode. For an offline migration, stop every frontend before
export and use the original connection flags. Import into an empty
prefix before enabling multi-server mode. After restoring a multi-server
snapshot to a new etcd cluster, start the frontends with fresh local
directories and the saved prefix and cluster settings.

Reads use a linearizable etcd revision on any frontend. The lease holder
handles writes, Service and Pod CIDR allocation, and controller
reconciliation. During election a frontend can still serve current reads
while writes can return 503. After a crash, the successor must wait for
the 20-second writer lease to expire if the old server cannot revoke it.
After the lease changes, an earlier request cannot commit on the old
writer. Read the object before retrying an indeterminate write.
Connections such as agent sessions, exec, and port forwards reconnect
through the load balancer. Observability history remains local to each
frontend. A watch can resume from its resource version
on a warm frontend that still has that history. An expired cursor,
including one older than a freshly started frontend's snapshot, requires
a relist. External etcd quorum is required independently of the frontend
count. [etcd API guarantees](https://etcd.io/docs/v3.6/learning/api_guarantees/)

The disposable etcd 3.6.5 multi-frontend fixture runs with
`bench/etcd-integration-e2e.sh /path/to/litek8s --multi-server-only`.

### Offline cutover

1. Quiesce writes, including controllers. Stop the WAL server or follow
   the Raft cluster's maintenance procedure to confirm that a consistent
   snapshot contains its last applied writes. Protect a backup of the
   source and the cluster identity.
2. Create an object archive with `litek8s storage export-local --wal
   /path/to/objects.wal --output /secure/objects.json`. For Raft, pass
   `--raft-snapshot /path/to/snap-*.snap` with the specific verified
   snapshot file. Exported objects include Secrets and RBAC. Protect the
   archive as you protect the source backup.
3. Use a new API server data directory with the source's identity and
   keys. Run `litek8s storage import-etcd --input /secure/objects.json
   --data-dir /srv/litek8s/lab` with the five `--etcd-*` options from
   the server command. Import requires an empty prefix. It verifies
   object counts and content, and records a disjoint resource-version
   range. If interrupted, repeat with the same archive and prefix.
4. Start the API server in etcd mode. Relist client caches and verify
   the cluster's identity and workloads before reopening traffic.

To return to WAL, stop the etcd-backed API server and use
`litek8s storage export-etcd --output /secure/latest.json --data-dir
/srv/litek8s/lab` with its connection flags. Import that archive with
`litek8s storage import-wal --input /secure/latest.json --data-dir
/srv/litek8s/lab-wal`. Restore the identity into the new directory and
relist clients after startup. Retire the source WAL after the first
accepted etcd write.

Take etcd snapshots with an operator identity. Restore into an isolated
etcd cluster with `etcdutl snapshot restore`; for Kubernetes watchers,
use a revision bump and mark the bumped revisions compacted. Reopen the
restored cluster with a fresh litek8s identity directory containing the
backed-up signing and TLS material and the restored prefix settings.
Relist and verify the objects before accepting writes. The old directory's
backend marker binds it to the original etcd cluster ID and prefix.
[etcd disaster recovery](https://etcd.io/docs/v3.6/op-guide/recovery/)

## CRI, CNI and policy

The [runtime and network prerequisites](runtime-integrations.md) cover
containerd 2.1.6, runtime-owned CNI and direct crun CNI. litek8s allocates
each node's Pod CIDR. The network's IPAM allocates Pod addresses, and the
selected network routes between node CIDRs. litek8s keeps DNS and the
Service proxy. Set `--policy-provider=none` for the bridge-only profile.
The [kube-router profile](kube-router.md) adds BGP routing and external
NetworkPolicy enforcement to direct crun CNI.

Pull CRI workloads into containerd's Kubernetes image store through the
runtime or via a registry. The Docker API and dev image loading still
use the crun image store.

## CSI and local StorageClasses

Enable CSI on the server and on the privileged Linux nodes that run
the driver and volume consumers. Install driver sidecars with their
published RBAC. Use the registrar socket directory
`/var/lib/kubelet/plugins_registry` and place each driver socket under
`/var/lib/kubelet/plugins`. The driver needs shared mount propagation
between its container and the node. Driver registration publishes
`CSINode`, including the driver node IDs and topology keys.

The local provisioner handles `litek8s.dev/local-path` StorageClasses.
External CSI provisioners handle their matching provisioner names.
For `WaitForFirstConsumer`, litek8s selects a node using the driver and
its topology, then waits for the external provisioner to create the PV.
For an attach-capable driver, litek8s creates the VolumeAttachment and
the external-attacher updates its status and publish context. Keep a
node fenced if it dies while holding a volume. A CSI Pod finalizer
holds a deletion until its node confirms mount removal. Completed Pods
release their mounts and attachments while their objects remain available.
A `ReadWriteOncePod` volume stays with its current consumer until that
cleanup completes, even if another Pod is assigned directly to the node.
Drain a node and finish CSI cleanup before disabling CSI on it. Clear
the cluster's CSI finalizers and attachments before disabling CSI on the
server. Keep the node's CSI journal through restarts.

To move the default StorageClass, set the new class's
`storageclass.kubernetes.io/is-default-class` annotation to `"true"` and
the local class's to `"false"`. An explicit class name on a claim wins.
You can use `--local-provisioner=disabled` for new local provisioning
while continuing to mount existing bound local claims. Keep the old
StorageClass for those claims. CSI filesystem PVs are the initial
profile. Raw block, expansion, snapshots, ephemeral CSI and CSI
`subPath` mounts are follow-up work.

## Workload controllers

The built-in HPA controller handles `autoscaling/v1` and
`autoscaling/v2` for Deployments and StatefulSets. It samples CPU
and memory with the current resource metrics provider. Utilization
targets need resource requests. An aggregated APIService selected
for resource metrics needs verified backend TLS and delegated
authorization for the HPA metrics ServiceAccount. When the API server
runs with `--kubernetes-authentication`, the delegated TokenReview
must request the `https://metrics.k8s.io` audience.
When HPA owns the replica count, omit that field from periodic Git
reconciliation.
External and object metrics are follow-up work. Scaling to zero also
needs a metric that remains measurable at zero Pods.

Use [RolloutPolicy](rollout-policy.md) to opt a Deployment into
observation or automatic Pod-template recovery. Observe mode lets
Helm or GitOps own release recovery. A Helm release rollback can also
restore other chart objects. Treat persistent data, database migrations,
and release-level recovery as application operations.

## Reproduce the integration checks

- `bench/etcd-integration-e2e.sh /path/to/litek8s` uses real etcd 3.6.5
  and kubectl. It exercises mTLS, the fenced writer, a watch across
  compaction, lost write responses, revision gaps, consistent pagination,
  an admission race, deletion during a space alarm, watch failover,
  persistence, WAL cutover, reverse export, snapshot restore and the
  L0/L1 corpus.
- `bench/integrations-network-e2e.sh cri|crun /path/to/linux/litek8s`
  uses two privileged guests with the pinned runtime and CNI components.
- `bench/integrations-cri-auth-e2e.sh` and
  `bench/integrations-cri-stream-e2e.sh` verify a private registry
  pull and interactive attach with terminal resize.
- `bench/integrations-network-policy-e2e.sh /path/to/linux/litek8s`
  uses kube-router v2.10.0 on two Linux guests to verify routed CNI,
  ingress deny and allow rules, and provider outage and recovery.
- `bench/csi-integration-e2e.sh /path/to/isolated-kubeconfig` tests hostpath
  driver v1.15.0, node-driver-registrar v2.13.0, provisioner v5.2.0 and
  attacher v4.8.0 with unmodified kubectl. It checks exclusive claim handoff
  while the completed Pod is still present.
- `bench/spec11-hpa.sh /path/to/isolated-kubeconfig` drives BusyBox
  1.36.1 through scale-up and stabilized scale-down.
- `bench/rollout-policy-e2e.sh /path/to/isolated-kubeconfig` uses Helm
  4.0.0 and NGINX 1.28.0-alpine for upgrade and recovery.
- `bench/integrations-combined-e2e.sh /path/to/isolated-kubeconfig` uses
  one HPA-managed Deployment with CSI and RolloutPolicy on a two-node
  etcd and CRI cluster. A Pod on the peer node reads the original
  data through the workload's Service after the rollout.

The [manual integration workflow](../.github/workflows/kubernetes-integrations.yml)
runs the etcd and crun workload profiles in CI. Use dedicated guests and
isolated `LITEK8S_HOME` paths for local runs.

### Tested combinations

| Profile | Result |
| --- | --- |
| WAL on macOS, kubectl v1.33.13 | L0/L1 passed 57/57. |
| etcd 3.6.5 with scoped mTLS, kubectl v1.33.13 | L0/L1 passed 57/57. Cutover, reverse export, snapshot restore, TLS rejection, writer fencing, a lost write response and live watch compaction passed. |
| WAL, crun 1.14.1, Ubuntu 24.04 arm64 | Helm v4.0.0 and NGINX 1.28.0-alpine passed upgrade under traffic and Helm release rollback after a readiness failure. Helm restored the Deployment and ConfigMap. The Deployment policy recovered an independent bad image. |
| Built-in crun networking and local volumes, kubectl v1.33.13 | All 17 L2 and 11 L3 cases passed. The selected L4 charts Podinfo, metrics-server and OpenEBS local provisioner passed installation and readiness. |
| WAL, crun 1.14.1, built-in HPA | BusyBox 1.36.1 scaled from one replica to two and back to one after the downscale stabilization window. |
| Two nodes, containerd 2.1.6 or crun 1.14.1, CNI plugins 1.8.0 | Both no-policy profiles passed cross-node traffic and service checks with NGINX 1.27.5-alpine, runtime adoption and IPAM teardown. Containerd recovery, private pulls and terminal resize passed. |
| Two nodes, crun 1.14.1, CNI plugins 1.8.0 and kube-router 2.10.0 | BGP route learning, traffic and ingress policy checks passed. Provider restart restored Node readiness. |
| WAL and crun with the CSI reference sidecars | Static and delayed dynamic provisioning, attach failure and recovery, Pod and agent restart, namespace teardown and Delete/Retain reclaim passed. |
| Two nodes, etcd, containerd, CNI, CSI, HPA and rollout policies | An HPA-managed Deployment scaled 1→2→1. After its image rollout, a client on the peer node read the original CSI data through the Service. The Helm and NGINX upgrade and recovery tests also passed on this profile. |
| WAL and Docker Engine 29.1.3, Ubuntu 24.04 arm64 | Six L2 cases passed for Deployment readiness, init containers, shared volumes, HTTP probes, logs, exec and port forwarding. |

See [performance measurements](integrations-performance.md) for exact
builds, scopes, footprint, the official conformance run and release targets.
