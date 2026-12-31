# Kubernetes integrations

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
| `--service-dataplane=builtin\|external` | apiserver, agent | builtin |
| `--enable-csi` / `--disable-csi` | server and agent | automatic |
| `--enable-dra` / `--disable-dra` | server and agent | automatic |
| `--enable-device-plugins` / `--disable-device-plugins` | local node | automatic |
| `--local-provisioner=enabled\|disabled` | apiserver | enabled |
| `--hpa-controller=builtin\|disabled` | apiserver | builtin |
| `--scheduler=builtin\|external` | apiserver | builtin |
| `--loadbalancer-owner=bundled\|external` | apiserver | bundled |
| `--cloud-provider=none\|external` | apiserver | none |
| `--pod-routes-owner=bundled\|external` | apiserver | bundled |
| `--enable-rollout-policy` | apiserver | off |

New API servers enable CSI and DRA even with `--no-node`. New privileged
Linux nodes with cgroup v2, crun or CRI and private kubelet paths enable
both and listen for device plugin registration. Registration installs no
drivers and leaves local-path as the default StorageClass. Docker and
rootless nodes keep the server APIs. Check the Node annotations
`litek8s.dev/plugin-capabilities` and `litek8s.dev/plugin-policy` for
negotiated capabilities and local restrictions. Check CSINode, ResourceSlice
and Node allocatable separately for actual inventory.

Unversioned data directories keep explicit opt-in behavior. Preserve the
existing service flags during upgrades. Use the corresponding `--enable-*`
flag to require a feature and fail startup if prerequisites are missing.
Drain consumers and verify cleanup before disabling a feature.
Service examples include `litek8s install server --disable-dra` and
`litek8s install agent --disable-device-plugins`. Dev clusters accept
`disableCsi`, `disableDra` and `disableDevicePlugins` under `integrations`.
Keep plugin paths private to one node. A new node will decline an unowned
registry. Check ownership before migrating an old plugin directory.

Use the service flags with `litek8s install server|agent`. In cluster
files, put shared flags in `serverArgs` and `agentArgs`, and node-specific
paths or addresses in that host's `args`. Paths refer to the host
running the service. Provision its certificates, sockets and plugin
files there before installation. The API's `/litek8s/v1/integrations`
reports the selected server and network modes. Nodes report runtime
version in `status.nodeInfo` and dependency health through `Ready`.

For a local dev cluster, `config.yaml` accepts the controller and local
provisioner settings. HPA runs by default. Set `hpaController: disabled`
to turn it off. Start or restart the dev cluster to apply these settings.

```yaml
integrations:
  hpaController: builtin
  enableRolloutPolicy: true
  localProvisioner: enabled
  loadbalancerOwner: bundled
```

Use privileged Linux hosts or isolated Linux guests for the external node
profiles. Keep the node runtime and networking mode through restarts.
To change them, drain the node, finish Pod and network teardown, then
replace its node data directory and rejoin. The API server and all
joining nodes must agree on the Pod-network and policy profile.

See [LoadBalancer Services](networking.md#loadbalancer-services-on-servers-and-nodes)
for mixed ownership and changing the owner of classless Services.
See [External cloud controller manager](cloud-controller-manager.md) for node
initialization, Pod route ownership and the disposable Hetzner Cloud profile.

## Choosing external components

Litek8s keeps the Kubernetes API, scheduler, controllers and node agent in each of these profiles. Enable the component that provides a capability your workload needs. The [opt-in fixtures](../compat/conformance-data/README.md#opt-in-backend-fixtures) show how to run the upstream v1.37.3 suites and the combined workload against selected backends.

| When you need | Component and acceptance check |
| --- | --- |
| Independently managed Kubernetes state and recovery tooling | **etcd** with mTLS and a dedicated prefix. Verify writes when a member goes down and rehearse a snapshot restore. Back up workload volume contents separately. [External etcd](#external-etcd) · [Volume recovery](local-volumes.md) |
| Standard CRI tooling and CNI-managed Pod attachments | **containerd 2.1.6** with **runc 1.3.4** invokes `bridge`, `host-local` and `portmap` from **CNI plugins 1.8.0**. Verify image pulls, cross-node traffic, and adoption of running containers after a runtime restart. For BGP routing and NetworkPolicy, the **crun + kube-router 2.10.0** profile has its own gate. [Runtime integrations](runtime-integrations.md) · [kube-router profile](kube-router.md) |
| Shared, provider-backed, or replicated storage | The fixture uses **Kubernetes CSI Hostpath v1.15.0** to exercise provisioning, attachment and mounts. For workloads, use **NFS CSI** with an existing NAS, your provider's CSI driver for cloud disks, or **Longhorn** for replicated storage. Verify recovery with the chosen backend. [CSI setup](#csi-and-local-storageclasses) |
| Kubernetes DNS with private forwarding zones | Run **CoreDNS** with the `kubernetes` plugin and a `forward` rule for the private zone. For a first test, point selected workloads at its Service using `dnsPolicy: None` and `dnsConfig.nameservers`, with namespace and cluster search suffixes as needed. Check UDP and TCP resolution from different nodes. Keep built-in DNS serving the other workloads until default resolver assignment and policy have been validated. [CoreDNS Kubernetes plugin](https://coredns.io/plugins/kubernetes/) |
| TLS ingress or application traffic routed through a gateway | Run **Agentgateway** with a `GatewayClass`, `Gateway`, and `HTTPRoute` on the existing Pod network. Check TLS termination, route status, and cross-node backends. Test outbound flows explicitly routed through the gateway. Transparent egress steering has additional dependencies. [Agentgateway Gateway API](https://agentgateway.dev/docs/kubernetes/latest/documentation/about/gateway-api/) · [Ambient egress](https://agentgateway.dev/docs/kubernetes/latest/integrations/istio/ambient-egress/) |
| Standard Service forwarding | The separate **kube-proxy v1.33.13** fixture uses iptables mode with `--service-dataplane=external`. Validate ClusterIP, NodePort, EndpointSlice changes, and recovery after kube-proxy restarts. Add a LoadBalancer controller if you need external Service addresses in this profile. [Service forwarding qualification](#external-service-forwarding) |
| Custom scheduling plugins or policies | Start with **kube-scheduler v1.33.13** under a named `schedulerName`. Check placement, preemption, and behavior during scheduler outage before trying `--scheduler=external` for the default profile. Use an external provisioner or prebound volumes for these workloads. [External scheduler qualification](#external-scheduler) |
| Cloud instance metadata and managed LoadBalancers | Start with the **Hetzner Cloud Controller Manager v1.37.0** fixture if Hetzner is your target. Its local provider double verifies Node initialization, target registration and LoadBalancer cleanup. Use the disposable cloud profile for real ingress and cleanup. Select the cloud controller's release for the Kubernetes version under test. [Cloud controller manager qualification](cloud-controller-manager.md) |
| Centralized monitoring and alerting | Run **Prometheus and Alertmanager**, with **Grafana** for dashboards. Reuse litek8s's `/prometheus/federate` for built-in metrics and use `kube-prometheus-stack` when you need Prometheus Operator resources such as `ServiceMonitor` for application scrapes. Verify exported metrics, application scrapes, and a real notification. Verify Metrics Server and HPA before removing the built-in resource metrics. [Observability and scrape authentication](observability.md#scrape-authentication) |
| Centralized logs with retention beyond the node | Run **Grafana Alloy** as a node DaemonSet and ship to **Loki**, preferably off-node on the small-host profile. Verify the runtime's actual log paths, then query a workload's logs after Pod replacement. The existing Alloy values target the standard `/var/log/pods` layout. Verify the log mounts when using bundled crun. [Alloy fixture values](../bench/obs/alloy-values.yaml) · [Loki fixture values](../bench/obs/loki-values.yaml) |

The [delegated test profile](../compat/conformance-data/README.md#opt-in-backend-fixtures) provisions etcd, containerd, CNI and CSI together. Use the separate gates above when qualifying an additional component, then repeat the combined tests with the new ownership settings.

## External scheduler

The bundled scheduler owns `default-scheduler`. A Pod with an omitted or
empty `spec.schedulerName` uses that profile. To run a named profile beside
it, set the name on the Pod or on the workload's Pod template and give the
external scheduler that profile alone. A Pod owned by an unavailable scheduler
stays Pending until that scheduler returns. Explicit `spec.nodeName` assigns a
Pod directly. DaemonSets use node affinity to target externally scheduled
Pods at individual nodes.

Use stock `kube-scheduler` v1.33.13 with a kubeconfig for a dedicated identity.
The [lab RBAC manifest](../compat/fixtures/external-scheduler-rbac.yaml) shows
permissions for scheduling and a Lease in a dedicated namespace. Use a
protected client key or token. Keep `DynamicResourceAllocation` disabled for
this fixture's standard Pod placement checks. The DRA workflow has its own
driver and node configuration. The lab disables the scheduler's HTTPS
listener. Configure authentication and authorization if exposing that
listener. [DRA workflow](dra.md)

```yaml
apiVersion: kubescheduler.config.k8s.io/v1
kind: KubeSchedulerConfiguration
clientConnection:
  kubeconfig: /etc/kube-scheduler/kubeconfig
leaderElection:
  leaderElect: true
  resourceLock: leases
  resourceNamespace: scheduler-lab
  resourceName: litek8s-scheduler
profiles:
- schedulerName: alternate-scheduler
```

```sh
kube-scheduler --config=/etc/kube-scheduler/config.yaml \
  --secure-port=0 --feature-gates=DynamicResourceAllocation=false
```

To hand off the default profile, first verify the alternate profile. Add
`--scheduler=external` to `litek8s apiserver` or `litek8s install server` and
restart with the same data directory. For local dev, set
`integrations.scheduler: external` in `config.yaml` and restart the dev cluster.
For HA, set `--scheduler=external` on every API server and finish those restarts
before adding `default-scheduler` to the external scheduler's `profiles` list.
Replace the external scheduler process to load the new profile. Check the
`scheduler` field at `/litek8s/v1/integrations` to confirm each server's mode.
Existing bindings survive the change. Schedule a new Pod with an omitted
`schedulerName` to verify the handoff.

For rollback, remove `default-scheduler` from the external configuration and
restart that scheduler. Then start each litek8s server with
`--scheduler=builtin`. Pods assigned to the alternate profile continue to
depend on the external scheduler. Use an external provisioner or pre-bound
volumes for externally scheduled Pods. The bundled scheduler provisions
`local-path` claims while placing Pods itself.

## External Service forwarding

Set `--service-dataplane=external` on every API server and agent. Run
kube-proxy **v1.33.13** in iptables mode on each node that serves ClusterIP
or NodePort traffic. The flag selects the Service forwarding owner
independently of `--pod-network` and `--policy-provider`. The reference
profile uses crun, the bundled bridge and WireGuard overlay, and built-in
NetworkPolicy. Local nodes and agents require privileged Linux with crun
or CRI. Use the same iptables backend for kube-proxy and Pod networking
on a given host. Enable IPv4 forwarding, make the bridge visible to
iptables with `br_netfilter`, and ensure the node can route to Pod CIDRs
on other nodes. Allow the relevant NodePorts through any host firewall.
[Kubernetes v1.33 Service virtual IPs](https://v1-33.docs.kubernetes.io/docs/reference/networking/virtual-ips/)

Give kube-proxy a dedicated kubeconfig that reaches the API directly
through a server address. Grant the permissions in the upstream
`system:node-proxier` ClusterRole, including the ServiceCIDR watch.
Set `--hostname-override` to the
Kubernetes Node name and `--cluster-cidr` to the cluster Pod CIDR
(`10.42.0.0/16` by default). Supervise kube-proxy separately and monitor
its local `/healthz` endpoint. If it stops, existing kernel rules can
continue serving the last synchronized state. Updates resume when
kube-proxy reconnects. The agent keeps the selected owner across
reconnects, and Node readiness continues to track the agent, runtime and
Pod network. [Kubernetes v1.33.13 kube-proxy startup](https://github.com/kubernetes/kubernetes/blob/v1.33.13/cmd/kube-proxy/app/server.go) · [Upstream node-proxier permissions](https://github.com/kubernetes/kubernetes/blob/v1.33.13/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L574)

The API still allocates Service addresses and ports, reconciles Endpoints
and EndpointSlices, and serves built-in DNS. Pod Service environment
variables remain available, including the Kubernetes API's ClusterIP and
port in external mode. In external mode, litek8s skips Service
iptables rules, NodePort listeners, and the bundled LoadBalancer
listeners and status publication. A separate LoadBalancer controller
can manage ingress addresses. See [LoadBalancer Services](networking.md#loadbalancer-services-on-servers-and-nodes)
for mixed ownership and changing the owner of classless Services. Check `serviceDataplane` in
`/litek8s/v1/integrations` and `litek8s.dev/service-dataplane=external`
on connected Nodes.

Start with clean nodes. To switch an existing cluster, schedule a
maintenance window and stop all processes that install Service rules on
the affected nodes. Reboot the nodes into the new configuration, with any
persistent rules from the previous owner removed, before starting the new
owner. External-mode agents refuse to start when the active iptables
backend still has the bundled Service chains. To roll back, stop
kube-proxy everywhere and clean out its rules before restarting litek8s
with the bundled owner. Reconcile any existing LoadBalancer status with
the selected LoadBalancer controller. Service ownership changes can
interrupt traffic while rules are rebuilt.

### Qualification

Run on disposable Linux guests with unused SSH and LAN ports. The
litek8s profile requires a Linux build of the candidate, kubectl v1.33.13
for the guest architecture, and `jq` on the benchmark host. The fixture
verifies pinned kube-proxy checksums for arm64 and amd64 and uses
digest-pinned BusyBox for the workload. It exercises ClusterIP, NodePort,
DNS, Service links, NetworkPolicy, EndpointSlice changes, rule ownership,
worker restart during a proxy outage, and rule removal on Service
deletion. The upstream run uses the same workload and the reference
cluster's kubeadm-managed kube-proxy.

```bash
export BENCH_WORK="$PWD/target/spec12/piece8/external"
export BENCH_LAN_PORT=47800
set -o pipefail
bench/vm.sh up cria 2431 1024 2 192.168.77.31
bench/vm.sh up crib 2432 1024 2 192.168.77.32
bench/vm.sh scp cria "$LINUX_KUBECTL" /tmp/kubectl
bench/vm.sh ssh cria 'sudo install -m 0755 /tmp/kubectl /usr/local/bin/kubectl'
for node in cria crib; do
  bench/vm.sh ssh "$node" 'sudo apt-get update -qq && sudo apt-get install -y -qq crun iptables curl'
done
bench/spec12-service-dataplane-e2e.sh external "$LINUX_LITEK8S" 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/vm.sh down crib
bench/vm.sh down cria
bench/vm.sh lanhub-stop

export BENCH_WORK="$PWD/target/spec12/piece8/upstream"
bench/spec12-upstream.sh up
bench/spec12-service-dataplane-e2e.sh upstream 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/spec12-upstream.sh down
```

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

Use `--encryption-provider-config` to protect selected object values. The
same policy can be used with offline import, export and rewrite. See
[API object encryption in external etcd](etcd-encryption.md) for rollout,
rotation and restore.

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
When `--hpa-controller` is omitted, existing frontends use the HPA mode
recorded in the shared identity. A new cluster records `builtin` by default.
An explicit flag must agree with the stored mode.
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
2. If the source WAL is encrypted, follow the plaintext rewrite procedure before
   exporting. [WAL encryption and rollback](wal-encryption.md#roll-back)
   Create an object archive with `litek8s storage export-local --wal
   /path/to/objects.wal --output /secure/objects.json`. For Raft, pass
   `--raft-snapshot /path/to/snap-*.snap` with the specific verified
   snapshot file. Exported objects include Secrets and RBAC. Protect the
   archive as you protect the source backup.
3. Use a new API server data directory with the source's identity and
   keys. For an encrypted destination, pass its encryption policy on the
   initial import and every retry.

   ```sh
   litek8s storage import-etcd --input /secure/objects.json --data-dir /srv/litek8s/lab \
     --etcd-endpoints=https://etcd1.example:2379,https://etcd2.example:2379 \
     --etcd-prefix=/clusters/lab --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
     --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key \
     --encryption-provider-config /etc/litek8s/encryption.yaml
   ```

   Import starts with an empty prefix, verifies object counts and content,
   and records a disjoint resource-version range. If interrupted, rerun
   the command with the same archive and prefix. Keep readers for every
   provider and key already used by the import. For a plaintext destination,
   omit `--encryption-provider-config`.
4. Start the API server in etcd mode with the same encryption policy for
   an encrypted destination. Relist client caches and verify the cluster's
   identity and workloads before reopening traffic.

To repair Event ordering from a completed legacy etcd import, stop the API
server and rerun `storage import-etcd` with `--repair-event-order`, the
original archive, and the same prefix. The repair verifies the archive
against the current contents and checks that each Event copy it would
rewrite is still its original import record. Run the repair before
rewriting encryption if `rewrite-etcd` reports reversed legacy import
Event authority. If interrupted, repeat with the same flag and archive
before restarting the server.
[Event rewrite errors and recovery](etcd-encryption.md#resolve-event-rewrite-errors)

To return to WAL, stop the etcd-backed API server. For an encrypted
source, pass a policy that can read every current object value. The
archive contains decrypted objects.

```sh
litek8s storage export-etcd --output /secure/latest.json --data-dir /srv/litek8s/lab \
  --etcd-endpoints=https://etcd1.example:2379,https://etcd2.example:2379 \
  --etcd-prefix=/clusters/lab --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
  --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key \
  --encryption-provider-config /etc/litek8s/encryption.yaml
litek8s storage import-wal --input /secure/latest.json --data-dir /srv/litek8s/lab-wal
```

For a plaintext source, omit `--encryption-provider-config` on export.
Restore the identity into the new directory and relist clients after
startup. Retire the source WAL after the first accepted etcd write.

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

## SELinux volume ownership

Follow the [worker prerequisites](runtime-integrations.md#selinux-on-linux-workers).
Use a common file label for all containers mounting one volume. The worker labels
managed files including `emptyDir` before use. For static local filesystem PVs,
provision a dedicated tree with the policy's container file type (normally
`container_file_t`). Keep paths disjoint and free of unrelated data. The worker
pins the directory and checks file types before changing categories. It never
recursively labels `hostPath`. Provision driver sockets separately with a policy
appropriate for the driver and its sidecars.

An explicitly labeled filesystem PV with `CSIDriver.spec.seLinuxMount: true`
uses the SELinux mount option by default. The driver must preserve other flags
and apply the context at staging and publication. The worker verifies the
published mount and root label. Conflicting contexts block publication until
the previous stage is released. `spec.securityContext.seLinuxChangePolicy:
Recursive` selects file relabeling, as do drivers without mount support.
Use compatible labels on shared writable filesystems. Recursive relabeling can
change access for other users and cannot isolate concurrent incompatible writers.
Raw block devices have no filesystem label.

Kubernetes 1.37 defaults to SELinux mounts across access modes. The API server's
`--selinux-mount-rwop-only` limits context mounts to ReadWriteOncePod during a
transition. Drain existing consumers before switching. Inspect `FailedMount`,
`SELinuxLabelConflict` and `SELinuxChangePolicyConflict` events, node
`volume_manager_selinux_*` counters and the integrated
`selinux_warning_controller_selinux_volume_conflict` gauge at `/metrics`.

## CSI and local StorageClasses

New StorageClasses default to `reclaimPolicy: Delete` and
`volumeBindingMode: Immediate`. Specify `Retain` at creation if the
provisioner must preserve data after a claim is deleted. Create a new
class to change either setting. Existing PVs keep their own policy.

Enable CSI on the server and on the privileged Linux nodes that run
the driver and volume consumers. Install driver sidecars with their
published RBAC. Use the registrar socket directory
`/var/lib/kubelet/plugins_registry` and place each driver socket under
`/var/lib/kubelet/plugins`. The driver needs shared mount propagation
between its container and the node. Driver registration publishes
`CSINode`, including the driver node IDs and topology keys.

After claiming the plugin directories, a CSI node prepares
`/var/lib/kubelet/pods` before driver registration. Drivers can mount
it as a `Directory` hostPath on a fresh node. The directory must be
owned by the node agent user, with no group or other write access.
A symlink or unsafe directory disables automatic CSI and prevents
startup with explicit `--enable-csi`. Existing contents are preserved.

A trusted CSIDriver can request Pod-bound service account tokens for
persistent and inline filesystems through `spec.tokenRequests`. Use
distinct audiences. An empty audience selects the API defaults. The
default lifetime is one hour. Set `spec.serviceAccountTokenInSecrets: true`
to deliver `csi.storage.k8s.io/serviceAccount.tokens` only in the
`NodePublishVolume` secrets map. Otherwise it goes in volume context,
which drivers may log. Keep driver logs private and restrict who can
change CSIDriver objects. Neither stage requests nor the mount journal
receive these tokens. Raw block volumes do not request them.

For long-running workloads, set `spec.requiresRepublish: true` before
mounting the volume. The node requests fresh publish inputs about
once a minute, including new tokens if requested. Failed refreshes
retry after ten seconds and leave the existing mount in place. The
driver must update credentials without replacing the live mount.
If the driver or API remains unavailable, credentials can expire.

Deleting a VolumeAttributesClass leaves it terminating while a PVC requests
it, reports it as current or targets it in an ongoing modification. A PV
also keeps its class protected, even after the claim is deleted. Check
retained PVs before investigating a stuck deletion. This protection works
independently of CSI driver support for changing volume attributes.

For a bound CSI volume, the built-in scheduler prefers a node where the
driver is registered. If none is eligible, a Pod can be assigned while
registration is pending. To require registration before placement, set
`spec.preventPodSchedulingIfMissing: true` on the CSIDriver. Volume node
affinity still applies. Placement alone cannot attach or mount a volume.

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
A directly assigned contender receives a `FailedMount` warning identifying
the busy claim.

The built-in scheduler can preempt lower-priority Pods holding
`ReadWriteOncePod` claims if all holders are on the same eligible node
and the required drivers are registered there. The incoming Pod waits
for cleanup before it can take over. Set `preemptionPolicy: Never` on
its PriorityClass to prevent it from displacing other Pods.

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
   bound PV has the expected `spec.csi.driver`. While local provisioning is
   disabled, the built-in controller leaves new `local-path` claims pending.
   A claim that names a compatible local or hostPath PV can bind with
   CSI disabled. The controller repairs interrupted bindings and checks
   the claim UID before a Pod can use the volume. Upgrade the API servers
   before the agents so mount checks can read the current Node labels.
   For clusters already running CSI, coordinate both upgrades in one
   maintenance window. Keep existing volume consumers in place and pause
   new volume mounts until the server and its node agent are upgraded.
   New CSI publication requires the PVC and PV UIDs and the driver's volume
   handle, which the older agents do not send.
   A completed claim becomes `Lost` if its named PV is missing or no longer
   has this claim's reservation. Restoring the original claim UID to the
   intended PV lets reconciliation recover the binding.
   An explicit `storageClassName: ""` requests a classless PV.

Keep the old StorageClass, PVs, PVCs and node data. The switch affects
default selection for claims created after the annotation change.
Claims already assigned to a class keep it. To move a workload's data,
provision a separate CSI claim, quiesce writers, copy or restore the data,
verify it, and switch the workload to the new claim. Keep the source and
its backup through validation. To roll back the default, promote
`local-path` and demote the CSI class. Restart the server with
`--local-provisioner=enabled` to resume local provisioning. Keep the
CSI driver and sidecars running for claims already on CSI.

CSI filesystem PVs support whole-volume mounts, `subPath` and
`subPathExpr` on crun and containerd.

CSI subpath preparation requires Linux `openat2` (Linux 5.6 or newer).
Automatic creation copies the volume root's permissions and publishes each
new directory with `renameat2(RENAME_NOREPLACE)` after verifying the mode.
If a set-ID bit differs from the mode Linux would inherit, the agent uses the kernel's
directory creation event to restore permissions on the created inode.
On a kernel or filesystem that cannot report and open that inode by
handle, precreate that subdirectory with the required permissions.
It supports directories and regular files, creates missing directories
inside writable publications, and expands expressions from the container's
resolved environment. Absolute paths, `..` components, absolute symlinks
and nested mount crossings are rejected. Relative symlinks can resolve
within the published mount. The agent binds the opened inode to a
node-owned target before the runtime creates the container. It preserves
the target across agent restart and removes it before calling
`NodeUnpublishVolume`. A busy bind keeps CSI cleanup pending.

### CSI subpath gate

Use `kubectl` v1.33.13 and Helm v3.18.6 on the disposable Spec 12 fixtures.
Set `BENCH_WORK` and `KUBECONFIG` for each profile. Enable CSI on both the
litek8s server and worker as described below. Run the same chart and
assertions against both clusters with the pinned hostpath v1.15.0 driver,
provisioner v5.2.0, attacher v4.8.0 and registrar v2.13.0.

```sh
# litek8s
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only
bench/csi-subpath-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh

# Stock Kubernetes v1.33.13
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --reference-setup-only
bench/csi-subpath-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh --reference
```

The gate checks literal and environment-expanded directories, a read-only
file, and stable checksums across agent restart, container restart and Pod
replacement. It checks that the worker rejects outside symlinks and
outside expanded paths, and counts bind and publish mounts before and
after Pod deletion. The fixture also waits for attachment deletion and
Delete reclaim. It leaves the shared driver fixture available for later
cases.

Run `dev/cargo test csi_subpath` on Linux for the focused tests. Run
`bench/fixture-tests.sh mounts` on a disposable Linux host for the image
volume and CSI bind tests in a private mount namespace. The CSI test
checks that replacing a pathname after resolution leaves
the bind on the opened inode. Kubernetes v1.33.13 likewise passes a bind
of the opened subpath to the runtime. Its resolver permits absolute
symlinks that resolve inside the volume and can cross nested mounts.
[Kubernetes Linux subpath implementation](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/util/subpath/subpath_linux.go)

CSI supports filesystem and raw-block PVs. For raw block, use
`volumeMode: Block` on the claim and specify the device path in each
consuming container's `volumeDevices`. This requires a CSI driver with
block support and a privileged Linux node using crun or CRI. The
runtime grants the mapped device to the requesting container. Use
`persistentVolumeClaim.readOnly: true` for read-only device access in
an unprivileged container.

### CSI raw-block gate

Use the same disposable worker, executable restart hook and pinned CSI
setup as the ownership gate below. On the bundled profile run:

```sh
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only
bench/csi-block-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh
```

Point `BENCH_WORK` and `KUBECONFIG` at the stock Kubernetes v1.33.13
profile to run the reference case:

```sh
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --reference-setup-only
bench/csi-block-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh --reference
```

The gate exercises a block PVC from a `WaitForFirstConsumer` class. It
checks byte integrity after agent and container restart, per-container
device visibility, read-only I/O, two consumers sharing one staged
volume, detach and reattach, and cleanup of publish paths and the
driver's loop device. The worker needs `losetup` from util-linux,
`/dev/loop-control` and Linux loop devices. litek8s uses a read-only
loop device to pin each publication across agent restarts and releases it
before unpublishing.

### Unsupported volume sources

Linux workers can mount [registered NFS exports](runtime-integrations.md#native-nfs-on-linux).
Linux workers support [assigned iSCSI LUNs](runtime-integrations.md#native-iscsi-on-linux) with crun and filesystem volumes with local containerd.
An unsupported iSCSI or FlexVolume source
blocks volume preparation with an explicit error. Earlier builds could
write to local scratch space for those sources. Before upgrading affected
Pods, copy out data you need and verify storage on the intended backend.
A volume with no source still defaults to `emptyDir`. Use a supported
PVC or an inline CSI driver for provisioned storage.

### Generic ephemeral volumes

For `volumes[].ephemeral.volumeClaimTemplate`, the controller creates a
PVC named `<pod-name>-<volume-name>` in the Pod namespace. The claim
uses the template's labels, annotations and storage request. Normal PVC
quota, scheduling, binding and mount checks apply. The Pod must control
the claim by UID. A conflicting claim keeps the Pod waiting.

Deleting the Pod triggers garbage collection of its claim. The PV reclaim
policy determines whether the storage is deleted or retained. Check quota
and storage classes before upgrading. Existing pending Pods with valid
templates can start provisioning storage. Upgrade both server and agent.
The microVM profile still excludes generic ephemeral volumes.

### Inline ephemeral CSI

For a Pod's `volumes[].csi` source, the registered driver must declare
`Ephemeral` in `CSIDriver.spec.volumeLifecycleModes`. The Linux agent
publishes the filesystem directly to a target for the Pod UID and volume
name. It passes the source's filesystem type, read-only flag, volume
attributes and optional `nodePublishSecretRef` from the Pod's namespace.
Set `podInfoOnMount: true` for drivers that use Pod identity or the
`csi.storage.k8s.io/ephemeral` context key.

The driver owns allocation and deletion in `NodePublishVolume` and
`NodeUnpublishVolume`. Mounts survive an agent restart, and a replacement
Pod gets new storage even if it has the same name. Keep the driver and
the agent's `csi-mounts.json` through teardown and node restarts. The
litek8s Pod cleanup finalizer waits for confirmation from the node.

A Pod that already has the older named scratch volume for the same
`volumes[].csi` entry keeps that volume until the Pod is deleted. The
agent does not publish a second store beside it. Creating a new Pod is
the recreation boundary, including a replacement with the same name.
Only an init container, app container, or ephemeral container mount
causes a volume to be published, so an unused inline volume does not
wait on the driver. After `NodeUnpublishVolume` is recorded in
`csi-mounts.json`, local inline path removal does not need the driver
to be registered. A pending unpublish or unstage still does.

On crun and containerd, Pod `fsGroup` sets the group on projected files
and enables group inheritance on `emptyDir` directories. Memory-backed
`emptyDir` volumes honor a positive `sizeLimit` at mount time.

For inline and persistent CSI filesystems, drivers that advertise
`VOLUME_MOUNT_GROUP` receive the Pod's `fsGroup` in `NodePublishVolume`
and, when applicable, `NodeStageVolume`. The driver applies the group.
Raw block devices receive no mount group.

For drivers without that capability, the Linux agent checks
`CSIDriver.spec.fsGroupPolicy` on each publication. `File` enables
ownership changes on writable filesystem volumes. `None` disables them.
The default, `ReadWriteOnceWithFSType`, requires a filesystem type
and either an inline volume or a PV with `ReadWriteOnce` or
`ReadWriteOncePod`. The agent verifies the published mount first and
honors `fsGroupChangePolicy: OnRootMismatch`. It skips nested mounts,
symlinks and multiply linked files. Group and permission changes persist.
On large volumes a recursive walk can delay other CSI operations on
the node.

At terminal phase, the agent removes a Docker
sandbox or stops a crun or CRI sandbox to release its networking. Exited
workload containers remain available for logs.

These checks are covered in process. The parent Linux workflow still
needs `bench/csi-inline-e2e.sh` for the bundled fixture and again with
`--reference`. That gate passed on the predecessor and was not rerun
for this correction.

On the disposable Spec 12 bundled fixture, enable CSI on the server and
workers and run the gate with the fixture's `BENCH_WORK` and `KUBECONFIG`.

```sh
bench/csi-inline-e2e.sh "$KUBECONFIG"
```

Use `--reference` on the stock Kubernetes v1.33.13 fixture.

```sh
bench/csi-inline-e2e.sh "$KUBECONFIG" --reference
```

Both profiles use Hostpath CSI v1.15.0 and the node-driver registrar
v2.13.0. The gate compares opt-in, volume isolation, read-only mounts, and
deletion both normally and while the agent or kubelet is stopped. It
checks that node targets and driver backing directories disappear, and
that the surviving Pod keeps its data through restart. litek8s prefixes
the node directory with `inline~` to keep inline names distinct from PV
names. Both profiles use the same driver-visible volume handles.
[Kubernetes CSI mounter v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/csi/csi_mounter.go)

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

For the disposable Spec 12 VM fixture, start a fresh bundled cluster with the defaults. Use `lk2` for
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
### CSI filesystem expansion

Set `allowVolumeExpansion: true` on the CSI StorageClass and run the
driver's standard `external-resizer` with permission to patch PVs and PVC
status. Increase `spec.resources.requests.storage` on the bound PVC.
The resizer owns `ControllerExpandVolume`, PV capacity and the handoff
to node expansion. The agent calls `NodeExpandVolume` for a published,
writable `ReadWriteOnce` or `ReadWriteOncePod` filesystem when the driver
advertises it. The request includes the published path, the staging path
when present, the allocated storage size in bytes and the
`nodeExpandSecretRef` credentials when configured. The legacy
`FileSystemResizePending` handoff uses the PV capacity when the allocation
and its storage resize status are absent.
Controller-only drivers can complete the resize directly through the
resizer for the supported filesystem modes.

PVC status keeps the previous capacity until the node RPC succeeds. The
agent then publishes the confirmed size on the claim and clears the storage
resize state. It accepts the `NodeResizePending` and `NodeResizeInProgress`
states and the legacy `FileSystemResizePending` condition. A transient
RPC or status-write failure retries with bounded backoff. After a worker
restart or full feed resync, the agent checks the pending state for the
mounted claim. A driver that returns `FailedPrecondition` pauses expansion
for that volume on the node until the last publication is removed.
Expansion and recovery size changes require the supported writable
filesystem access modes.

The handoff follows Kubernetes v1.33.13. Kubernetes tracks errors for
in-use expansion per mounted volume and supports expansion across multiple
nodes. The litek8s profile keeps transient errors eligible for retry and
reconciles expansion after publish, including when it recovers an already
running Pod. [Kubernetes CSI expander](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/csi/expander.go) · [Kubernetes node-expansion state machine](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/util/operationexecutor/node_expander.go) · [External resizer v1.13.2](https://github.com/kubernetes-csi/external-resizer/tree/v1.13.2)

#### Mounted expansion and restart gate

Use a fresh disposable Spec 12 cluster with CSI enabled on the bundled
server and worker. The VM hook requires `BENCH_WORK` for the running
cluster. The selected worker needs loop devices, `losetup`, `mkfs.ext4`
and `resize2fs`. Build the fixture proxy with Go 1.23 or newer for the
worker architecture, for example `arm64`.

```sh
proxy="$(mktemp -d)/csi-expansion-proxy"
(cd bench/csi-expansion-proxy && CGO_ENABLED=0 GOOS=linux GOARCH=arm64 go build -mod=readonly -o "$proxy" .)
CSI_DRIVER_NODE=lk2 bench/csi-expansion-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh "$proxy"
```

Run the same command with `--reference` appended on a separate stock
Kubernetes v1.33.13 Spec 12 cluster; it validates the server version and
restarts that worker's kubelet. The gate uses the pinned hostpath driver
v1.15.0, the existing provisioner and attacher, and the standard resizer
v1.13.2. Hostpath's test implementation validates the node expansion
request but keeps its volumes as directories. The fixture proxy forwards
the CSI calls and grows the loop-backed ext4 filesystem under the driver
data directory after hostpath accepts `NodeExpandVolume`. [Hostpath node implementation](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.15.0/pkg/hostpath/nodeserver.go)

The test writes continuously through the original mounted Pod. It verifies
the StorageClass opt-in, the PV growing before PVC status advances, a
transient node failure, and an interrupted retry while stopping the
worker agent. It checks that a retry after restart grows the filesystem,
updates PVC capacity to `128Mi`, clears the pending status and preserves
the writer's container identity and data checksum.

## Workload controllers

To limit Pod history, start `litek8s apiserver` with
`--terminated-pod-gc-threshold=N`. The default, zero, disables this
collector. A positive value keeps up to N eligible Failed or Succeeded
Pods across **all namespaces**. The controller checks existing history
at startup and groups new completions for 20 seconds. It removes evicted
Pods first, then the oldest, in batches of up to 64. This also removes
access to their logs through the Pod API. Pods of unfinished Jobs stay
available for accounting. Pending deletions do not count toward the limit
and finalizers can delay removal. Set the same limit on every API server.
For multi-server external etcd, choose it when creating the cluster.

The built-in HPA controller reconciles `autoscaling/v1` and `autoscaling/v2`
HPAs by default. The controller uses discovery to
resolve a namespaced target in the HPA's namespace and reads and writes its
`/scale` subresource. This covers built-in workloads and CRDs served by litek8s.
For a custom target, enable `subresources.scale` on a served CRD version and
set `specReplicasPath` and `statusReplicasPath` to the integer replica fields.
Set `labelSelectorPath` to the string field that selects the workload's Pods.
The workload controller is responsible for maintaining that selector and
reconciling the replica field into actual Pods.
Use `--hpa-controller=disabled` to keep HPA objects and manual `/scale`
available with built-in reconciliation disabled.
The controller samples CPU and memory with the selected resource metrics
provider. Utilization targets need resource requests. Stale and missing
measurements are accounted for conservatively when considering scale-in.
Litek8s rejects numeric metric-target exponents outside the signed 32-bit
range in JSON create and replace, JSON merge and strategic merge patches,
the result of JSON Patch, and the `autoscaling/v1` metrics annotation.
Kubernetes v1.33 narrows some larger exponents into that range.

An aggregated APIService selected for resource metrics needs verified
backend TLS and delegated authorization for the HPA metrics ServiceAccount.
When the API server runs with `--kubernetes-authentication`, the delegated
TokenReview must request the `https://metrics.k8s.io` audience.
When HPA owns the replica count, omit that field from periodic Git
reconciliation.
The built-in controller also supports custom Pod and Object metrics and
External metrics from a verified APIService. The selected adapter keeps
its role as the HPA's source during an outage, and failed metrics block
scale-in. To run a stock HPA controller, set `--hpa-controller=disabled`
before starting it. See [HPA metric adapters](specs/12-hpa-adapters.md) for
the delegated authentication setup and the queue workload fixture.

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
  1.36.1 through scale-up and stabilized scale-down. Run the same script
  with `disabled` as the second argument against a cluster started with
  `--hpa-controller=disabled` to verify that manual scaling works outside
  the bounds of a stored HPA.
- [External scheduler lab](../bench/external-scheduler-e2e.sh) runs with
  `bench/external-scheduler-e2e.sh /path/to/litek8s /path/to/kube-scheduler`.
  It requires kube-scheduler v1.33.13, kubectl, Bash and Python 3. It runs a
  disposable WAL server and stock scheduler against two simulated Nodes,
  checks Pending behavior during outage, and verifies conflicts and restart.
  It needs neither a container runtime nor cluster credentials. Set
  `KEEP_SCHEDULER_LAB=1` to preserve the private logs and WAL after success.
- `bench/spec12-hpa-scale.sh KUBECONFIG DISPOSABLE_CONTEXT builtin` checks
  CPU-driven scaling through a CRD's nested replica path and status selector,
  including stale `/scale` writes after parent edits and target replacement.
  Use `disabled` for the manual scaling check or `upstream` against stock
  Kubernetes v1.33.13. The `builtin` and `upstream` profiles need a schedulable
  node and working Pod CPU metrics.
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
