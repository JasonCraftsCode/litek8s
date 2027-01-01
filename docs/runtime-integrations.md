# External Pod runtimes and networking

The built-in runtime, networking and policy remain the default. Privileged Linux nodes can opt into containerd with runtime-owned CNI, or crun with direct CNI. Use a fresh node data directory for a change in runtime or network ownership. Drain the node and finish tearing down its old sandboxes and volumes before rejoining with the new profile.

The API server and its agents must use the same Pod network and policy profile. Litek8s assigns each node its Pod CIDR. Configure the selected network to allocate only from that CIDR and route between nodes. Litek8s continues to serve Kubernetes DNS and manage its Service proxy. Keep external Service proxies disabled with these profiles.

## Standalone crun monitor

Linux release archives and guest images place `litek8s-shim` beside
`litek8s`. Install the matching pair together on crun nodes and Docker API
hosts. A controller without local workloads can run by itself. The agent
starts one monitor per container for logs, attach and exit status. Missing
or non-executable monitors cause a launch error. The agent never searches
`PATH` or runs the full server as a substitute.

Running monitors survive agent restarts and upgrades. New containers use
the installed executable. To check a running monitor, read `shim.pid` in
the container bundle and run `readlink /proc/<pid>/exe`. An old monitor can
show a deleted inode after an atomic upgrade.

For crun Pods, new sandbox and container metadata selects the standalone
monitor with state version 1. Before creating the workload the helper
publishes `monitor.json` in its bundle. This binds the sandbox, container
ID and attempt to a PID, boot ID, process start time and executable device
and inode. In a shared PID namespace the sandbox directory holds the
corresponding record for PID 1. Keep these records with the bundles.
The agent rejects unknown versions and mismatched attempts. Restore a
compatible binary pair before retrying. Never delete a record to force a
restart.

While the helper publishes its owner, the attempt stays in inventory and
blocks duplicate starts. After a lost launch reply the agent reuses the
attempt only if its labels and resolved image digest still match. Moving
a tag to another image invalidates the retry even if the Pod spec is unchanged.

The agent can still adopt older PID-only monitors. Replacing or rolling back
the installed pair changes future starts. Running helpers keep their original
executable until they exit. Drain the node to replace them immediately.
A v1 monitor owns log and exit collection. If it dies, the agent stops the
remaining workload, waits for its cgroup to empty, removes stale crun state
and releases the root filesystem and subPath mounts. Logs remain available.
An attempt with no recorded status reports exit code 255. Live attach and
TTY resize use the v1 socket. Older host monitors provide log follow only.

### Container logs and attach sessions

Set these environment variables on the node agent or built-in Docker service.
They apply when a container starts, including in bundled microVM guests.
Invalid settings fail the launch. Running monitors keep their settings.

| Variable | Default | Range |
|---|---|---|
| `LITEK8S_CONTAINER_LOG_MAX_SIZE` | `10Mi` | 64 KiB to 64 MiB, in bytes or with `Ki` or `Mi` |
| `LITEK8S_CONTAINER_LOG_MAX_FILES` | `2` | 1–32 including the active file, up to 64 MiB total |
| `LITEK8S_CONTAINER_LOG_PARTIAL_FLUSH_INTERVAL` | `500ms` | 100 ms to 60 s, or `0s` to disable |
| `LITEK8S_ATTACH_IDLE_TIMEOUT` | `4h` | 1 s to 168 h, or `0s` to disable |

Use whole numbers with `ms`, `s`, `m` or `h` for durations. Each output stream
flushes a partial CRI record after the configured pause. Newlines and live
attach output remain immediate. A client that cannot receive queued output
for 60 seconds is disconnected even if idle expiry is disabled. Attach
deadlines apply to the monitor socket, including Docker and guest attach.
They do not change exec timeouts.

The monitor rotates `log` to `log.1`, then `log.2` and so on. On exit it
waits up to five seconds to sync the active log before writing `exit.json`.
The latest monitor error is recorded in `shim.error` in the bundle.

For external rotation on a Linux node, rename the active file from the
container bundle directory, then connect to the owner-only socket in that
directory. For example, with `socat` installed and a unique archive name,

```sh
mv log "archived-$(date +%s)" && test "$(socat -T 5 - UNIX-CONNECT:reopen.sock </dev/null)" = ok
```

Only compress or delete the renamed file after receiving `ok`. A failed
reopen leaves the original descriptor active. External archives are outside
the built-in retention policy and log history. Guest sockets are inside the
VM. A node-side rotator cannot directly reopen guest logs.

At each start, bundled crun sets `oom_score_adj` for regular and init
containers using the Pod's QoS class. Burstable scores use the granted
memory request and node capacity. A resize that restarts a container
recalculates the score. A running process keeps its existing score.
Negative adjustments for Guaranteed and node-critical Pods require
`CAP_SYS_RESOURCE` in the initial user namespace. Without it the process
inherits the runtime's score.

On cgroup v2 the monitor records increases in `oom_kill` in `oom.json` beside
the log, even when the main process survives. The node's ten-second pressure
sample reports increases for active containers as `OOMKill` Pod warnings
when events are enabled. A short-lived attempt may exit between samples.
The counters identify a cgroup and cannot identify the exact victim.

The node also checks positive `ephemeral-storage` limits for regular
containers and restartable init containers in noncritical crun Pods.
Every ten seconds it samples allocated file blocks in the current
writable layer and managed logs. Exceeding the container limit evicts
the Pod even when the node has free disk space. This is periodic
enforcement. A scan covers up to 10,000 entries and 64 directory levels,
so larger trees and deleted files that are still open can be undercounted.
Shared volumes and image layers are outside the per-container check.

## RuntimeClass

A Pod without `runtimeClassName` uses the node's configured default runtime. A named `RuntimeClass` passes its `handler` to a CRI node, where that handler must be configured in the external runtime. Nodes running crun or Docker accept `crun` or `docker`, respectively. If the handler is unavailable on the assigned node, sandbox creation fails and the agent emits `FailedCreatePodSandBox`. Set `scheduling.nodeSelector` on the class to select nodes that offer its handler. The agent checks the selectors before creating a sandbox, including for directly bound Pods.

The scheduler includes CPU, memory, and extended-resource overhead in fit checks. ResourceQuota charges fixed overhead for the Pod resources the quota tracks.

### Dedicated microVM test profile

On privileged Linux amd64, install the matching guest assets and Dragonball helper, then start the agent with `--enable-microvm` and the built-in crun network, policy, and Service dataplane. The agent verifies the installed assets and checks KVM, TAP, and cgroup v2 before it enables the `microvm` handler. For development artifacts, `--microvm-assets` and `--microvm-helper` accept absolute paths.

After preflight succeeds, an administrator can set the protected Node label `litek8s.dev.node-restriction.kubernetes.io/microvm=true`. Use that label in the `scheduling.nodeSelector` of the RuntimeClass whose handler is `microvm`. The agent checks the live label before launching a new sandbox, including on directly bound Pods. The control plane removes the label when the agent disables microVM support or reports that preflight is no longer valid. After the node recovers, an administrator can grant eligibility again.

On a fresh server with the Linux amd64 package installed, enable the local agent.

```sh
sudo litek8s install server --enable-microvm
```

In the test cluster’s admin context, set `NODE` to the name of the node that passed preflight. Create the class and add `runtimeClassName: microvm` to the Pod spec or a Deployment’s `spec.template.spec`.

```sh
kubectl label node "$NODE" litek8s.dev.node-restriction.kubernetes.io/microvm=true
kubectl apply -f - <<'YAML'
apiVersion: node.k8s.io/v1
kind: RuntimeClass
metadata:
  name: microvm
handler: microvm
scheduling:
  nodeSelector:
    litek8s.dev.node-restriction.kubernetes.io/microvm: "true"
YAML
```

Check that the container ID starts with `microvm://` and the boot ID differs from the host’s. For an image with `cat`, use `kubectl exec "$POD" -- cat /proc/sys/kernel/random/boot_id`. If the class is unavailable, check the Pod events and node label. The agent never substitutes a process container for the VM.

The test profile uses one VM per Pod. It accepts disk-backed and memory-backed `emptyDir`, projected Pod files, and filesystem claims with built-in local storage. Memory-backed volumes are guest tmpfs mounts shared by the Pod's containers across container restarts. Their size is capped by the guest memory budget, the effective Pod memory limit, and the volume's `sizeLimit` when set. The profile rejects host namespaces, privileged containers, host devices, custom sysctls, AppArmor and SELinux settings, `Localhost` seccomp profiles, mount propagation, `hostPath`, CSI, image volumes, and generic ephemeral volumes. In-place resize is outside this test profile. Drain the microVM Pods before disabling the backend or replacing its release assets.

Admission records the dedicated handler. Deleting the RuntimeClass or recreating it with another handler cannot move a replacement sandbox to that handler. A dedicated guest keeps its first sandbox ID and Pod UID for the entire boot, including after a failed setup.

Either `litek8s.dev/run-id` or `litek8s.dev/attempt-id` marks a Pod as an [agent run](specs/16j-agent-runs.md). It requires a dedicated RuntimeClass with handler `microvm`. The node also requires the bundled backend and the untrusted workload guard. The annotations grant no authority. Real untrusted agent runs still require qualification of host policy and TAP egress enforcement.

### Shared microVM test profile

The `microvm-shared` handler assigns separate Pod sandboxes to one guest per eligible node and group. Shared mode is for trusted services. Use the protected microVM node label in the class selector, and pin both revisions of a Deployment to the same node for a rollout in the existing guest.

An administrator defines a group by creating a RuntimeClass with `handler: microvm-shared` and these annotations.

| Annotation | Value |
| --- | --- |
| `litek8s.dev/microvm-shared-namespace-uid` | The UID from the authorized Namespace's `metadata.uid`. |
| `litek8s.dev/microvm-shared-cpu` | A positive CPU quantity in whole millicores up to 255 CPUs, such as `1500m`. |
| `litek8s.dev/microvm-shared-memory` | A positive memory quantity in whole bytes, such as `512Mi`. |
| `litek8s.dev/microvm-shared-idle-seconds` | The idle retention period in seconds. Use `0` to reap a guest as soon as it is empty. |

The guest enforces the group’s CPU and memory limits on all member containers together. The guest supervisor and shims run outside that pool. A member can consume unused capacity up to its own limits, so set per-container limits to protect neighboring workloads.

The RuntimeClass UID and Namespace UID identify the group. The grant and limits are immutable. Changing them requires a new RuntimeClass. Recreating the Namespace requires a new grant, even when its name stays the same. Admission denies shared microVM Pods in namespaces labeled `litek8s.dev/isolation: untrusted` or `litek8s.dev/isolation: isolated`.

The shared guest network uses one IPv4 VEPA macvlan per Pod. It requires MAC learning and hairpin forwarding on the host TAP bridge port, delivery for member MAC addresses through virtio-net, and host NetworkPolicy enforcement for bridged traffic between Pods on the same TAP.

Size the group for active replicas plus the Deployment's surge. If a Pod has no effective workload request for CPU or memory, it reserves 25m CPU or 16 MiB memory for the omitted resource, plus any fixed overhead. The scheduler charges the group once per node, including while the guest stays warm. The host CPU reservation is the group capacity with a minimum of 250m. Round the memory capacity up to a whole MiB, add 64 MiB for the guest system with a minimum guest size of 256 MiB, then add 64 MiB for the host helper. For example, a 96 MiB group reserves 320 MiB on the node. The node agent reports live reservations in the Node annotation `litek8s.dev/microvm-shared-reservations`. After guest teardown, allow one heartbeat for the scheduler to see released capacity. A VM failure affects every Pod in that group on the node.

### Inspect and maintain microVM nodes

Guest protocol v2 checks the guest boot ID on every sandbox operation, including streams. The VMM control protocol remains at version 1. Drain v1 guests before upgrading. If the agent refuses a live VM after an asset change, restore the original package and drain that VM. For ownership errors, preserve the journal and IPAM leases. Check the Pod UID, VM generation and reserved address before retrying. A disconnected control socket alone does not establish VM loss.

For a dedicated VM, the agent sizes guest memory from the higher of the effective Pod request and limit, rounded up to MiB, plus 64 MiB for the guest system. The guest minimum is 256 MiB. If neither value is set the guest gets 256 MiB. The VMM cgroup adds another 64 MiB. Steady CPU capacity is at least 250m. These are allocation rules for the test profile. Set RuntimeClass overhead from measurements on your node before planning workload density.

Each dedicated VM reserves at least 320 MiB on the host. Use nodes with at least 2 GiB of RAM for microVM testing. On a fresh disposable KVM node, use [the capacity check](../bench/spec15-dedicated.sh) with `SPEC15_CAPACITY_ONLY=1` to reserve all but 480 MiB of allocatable memory and verify that a second Pod waits until the first VM is removed. Run the two-guest workflow on a fresh node without that reservation. Run shared-mode checks separately with `SPEC15_SHARED_ONLY=1`.

The bundled scheduler reserves the dedicated VM’s host CPU and memory budget before binding. Direct assignment requires a registered node. To change a bound VM’s budget, replace the Pod. RuntimeClass overhead is fixed when the Pod is admitted.

For a cross-node check, run [the overlay test](../bench/spec15-overlay.sh) from an isolated driver with a dedicated kubeconfig, the expected kube-system UID, a private SSH configuration, two eligible node names and a new results directory. It checks guest identity, WireGuard transfers, Service DNS, NetworkPolicy and cleanup.

Check `kubectl describe pod` for sandbox errors and `kubectl top pod --containers` for guest container usage. The host reports `litek8s_microvm_cpu_usage_seconds_total`, `litek8s_microvm_memory_working_set_bytes`, and `litek8s_microvm_oom_kills_total` by node and VM ID. The host working set already includes resident guest memory. Adding container working sets to that value would count memory twice.

The Linux amd64 release archive places the helper in `bin/litek8s-microvm-vmm` and the guest in `share/litek8s/microvm`. The packager checks the executable inside the read-only guest image. The agent checks the installed files and its own executable against the package manifest. A failed startup reports `FailedCreatePodSandBox`. Check the node-agent logs for the KVM, cgroup, TAP, asset, or guest startup error. To upgrade or roll back, cordon the node, drain its microVM Pods, and let idle shared guests exit. Install the binary, helper, and guest from the same archive, restart the agent with `--enable-microvm`, verify preflight, and restore the eligibility label before uncordoning. Keep the node data directory and local PV data across this procedure.

The bundled Linux amd64 test profile uses Alpine kernel `6.18.67-0-virt`. In the 2026-12-14 upstream comparison, Kubernetes v1.37.3 with containerd v2.3.8 and Kata 4.4.0 Dragonball ran kernel `6.18.62`. Ten of twelve reference cases passed. The two failures involved a memory-backed subPath and port forwarding to guest loopback. These results apply only to the reference fixture.

The upstream Kubernetes and Kata comparison uses a disposable KVM fixture and verifies Kata sandbox, KVM process, and guest boot identity. [Pinned comparison procedure](../bench/SPEC15-KATA.md)

## SELinux on Linux workers

On enforcing nodes, install the distribution's targeted policy and container contexts
(`selinux-policy-targeted`, `container-selinux` and `policycoreutils` on Fedora).
Use filesystems with `security.selinux` xattrs and a worker identity allowed to
validate contexts in selinuxfs, mount volumes and label its own files. Check
`getenforce`, `sestatus`, `ps -eZ` and `ls -Zd` on the worker. Never solve a
denial by disabling enforcement or relabeling the host tree.

* Direct crun needs `+SELINUX` in `crun --version`.
* For containerd 2.x, set `enable_selinux = true` under
  `[plugins.'io.containerd.cri.v1.runtime']` and use the standard 1,024 categories.
  Confirm `enableSelinux` in `crictl info` after restarting containerd. The worker
  checks the runtime's verbose CRI status before labeled starts.
* Linux without SELinux keeps its existing runtime and AppArmor behavior.
  Explicit SELinux options require a supported runtime. An active permissive
  policy cannot launch labeled workloads. The microVM profile remains unsupported.

The worker uses installed process and file defaults. A container's
`securityContext.seLinuxOptions` replaces the Pod's entire option set. Keep the
worker's Pod data directory across restarts. It holds private MCS reservations,
including the level shared by the sandbox and containers without a level override.
Run a single allocator per runtime store. Coordinate explicit levels and storage
access across nodes. Privileged containers can bypass MCS isolation. A level may
still select their volume label, and containerd may run them as `spc_t:s0`.
Requests for a confined privileged domain fail.

### Register dedicated filesystems

On an enforcing Linux worker with crun or containerd, dedicate each filesystem
to one PV and one worker. Pin placement to that worker. Keep the node directory
private to the agent. Create the appropriate registry below `--node-dir` as
root with mode 0700. Atomically install a regular root-owned file named
`<PV metadata.uid>.json` with mode 0600. Never grant write access to a Pod.
The registration authorizes access only to the exact source. Remove it after
the consumer has stopped and the worker has unmounted the volume. Deleting
a record does not revoke a running mount.

* For a static local filesystem PV, use an existing dedicated ext4 device
  directly under `/dev`, no mount options and an omitted `local.fsType`.
  In `local-devices`, record the direct path and filesystem UUID from
  `blkid`, for example
  `{"path":"/dev/vdc","uuid":"11223344-5566-7788-99aa-bbccddeeff00"}`.
  This registry never authorizes [formatting](local-volumes.md#dedicated-local-devices-on-linux). It rejects a busy device or UUID mismatch.
* For a pre-attached iSCSI filesystem, use a single IPv4 portal, one LUN,
  `ReadWriteOncePod`, `Retain` and an ext4-compatible filesystem. Install
  `iscsi-initiator-utils` on Fedora. The administrator owns authentication,
  login and logout. Add the field
  `"iscsi":{"targetPortal":"10.0.0.2:3260","iqn":"iqn.2026-01.example:disk","lun":0}`
  to the device record. Include `"readOnly":true` inside that field if set
  on the PV. The worker checks the active kernel session. No discovery,
  automatic login, CHAP secret handling or multipath management is provided.
* Both device types use a verified SELinux mount context, `nodev` and
  `nosuid`. They require a single compatible file label. Recursive policy
  is unsupported on these devices. The agent applies writable `fsGroup`
  initialization once and retains a recovery record outside the filesystem.

## Native iSCSI on Linux

Use a rootful Linux worker with disk sequence numbers, the TCP
initiator, udev by-path links, util-linux and open-iscsi
(`iscsi-initiator-utils` on Fedora). Start iscsid and load `iscsi_tcp`.
Reserve the complete target for this worker. Restrict access at the target
and use an isolated, trusted network. The worker checks the portal, IQN,
LUN and interface but cannot authenticate a server or fence another host.
Never expose an untrusted filesystem to the host kernel.

Use direct crun for raw block or filesystem volumes. For filesystems you
can also use local containerd with access to the same mount tree. The
agent verifies the mount or pins the selected `subPath` before passing it
to CRI. CRI cannot require `nosuid,nodev` on the container bind. With
containerd 2.3.5 and runc 1.5.2 those flags survived only on the worker
mount. Use crun if you require them inside the container. Authorize only
trusted media and workloads.

Prepare one manual open-iscsi node record for the exact IPv4 portal and
IQN on the default TCP interface. Leave it logged out. Set
`node.session.nr_sessions=1`, `node.session.initial_login_retry_max=1`,
`node.conn[0].timeo.login_timeout=5` and
`node.session.timeo.replacement_timeout=10`. Verify automatic LUN scanning
and `node.session.auth.authmethod=None`. The agent checks the record,
logs in on first use and logs out after the last Pod releases all LUNs.
It leaves the node record to the administrator. Discovery, CHAP, custom
initiators, multipath and automatic formatting are unsupported.

For a static PV use `Retain`, `ReadWriteOnce` or `ReadOnlyMany`, matching
claim and PV modes, and node affinity for the authorized worker. Use
`spec.iscsi` on the PV or `spec.volumes[].iscsi` for an inline filesystem.
Specify a numeric IPv4 `targetPortal` (port defaults to 3260), an `iqn.`
name and a LUN from 0 to 255. Leave `fsType` empty or use `ext4` on
a filesystem. Only existing, UUID-checked ext4 and ext2 filesystems
mount through the ext4 driver. SELinux requires a compatible mount label
for all consumers. The separate pre-attached RWOP procedure above still
applies.

As root, create `<node-dir>/iscsi` with mode 0700. Independently check
the backing, capacity in bytes and filesystem UUID. Atomically install a
root-owned mode 0600 file named `<iqn>-<lun>.json`. For example,
`iqn.2026-01.example:disk-0.json` could contain

```json
{
  "pv_uid": "06c980e9-4347-48cf-b79b-b59b5efea7a2",
  "target": {"targetPortal": "192.0.2.1:3260", "iqn": "iqn.2026-01.example:disk", "lun": 0},
  "mode": "Filesystem",
  "bytes": 67108864,
  "uuid": "11223344-5566-7788-99aa-bbccddeeff00"
}
```

* For inline access replace `pv_uid` with `"namespace": "example"`.
  This authorizes **every Pod in that namespace** to request the LUN.
  Use a dedicated namespace and remove the grant before reusing its name.
* To require read-only access, add `"readOnly": true` inside `target`
  and request it on the inline source, PV or Pod PVC source.
* For a raw PV use `"mode": "Block"`, omit `uuid` and `fsType` and
  request `volumeDevices`. The agent never formats or mounts this LUN.
  Binding and unused volume declarations do not trigger login.

Keep the node directory across worker restarts. After target loss the
worker can still log out a failed session once the last consumer exits
and all mounts and devices are released. The boot ID, session ID, sysfs
inode, IQN, interface and persistent portal must still match. A failed
connection cannot serve a new Pod.

If a session disappears, its identity changes, or a crash interrupts
login before the journal is durable, stop consumers and inspect the
session, mounts and device users before manual recovery. The worker
refuses to adopt an unknown session.
Never log out by target name alone. Removing a grant does not revoke
existing access. Wait for Pod cleanup and final logout before changing
assignments or deleting node records.

On a disposable Linux initiator with SELinux inactive, the privileged
`bench/fixture-tests.sh iscsi` test takes `LITEK8S_ISCSI_GRANT` pointing to
a read-only inline grant for namespace `iscsi-fixture`. Use a dedicated
logged-out test target with a file `/litek8s-iscsi-fixture` containing
`litek8s-iscsi-fixture` and a newline. The test checks repeated publication,
two consumers, survivor readback and final logout in a private mount namespace.

## Native NFS on Linux

Use crun or containerd on a rootful worker with kernel NFS support and
`/sbin/mount.nfs` (`nfs-common` on Ubuntu, `nfs-utils` on Fedora).
Only NFS clients need the helper. For v3 also make rpcbind, mountd and
locking services reachable. Use a private network and limit server exports
to trusted clients. The server controls ownership and permissions. The
agent does not apply recursive `fsGroup` or SELinux changes. Check that node
policy permits NFS. MCS does not separate users of a shared export.

For example, an administrator can publish this static volume and claim.

```yaml
apiVersion: v1
kind: PersistentVolume
metadata: {name: shared}
spec:
  capacity: {storage: 2Gi}
  storageClassName: ""
  accessModes: [ReadWriteMany]
  persistentVolumeReclaimPolicy: Retain
  mountOptions: [vers=4.0]
  nfs: {server: 10.0.0.2, path: /exports/data}
---
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: data}
spec:
  storageClassName: ""
  volumeName: shared
  accessModes: [ReadWriteMany]
  resources: {requests: {storage: 1Gi}}
```

Binding verifies capacity, access modes and identity. It gives no worker
permission to contact the server. On **each eligible node**, under
`--node-dir`, create the required directory as root with mode 0700 and
atomically install root-owned regular JSON files with mode 0600. Keep
these directories outside Pod access. Use the PV UID, not the claim UID.

* For a claim, including one created by a generic ephemeral volume, put
  `{"server":"10.0.0.2","path":"/exports/data","version":"4.0"}`
  in `nfs-exports/<PV-UID>.json`. External provisioners own export creation
  and reclaim. Arrange registration for each new PV before starting I/O.
* For an inline Pod volume such as
  `{name: data, nfs: {server: 10.0.0.2, path: /exports/data, readOnly: true}}`,
  put `[{"server":"10.0.0.2","path":"/exports/data","version":"4.0","read_only":true}]`
  in `nfs-inline/<namespace>.json`. Every Pod allowed to use inline NFS
  in that namespace can request the listed sources. Remove the grant
  before reusing the namespace name. Each registration file is limited to 4 KiB.

Use an IPv4 literal and an absolute export path (`/` or components of
letters, digits, dots, hyphens and underscores). Set `version` to `3` or
`4.0` as a string. The node supplies the version when omitted from the PV
or for inline NFS. An explicit `vers=` or `nfsvers=` must match. Use one
option per entry in `mountOptions`. The equivalent legacy comma-separated
annotation is supported. TCP, hard mounts, `nodev` and `nosuid` are the
worker defaults. Include explicitly requested `relatime`, `sync`, `nodev`,
`nosuid` and `noexec` in the grant as a sorted list, for example
`"options":["relatime"]`. Use crun for explicit `noexec`, `nosuid` or
`nodev`. The CRI interface cannot require those flags on a container bind.
Containerd may drop them even when they appear on the worker mount.
Set `"read_only":true` for source `readOnly` or PV option `ro`. A read-only
claim reference or container mount also restricts that consumer. Other
options are rejected. Docker, microVMs and raw NFS devices are unsupported.

Both runtimes support `subPath` on Linux with `openat2`. The worker pins
the file or directory below the export before starting the container.
Replacing an entry on the server does not retarget a running container.
On container restart the worker refreshes the old handle with `statx`
and replaces a stale bind after checking its mount identity.
For new directories the server controls permission inheritance. An
unavailable server can stall kernel lookups. The worker limits subPath
lookups to eight at a time and returns an error after 20 seconds. A stalled
lookup retains its slot and Pod lock until it returns. The worker adds the
numeric `pv.beta.kubernetes.io/gid` of a mounted NFS PV to the Pod's
supplemental groups. Restrict PV administration to trusted operators.

Each requested Pod volume has a separate mount. Inspect
`/proc/self/mountinfo` for `pods/<UID>/nfs-volumes/<name>/mount` on the
worker. On restart the agent checks the saved intent, server, export,
protocol and flags. Pod removal detaches that mount after container
removal. It never erases the export. Removing registration alone does
not revoke an existing mount. A mount attempt times out after 20 seconds.
Hard-mounted application I/O can still wait for the server to recover.

Under `--node-dir`, new subPath binds use
`pods/<UID>/volume-subpaths/nfs~<volume>/<container>/<index>`.
The prefix separates them from CSI binds. To use tools that inspect
`/var/lib/kubelet/pods`, start a dedicated worker with
`--node-dir=/var/lib/kubelet`. Never share that directory with another
worker or kubelet. Keep the same node directory across restarts.
Existing binds under `nfs-volumes/<volume>/volume-subpaths` stay in
place until Pod removal. If both layouts exist for the same volume,
the agent refuses to guess which one it owns. Check mountinfo and
the volume intent before intervening.

For a disposable writable export reachable with both versions, run
`LITEK8S_NFS_SERVER=10.0.0.2 LITEK8S_NFS_PATH=/exports/test bench/fixture-tests.sh nfs`
on a disposable Linux client. It requires root or noninteractive sudo,
jq and util-linux. This checks native mounts in a private mount namespace.

## Containerd

Use a dedicated containerd 2.x instance with CRI v1, a local Unix socket, cgroup v2 and a configured CNI network. The reference configuration uses containerd 2.1.6, runc 1.3.4 and CNI plugins 1.8.0. Run the containerd HTTP streaming server on a fixed loopback address. The default litek8s streaming address is `127.0.0.1:10010`. Set `--cri-stream-address` to the address you configured on containerd if it differs. [Containerd CRI configuration](https://github.com/containerd/containerd/blob/v2.1.6/docs/cri/config.md)

Pass these flags to `litek8s apiserver` and `litek8s agent` in addition to the usual node and join options.

```text
--runtime=cri
--cri-endpoint=unix:///run/containerd/containerd.sock
--pod-network=runtime
--policy-provider=none
```

The agent checks the runtime and CNI readiness conditions. Once running, it reports an outage on the Node condition and checks again on its heartbeat. Sandbox ownership is recorded in CRI labels and the node directory, so an agent restart can recover its own running Pods. Retain that directory across agent restarts.

The agent runs exec probes and hooks through CRI `ExecSync` on the Unix socket, the same RPC the upstream kubelet uses for in-container commands. Interactive exec, attach and port forwarding use the loopback streaming listener. The fixture exercises both endpoints independently. [Kubernetes v1.33.13 kubelet](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_container.go) · [CRI v1 protocol](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cri-api/pkg/apis/runtime/v1/api.proto)

CRI exec probes send `timeoutSeconds` as the command deadline and allow two extra minutes for RPC setup, output draining and delivery of the result. A nonzero exit code or a runtime-reported command timeout counts toward the probe's failure threshold. The agent tries other execution errors up to three times and discards the sample if all attempts fail. [Kubernetes v1.33.13 probe retries](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/prober/prober.go#L120-L132) · [CRI client timeout handling](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cri-client/pkg/remote_runtime.go#L484-L516)

Each container spends its own shutdown budget on `preStop`. Native sidecars wait for application containers and stop in reverse declaration order while grace remains. A shorter deletion grace takes effect during shutdown. Explicit zero-grace deletion skips hooks and permits a two-second runtime stop window. [Kubernetes v1.33.13 termination order](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_termination_order.go) · [Kubelet stop grace](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_container.go#L776-L793)

The first CRI profile rejects Pod user namespaces, custom `procMount`, `Localhost` seccomp, strict supplemental group policy and litek8s' untrusted-namespace profile. CRI WebSocket v4 streams have no independent stdin EOF signal. Interactive TTYs and commands that finish without waiting for stdin EOF are supported with the reference containerd streaming endpoint.

Pull Pod images from a registry, or import them separately with `ctr --namespace k8s.io images import`. The `litek8s dev` Docker API uses its existing image store. In a containerd cluster, use Kubernetes `imagePullSecrets` for private images and configure CA trust and registry mirrors on containerd.

## Direct CNI with crun

Pass these flags to the server and agents, adjusting the absolute paths for each node.

```text
--runtime=crun
--pod-network=cni
--cni-config=/etc/cni/net.d/10-litek8s.conflist
--cni-bin-dir=/opt/cni/bin
--policy-provider=none
```

The network list and binaries must be root-owned and writable only by root. Direct CNI accepts 0.4.0, 1.0.0 and 1.1.0 network lists. It persists the applied configuration and plugin result per sandbox for cleanup. Set `disableCheck` only when the selected chain does not implement `CHECK`.

The no-policy reference profiles report `litek8s.dev/pod-network-profile` as `runtime/none` or `cni/none`. To use routed CNI and external NetworkPolicy enforcement with crun, configure the pinned [kube-router profile](kube-router.md).

## Privileged two-node fixture

Create two isolated Linux guests on a shared LAN with the benchmark VM helper and install kubectl v1.33.13 on the first guest. With guests named `cria` and `crib` at `192.168.77.31` and `192.168.77.32`, run these commands from the repository root.

```bash
bench/vm.sh ssh cria 'sudo bash -s -- cri 10.42.0.0/24 10.42.1.0/24 192.168.77.32' < bench/integrations-network-node.sh
bench/vm.sh ssh crib 'sudo bash -s -- cri 10.42.1.0/24 10.42.0.0/24 192.168.77.31' < bench/integrations-network-node.sh
bench/integrations-network-e2e.sh cri /path/to/linux/litek8s
```

For direct CNI, use fresh guests with crun installed and replace `cri` with `crun`. The test runs NGINX 1.27.5 and BusyBox 1.36.1, checks DNS and traffic between nodes, exercises Service and Pod ports, uses logs and streams, and restarts the agent and selected runtime. Node and API files are isolated under `/var/lib/litek8s-external-network-fixture`. The fixture changes Linux routing and service state and is intended for disposable guests.

On 2026-11-30, the two-node Ubuntu 24.04.5 arm64 fixture exercised both the containerd 2.1.6 and crun 1.14.1 profiles with kubectl v1.33.13 and the same CNI plugins 1.8.0 network list. NGINX passed HTTP readiness, cross-node Pod traffic, DNS, ClusterIP, NodePort, LoadBalancer, HostPort, logs, port forwarding and resource metrics checks. The BusyBox containers exercised init completion, exec readiness and propagation of a nonzero exec exit code. Agent restarts preserved the NGINX container ID. Stopping containerd changed its Node to unready, and restarting containerd restored readiness and access to the same container.

The containerd profile also pulled BusyBox 1.36.1 from a loopback Distribution 2.8.2+ds1 registry using verified TLS and a generated Basic authentication credential. The same image failed with `ErrImagePull` before the Pod supplied a Kubernetes `imagePullSecret`. With kubectl v1.33.13, interactive `attach` delivered stdin to a BusyBox shell, returned its output, and changed the in-container terminal size from 31×101 to 43×123.

Run `bench/integrations-cri-auth-e2e.sh` as root inside the containerd fixture guest with the kubeconfig path and local Node name. It requires skopeo, OpenSSL and apache2-utils and temporarily restarts the fixture containerd. Run `bench/integrations-cri-stream-e2e.sh` from the benchmark host with Expect, the VM name and the kubeconfig path inside the guest.

## Helm and kubectl qualification

Run the same Spec 12 Piece 7 gate on a fresh pair of guests for each profile. Use a Linux build of the revision under test, stock Linux kubectl v1.33.13 and Helm v3.18.6 for the guest architecture, and `jq` on the host. Both guests need registry access for the digest-pinned BusyBox app and the fixture pause image in the CRI profile. The setup uses two 1 GiB, two-vCPU Ubuntu guests per run. Provision a separate `BENCH_WORK` for each profile and use available SSH and LAN ports.

| Gate profile | Sandbox and Pod network | Service DNS and forwarding |
| --- | --- | --- |
| `cri` | containerd 2.1.6 and runc 1.3.4. Containerd calls the CNI 1.8.0 plugins and owns attachment teardown via CRI. | litek8s |
| `crun` | litek8s creates the crun sandbox and calls the same CNI plugins directly, with the applied chain saved for teardown. | litek8s |
| `bundled` | litek8s uses crun, its bridge and file IPAM, and the WireGuard overlay. | litek8s |

Both external profiles use the configured LAN routes and the pinned bridge/portmap chain with host-local IPAM. CRI `StopPodSandbox` releases the network attachment. Direct CNI teardown invokes `DEL` in reverse order. [Kubernetes v1.33.13 sandbox lifecycle](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_sandbox.go) · [CNI spec 1.0.0](https://github.com/containernetworking/cni/blob/spec-v1.0.0/SPEC.md#deleting-an-attachment) · [Host-local v1.8.0 allocator](https://github.com/containernetworking/plugins/blob/v1.8.0/plugins/ipam/host-local/backend/disk/backend.go)

Run from the repository root with `LINUX_LITEK8S`, `LINUX_KUBECTL` and `LINUX_HELM` set to the respective Linux binaries. Repeat the block for `cri`, `crun` and `bundled`, changing the profile on the first line.

```bash
profile=cri
export BENCH_WORK="$PWD/target/spec12/piece7/$profile"
export BENCH_LAN_PORT=47800
set -o pipefail
bench/vm.sh up cria 2431 1024 2 192.168.77.31
bench/vm.sh up crib 2432 1024 2 192.168.77.32
bench/vm.sh scp cria "$LINUX_KUBECTL" /tmp/kubectl
bench/vm.sh scp cria "$LINUX_HELM" /tmp/helm
bench/vm.sh ssh cria 'sudo install -m 0755 /tmp/kubectl /tmp/helm /usr/local/bin/'
for node in cria crib; do
  bench/vm.sh ssh "$node" 'sudo apt-get update -qq && sudo apt-get install -y -qq crun iptables curl'
done
if [[ "$profile" != bundled ]]; then
  bench/vm.sh ssh cria "sudo bash -s -- $profile 10.42.0.0/24 10.42.1.0/24 192.168.77.32" < bench/integrations-network-node.sh
  bench/vm.sh ssh crib "sudo bash -s -- $profile 10.42.1.0/24 10.42.0.0/24 192.168.77.31" < bench/integrations-network-node.sh
fi
bench/spec12-runtime-e2e.sh "$profile" "$LINUX_LITEK8S" 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/vm.sh down crib
bench/vm.sh down cria
bench/vm.sh lanhub-stop
```

The gate installs, upgrades, rolls back and uninstalls the W1 chart. It checks cold image pulls, HTTP and exec probes, current and followed logs, exec stdin and exit codes, pod port forwarding, and requests to the remote Pod IP and Service DNS name. The peer Pod checks `postStart` exec and readiness recovery after a nonzero exit and a timed-out command. The gate compares live Pods with their allocator records and restarts the worker agent. In CRI mode it also stops containerd on each node in turn. After restart it checks the original Pod UIDs, IPs, IPAM owners and container IDs, and verifies that the same peer container responds to probes. At teardown each node's allocator must have released all Pod IPs. The bundled profile restarts the agent and reuses the surviving crun shims.

Retain each log with the build SHA and guest package versions. The protected guest data lives under `/var/lib/litek8s-external-network-fixture/test-<profile>`. Repeat on fresh guests to keep the cold-pull and ownership assertions meaningful. The separate Spec 11 combined fixture adds CSI and etcd to a runtime-owned CNI topology.
