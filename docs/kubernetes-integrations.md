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

Use etcd 3.6 with verified mutual TLS and a dedicated key prefix. This
profile supports one litek8s API server. etcd owns revisions and consensus,
and a lease-backed writer key fences the API server's writes. The API
server keeps an in-memory indexed view fed by the prefix watch.
`/readyz` waits for a linearizable revision and for that view to catch up.
Clients relist after a watch cursor expires. An indeterminate write
response calls for reading the object before retrying the change.
Continued lists read the first page's etcd revision. If compaction has
removed that revision, the server returns HTTP 410 so the client can relist.

Multi-server etcd mode is follow-up work for shared API identity,
writer fencing, allocation and server-side read consistency. etcd's
own quorum and the litek8s API server's availability are separate.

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

Protect the client key with mode `0600`. Keep the data directory for
the local API certificate authority, signer and join identity. Back it up
separately from etcd using the same protection as the server's private
keys. The identity files include `tls.json`, `sa.key` and
`join-token`. Use a separate operator identity for etcd member health,
compaction, snapshots and maintenance. [etcd authentication and authorization](https://etcd.io/docs/v3.6/op-guide/authentication/rbac/)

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

### Move the default to CSI

1. Create the CSI StorageClass with the driver's provisioner name. Test it
   with a PVC that names the class and a Pod that writes and reads the
   volume. For a `WaitForFirstConsumer` class, let the scheduler place
   the test Pod using selectors or affinity.
2. Promote the CSI class, then demote the local class. Pause creation of
   claims that rely on defaulting across these two commands if the cutover
   must be exact. When both classes are marked default, new claims that
   omit the class use the newer class by creation time, with ties resolved
   by class name in ascending order.

   ```sh
   kubectl annotate storageclass my-csi storageclass.kubernetes.io/is-default-class=true --overwrite
   kubectl annotate storageclass local-path --overwrite \
     storageclass.kubernetes.io/is-default-class=false \
     storageclass.beta.kubernetes.io/is-default-class=false
   kubectl get storageclass
   ```

3. If you also want to stop creating local volumes, restart the litek8s
   API server with `--local-provisioner=disabled`. Keep CSI enabled, and
   retain the server and node data directories. Confirm the running
   settings with `kubectl get --raw /litek8s/v1/integrations`. On an HA
   cluster, set the flag on every server so it follows leadership.
4. Recreate a consumer of an existing local claim and verify its data.
   Then make a claim with `storageClassName` omitted and verify that its
   bound PV has the expected `spec.csi.driver`. New claims that still
   explicitly request `local-path` need a compatible existing PV while
   local provisioning is disabled. An explicit `storageClassName: ""`
   requests a classless PV.

Keep the old StorageClass, PVs, PVCs and node data. The switch affects
default selection for claims created after the annotation change.
Claims already assigned to a class keep it. To move a workload's data,
provision a separate CSI claim, quiesce writers, copy or restore the data,
verify it, and switch the workload to the new claim. Keep the source and
its backup through validation. To roll back the default, promote
`local-path` and demote the CSI class. Restart the server with
`--local-provisioner=enabled` to resume local provisioning. Keep the
CSI driver and sidecars running for claims already on CSI.

CSI filesystem PVs are the initial profile. Raw block, expansion,
ephemeral CSI and CSI `subPath` mounts are follow-up work.

### CSI ownership and restart gate

Use an isolated privileged Linux cluster with kubeconfig, `kubectl` v1.33.13,
`jq`, and a worker whose agent can stop independently of the API server.
Start with CSI enabled on the server and worker and the bundled local
provisioner enabled. Install the existing pinned hostpath fixture on the
worker, then run the handoff with an executable hook for that cluster.

```sh
CSI_DRIVER_NODE=worker bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only
bench/csi-storage-handoff-e2e.sh "$KUBECONFIG" /path/to/cluster-hook
```

For the disposable Spec 12 VM fixture, start the bundled cluster with
`SPEC12_BUNDLED_OPTIONS=--enable-csi` and
`SPEC12_BUNDLED_AGENT_OPTIONS=--enable-csi`. Use `lk2` for
`CSI_DRIVER_NODE` and pass `bench/spec12-csi-hook.sh` as the hook. The
same hook also supports the reference fixture's kubelet stop and start.

The hook receives `local disabled` or `local enabled` to restart the API
server with the corresponding `--local-provisioner` value and wait for
its API to serve. It receives `agent stop NODE` or `agent start NODE` to
stop or start the worker agent process. Preserve running containers and
mounts, including the driver and both controller sidecars, while the
agent is stopped. For installed systemd agents these actions are
`systemctl stop litek8s-agent` and `systemctl start litek8s-agent` on the
selected worker, with `KillMode=process`.

The gate verifies each provisioner's PV source and owner, retention of
the original local checksum, and pending claims for disabled local
provisioning and explicit classless storage. It deletes a mounted CSI
consumer with the worker agent stopped and checks that the attachment
stays in place. After the agent returns it waits for detach, verifies
the checksum after reattachment, and checks Delete reclaim. The pinned
driver enforces unpublish and unstage before detach, and detach before
volume deletion. The gate restores the defaults and local provisioning
and removes its workloads. The driver and classes stay installed for
the combined integration fixture.

To run the same gate on the Kubernetes v1.33.13 reference with the
baseline Rancher local-path-provisioner, use `--reference-setup-only`
with the setup command and `--reference` with the gate. The gate scales
the reference local provisioner to zero and restores it. The hook stops
and starts the reference worker's kubelet.

The v1.33.13 PV controller binds existing PVs independently of dynamic
provisioning and delegates new external volumes using the claim's
provisioner annotation. Upstream also assigns a default retroactively
to eligible pending claims created while there was no default. In
litek8s, default selection occurs at claim creation. On the reference
cluster the attach/detach controller normally waits for the kubelet to
report that the volume is no longer in use and has forced-detach paths.
litek8s waits for the agent to confirm mount cleanup through the Pod
finalizer. The external-attacher owns the driver's controller attach and
detach calls in both profiles.
[Kubernetes PV controller v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/persistentvolume/pv_controller.go)
· [Kubernetes attach/detach reconciler v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/attachdetach/reconciler/reconciler.go)
· [CSI external-attacher v4.8.0](https://github.com/kubernetes-csi/external-attacher/blob/v4.8.0/pkg/controller/csi_handler.go)
· [Hostpath CSI controller v1.15.0](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.15.0/pkg/hostpath/controllerserver.go)

### CSI snapshot restore

Install the upstream VolumeSnapshot CRDs and snapshot controller, and run
the CSI snapshotter sidecar with the driver. The snapshot controller owns
the binding and protection finalizers for snapshots and their content.
The snapshotter sidecar calls the driver to create and delete snapshots.
The external provisioner restores the data into a new filesystem PV using
a StorageClass for the same driver.
[CSI snapshot controller v8.2.0](https://github.com/kubernetes-csi/external-snapshotter/blob/v8.2.0/pkg/common-controller/snapshot_controller.go)
· [CSI external provisioner v5.2.0](https://github.com/kubernetes-csi/external-provisioner/blob/v5.2.0/pkg/controller/controller.go)

Quiesce writes before taking a snapshot. Wait for the snapshot's
`status.readyToUse` before creating a claim in the same namespace. Set
`spec.dataSourceRef` or `spec.dataSource` on that claim with API group
`snapshot.storage.k8s.io`, kind `VolumeSnapshot`, and the snapshot name.
Request at least the snapshot's `status.restoreSize`. Snapshot controller
v8.2.0 treats `spec.dataSource` as the restore in progress. External
provisioner v5.2.0 reads `spec.dataSource` first and falls back to
`spec.dataSourceRef`. litek8s writes both fields for a same-namespace
VolumeSnapshot on create, replace, and patch, and normalizes them again
after mutating admission so validating admission and both components see
the admitted claim. A claim already stored with only one of those fields
is served with both on get, list, and watch, and a JSON patch is applied
to that same view. Serving it leaves the stored object unchanged. A status
update, including one whose webhook edits the spec, stores the new status
and the exact spec that was already stored. If both fields are present,
they must agree. A namespace on `dataSourceRef` stays only on that field,
and that full source identity stays immutable. litek8s rejects explicit
cross-namespace snapshot references. Check the restored data before
switching the workload to the new claim.

A `Delete` snapshot class removes the content object and backing snapshot
when its VolumeSnapshot is deleted. A `Retain` class leaves both. Keep the
retained content's snapshot handle and the storage backing it for later
recovery. To intentionally discard a retained snapshot after deleting its
VolumeSnapshot, change the content's `spec.deletionPolicy` to `Delete` and
delete the content while the driver and sidecar are available. Leave both
snapshot components running until the requested deletions complete. With
CSI enabled, deleting a namespace that still contains a VolumeSnapshot with
a finalizer keeps that namespace until the snapshot controller removes the
finalizer and records Delete-policy cleanup. Pending restore claims for
those snapshots are deleted even when they have no PVC protection
finalizer, including after a restart, so the snapshot controller is not
left waiting on them. Other custom resources in the namespace are removed
directly once the protected objects are gone. With CSI disabled, namespace
deletion removes VolumeSnapshot together with those other custom resources
and does not wait on a snapshot finalizer. The hostpath fixture stores its
snapshots on the selected worker, so losing that worker's storage also
loses its snapshots.

The pinned hostpath fixture provisions dynamic volumes. Those PVs carry
`pv.kubernetes.io/provisioned-by` and the external-provisioner finalizer,
and Delete reclaim waits for that finalizer. litek8s deletes a dynamic
Delete PV only when that annotation and finalizer are both present.
External provisioner v5.2.0 can still recognize an unannotated static CSI
PV by its driver and delete the backing volume once the PV is Released
with reclaim policy `Delete`. Use `Retain` when that backing volume must
be preserved. The gate's checksum, Retain, and Delete checks use the
dynamic volumes.
Restore creates a new dynamic PV from the snapshot. The gate deletes the
source volume before it checks the restored checksum, which is the
snapshot's data.

Run the restore gate on a fresh disposable privileged Linux cluster with
`kubectl` v1.33.13, `jq`, and `curl`. Use the bundled Spec 12 VM profile with
CSI enabled on the server and worker and a selected worker such as `lk2`.

```sh
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only --snapshots
bench/csi-snapshot-restore-e2e.sh "$KUBECONFIG"
```

For stock Kubernetes v1.33.13, use `--reference-setup-only --snapshots` on
the setup command and `--reference` on the restore gate. Both use the
unmodified v8.2.0 snapshot controller and sidecar. The gate removes the
source volume before verifying the restored checksum, checks protection
during an unbound restore and across a controller restart, and checks
Retain and Delete against the driver's snapshot files. It removes its
workloads and snapshot resources on success. The hostpath driver, sidecar,
StorageClasses and CRDs stay installed for reuse. On failure it prints
diagnostics and leaves its resources in the disposable cluster for inspection.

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
