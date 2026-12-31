# Backing up and restoring local volumes

The bundled `local-path` StorageClass delays provisioning until a Pod can
be placed on a node. The PersistentVolume (PV) pins later Pods to that node.
On crun, the data lives under `<node-dir>/crun/volumes/litek8s-pv-<pv-name>`.
Keep the node directory across agent and server restarts. The API server's
WAL or Raft backups contain Kubernetes objects. Back up the volume files
separately to storage that survives loss of that node. Include the files and
server identity in an [offline recovery set](recovery.md).

## Binding and backing

Omit `storageClassName` to accept the default StorageClass. If there is
no default at creation, an unbound claim without a requested volume can
receive one later. Use `storageClassName: ""` to opt out even when the
cluster gains a default.

A claim with `spec.volumeName` requests a particular PV. A PV can also
reserve itself for a claim by setting `spec.claimRef.namespace` and
`spec.claimRef.name` and leaving the UID unset. A compatible reservation
takes precedence over provisioning, including for `WaitForFirstConsumer`.
An incompatible reservation leaves the claim pending for the administrator.
Binding records the claim UID on the PV. An existing bound claim repairs
a cleared reservation on its PV. A missing PV or a conflicting identity
sets the claim phase to `Lost` and keeps its `spec.volumeName`.

For an unreserved static volume, use the same `storageClassName` on the
volume and claim. A named pool can use a `kubernetes.io/no-provisioner`
StorageClass or have no StorageClass object. A claim with
`storageClassName: ""` also needs a nonempty label selector. The controller
checks access modes, capacity, labels and volume mode. Static local
`Block` PVs are selected separately from `Filesystem` PVs. The controller
prefers the closest mode match and then the smallest adequate capacity.
Clones, restores and externally provisioned volumes
stay out of this search.

With `WaitForFirstConsumer` on a `kubernetes.io/no-provisioner` class,
the scheduler waits for a Pod. It checks that each distinct claim can
use a different available volume on the same eligible node before making
any reservations. Multiple mounts of one claim use one volume.

- Bundled PVs use the generated `/var/lib/litek8s/volumes/<pv-name>` source
  and a single hostname affinity. This declaration maps to the runtime
  volume, including for existing bundled PVs and manually restored copies
  that use the same convention. Placement and mounts require both the
  owning Node's name and its current hostname label to match.
- A static `local` PV binds an existing directory at `spec.local.path`.
  Set node affinity to identify the nodes where that path holds the data.
  At mount time the agent checks the current Node object's name and labels.
  On Linux with crun or containerd, the first Pod using the directory
  can set its group with `fsGroup`. Use a dedicated directory whose path
  and parents are controlled by the administrator. Group and permission
  changes persist on disk. The agent skips read-only claims, symlinks
  inside the volume, multiply linked files and nested mounts. With
  `fsGroupChangePolicy: OnRootMismatch`, a matching group and permissions
  on the root skip the recursive update. Use the same group for concurrent
  consumers. To switch groups, remove the previous consumers first.
- A static `hostPath` PV binds `spec.hostPath.path`. Supported types are
  `Directory`, `DirectoryOrCreate`, `File`, and `FileOrCreate`. An empty
  type accepts an existing directory or regular file. Set node affinity
  when the path is available only on particular nodes. An external
  provisioner can own the lifecycle of a bound `hostPath` PV while
  litek8s mounts it using the existing claim UID and declared path.

Static path mounts use a single source with an absolute path below the
host root, no `..` components, and `Filesystem` volume mode. Bundled crun
can select an ordinary file or directory with `subPath` on an inline
`hostPath` volume or a static `local` or `hostPath` volume. The runtime pins the selected object in its own
mount namespace. Docker and CRI daemons resolve bind paths in their own
mount environment, so these runtimes reject these `subPath` requests
before submitting a mount. crun also creates a missing directory
`subPath` and preserves filesystems already mounted inside the selection.
Static mount options are unsupported. Use `Retain` for static backing.
litek8s manages cleanup of bundled runtime volumes.

When a mount uses `subPathExpr`, every referenced environment variable must
have a nonempty value. A missing or empty value leaves the container waiting
with `CreateContainerConfigError` so it cannot mount a broader directory.
Use `$$(NAME)` to include the literal text `$(NAME)` in an expression.

### Dedicated local devices on Linux

Use a static `local` PV with `Retain`, affinity to one worker, the direct
`/dev/<name>` of a dedicated whole disk and matching PV and PVC modes.
Use crun on Linux with disk sequence numbers (Linux 5.16 or later).
Reserve the disk exclusively for that PV. Never assign a boot, shared,
partitioned or user disk. Stop automounters and exclude other writers,
including writers to a loop device's backing file. A kernel exclusive
open cannot fence every outside write. Privileged containers can already
access host devices and bypass device restrictions.

Binding alone grants no device access. As root, create
`<node-dir>/local-media` with mode 0700. Verify ownership independently
on the worker, then atomically install a root-owned, mode 0600 file named
`<major>:<minor>.json` in that directory. Match the live PV UID,
`/proc/sys/kernel/random/boot_id`, the kernel device name and decimal
device number, `blockdev --getdiskseq` and `blockdev --getsize64`.
For example, a registration for an **existing** ext4 filesystem on
a disposable loop could look like this.

```json
{
  "pv_uid": "06c980e9-4347-48cf-b79b-b59b5efea7a2",
  "boot_id": "99f62151-8047-4ed7-8c85-87f579df5a5a",
  "path": "/dev/loop7",
  "device": "7:7",
  "diskseq": 43,
  "bytes": 20971520,
  "mode": "Filesystem",
  "uuid": "11223344-5566-7788-99aa-bbccddeeff00",
  "format_blank": false
}
```

- For `Block`, set `mode` to `Block`, omit `uuid`, `format_blank` and
  `grow_to`, and leave `local.fsType` unset. Use `volumeDevices` only in
  containers that need the disk. Request read-only access on the Pod's
  PVC source. The agent never formats or mounts a raw device.
- For `Filesystem`, omit `local.fsType` or use `ext4`. Supply the exact
  lowercase filesystem UUID. The worker needs util-linux `wipefs` to
  inspect signatures. Failed probes, warnings, unknown data, competing
  mounts and identity changes stop preparation.
- A Pod requesting an SELinux label needs an enforcing worker with
  container policy installed. For ext4 the agent checks the mount context
  and the root inode label on publication and recovery. Concurrent consumers
  must share the same file label. The agent rejects recursive relabeling.
  A `local-media` record takes precedence over the separate
  [preformatted registry](runtime-integrations.md#register-dedicated-filesystems).
  Register each disk in only one place.
- **First format writes the entire disk.** Only on a newly allocated,
  disposable, all-zero 16–256 MiB disk, choose a fresh UUID and explicitly
  set `format_blank` to `true`. Start with a writable claim. The agent
  serializes preparation, checks every byte twice and builds a private
  image with `mkfs.ext4` from e2fsprogs. Allow space for the full image
  under the node directory. The agent syncs the primary superblock last.
  Inspect partial writes offline if preparation stops. Never erase an
  unrecognized disk to force a retry.
- Keep the assignment unchanged until the last consumer exits. Concurrent
  writers should use the same `fsGroup`. A reader can join a writer through
  a read-only clone. A writer may have to wait for a read-only first mount
  to exit. After a process restart the agent verifies recorded mount identities.
  After a host reboot or loop reassignment recheck ownership and register
  the new identity before recreating consumers. Remove the record only
  after teardown. Deleting it cannot revoke a running container.

#### Inspecting publications after a worker restart

Keep the node directory private and persistent. A Pod can disappear from
the API while its containers still hold devices. Before reassigning a disk,
check the runtime, the worker's mount table and the following paths under
`<node-dir>`. Use the original Pod UID even if a new Pod has the same name.

- For Block, `pods/<pod-uid>/volumeDevices/kubernetes.io~local-volume/<pv-uid>`
  links to the registered device. Inspect the link with `readlink`. The
  worker uses an exclusive descriptor for crun. A link alone cannot prove
  that a device number still refers to the same disk.
- The matching record in
  `plugins/kubernetes.io/local-volume/volumeDevices/<major>:<minor>/<pod-uid>`
  preserves the assignment across process restarts. A conflicting assignment
  blocks publication, including a change to Filesystem mode. Leave these
  records in place until the worker has removed the old containers and
  reconciled their mappings.
- For registered ext4 devices, inspect the mount at
  `pods/<pod-uid>/media-volumes/<volume>/mount` and any binds at
  `pods/<pod-uid>/volume-subpaths/local~<volume>/<container>/<index>`.
  Each container start resolves the requested subPath beneath the verified
  mount and replaces a detached bind. The selected object must stay on that
  filesystem. A missing path on a read-only publication fails startup.

After deletion, verify that the old Pod's links, records and mounts are
gone. Other consumers can still have their own publications. If cleanup
stalls, check for busy or unexpected mounts and mismatched identities.
Never recursively delete a mounted Pod directory or use an old device link
to authorize a new assignment.

#### Online ext4 growth

Use an expandable `kubernetes.io/no-provisioner` class and a writable
`ReadWriteOnce` or `ReadWriteOncePod` claim. Before mounting, add
`"grow_to": 31457280` for a planned increase from 20 to 30 MiB. Use exact
byte sizes aligned to the filesystem block size. Increase the PVC request,
extend the **same** backing disk out of band and update the PV capacity.
The administrator sets PVC `status.allocatedResources.storage` to that size
and `status.allocatedResourceStatuses.storage` to `NodeResizePending`.
The worker checks both UIDs and the mount, grows ext4 online and verifies
the synced superblock before acknowledging capacity. Check the data and
available space again after remount. Shrink, raw expansion and resizing
a filesystem behind an administrator-mounted directory are unsupported.

### Upgrading existing static local PVs

New static `local` PVs record `storage.litek8s.dev/local-backing: declared-path`
on creation. Earlier agents used a runtime volume named `litek8s-pv-<pv-name>`
for arbitrary `spec.local.path` sources. Some development builds mounted the
declared path. An existing unmarked PV keeps its claim binding and waits for a
backing choice before the next mount. Older agents cannot mount these PVs through
the upgraded API server. Upgrade the API server and the affected workers before
resuming workloads.

Stop writers and verify a known checksum or backup against the data on the
owning node. Select `legacy-runtime` if the runtime volume contains the data,
or `declared-path` if `spec.local.path` contains it. For crun, the existing
runtime volume is under `<node-dir>/crun/volumes/litek8s-pv-<pv-name>`.

```sh
kubectl annotate pv "$pv" storage.litek8s.dev/local-backing=legacy-runtime
```

The choice is fixed for the PV's UID. With `legacy-runtime`, a mount fails
if the named volume is absent from that node. To migrate to declared-path
backing, stop writers, copy the legacy files into the intended host directory,
verify the copy against the original, and create a fresh `Retain` PV for the
directory. Prebind a fresh claim, mount it read-only and verify the checksum
before resuming writers. Keep the legacy data until the migration is verified.

## Reclaim policies

- `Retain` leaves the PV `Released` after claim deletion and keeps the files
  even if you delete the PV object. Its original claim UID remains on the
  PV. A claim created with the same name has a new UID.
- `Delete` is the default for the bundled class. A bundled PV stays
  terminating until its owning agent confirms storage removal. A disconnected
  agent or an older agent that lacks reclaim support leaves that PV pending
  deletion. Bring the worker back with a compatible agent so cleanup can
  finish. In a Raft cluster the API server holding the worker's connection
  delivers the committed reclaim request, including across a leader change.
  A claim completed before the PV UID was recorded still protects that
  volume, including when `claimRef` is empty, while the claim stays Bound.
  A Lost claim that never recorded a PV UID does not identify a replacement
  that reused the name. Reclaim waits until an active claim is gone or the
  controller records the same PV UID. A scheduled Pod that still names the
  claim also waits, including when a foreign `claimRef` has marked that
  legacy claim Lost. The Lost claim itself does not hold a replacement.
  A reclaim request already stored by an older leader is checked again
  against those holders before its data is removed, including when a
  follower delivers it after a leader change. An older agent that reads the
  PV by name after that dispatch receives it only while those holders are
  still gone. A name-only volume delete from an older server is not
  authorization: the agent leaves the backing in place. An older server
  that cannot answer the UID and holder check leaves reclaim pending.

A terminating bundled PV can still switch from `Delete` to `Retain` while
`kubernetes.io/pv-protection` is present. Once the controller removes that
finalizer, storage removal may already be in progress and the policy is frozen.

Deleting an in-use local claim waits for its scheduled Pod objects to be
removed, including Pods in `Succeeded` or `Failed`.
For a planned move with both nodes reachable, use
[`litek8s volume move`](clusters.md#moving-a-volume-to-another-node). A
backup is needed when the original disk is permanently lost.

## Restore from an off-node backup

1. Before failure, quiesce application writes and use the application's
   backup procedure or archive the mounted files. Save the claim spec,
   storage class and workload configuration alongside the backup. For the
   single-file example below, run these from a shell on another machine
   while the quiesced volume is mounted at `/data` in the backup Pod:

   ```sh
   umask 077
   kubectl -n db get pvc data -o yaml > data-pvc.yaml
   kubectl -n db exec backup -- tar -C /data -cf - . > data.tar
   kubectl -n db exec backup -- sh -ec 'cd /data; sha256sum sentinel' > data.sha256
   tar -tf data.tar
   ```

2. When the source is permanently lost, fence it so it cannot restart its
   old workload. Pause any GitOps reconciler and scale or stop the application.
   Remove the lost Node and wait for its old Pods to disappear. A new Pod
   using the original bound claim waits for the old PV's node affinity.
   Save the old PV manifest and patch it to `Retain` before deleting the
   original claim.

   ```sh
   pv=$(kubectl -n db get pvc data -o jsonpath='{.spec.volumeName}')
   kubectl get pv "$pv" -o yaml > old-pv.yaml
   kubectl patch pv "$pv" --type=merge -p '{"spec":{"persistentVolumeReclaimPolicy":"Retain"}}'
   kubectl -n db delete pvc data --wait
   kubectl wait --for=jsonpath='{.status.phase}'=Released "pv/$pv"
   ```

3. Create a fresh claim with the required access modes, StorageClass and
   capacity. Use the original claim name if the workload expects it, such
   as a StatefulSet replica. Omit the old `spec.volumeName`, UID, status and
   binding annotations. For a claim using the bundled class, create a
   temporary restorer Pod that mounts it at `/data` and selects the healthy
   replacement node by its `kubernetes.io/hostname` label. Let the scheduler
   assign the Pod. Wait for the new claim to bind to a new PV and verify
   that the restorer is running on the replacement.

4. Restore the archive, preserving ownership and permissions where needed
   by the application. Check the data before bringing writers back.

   ```sh
   kubectl -n db exec -i restore -- tar -C /data -xf - < data.tar
   kubectl -n db exec -i restore -- sh -ec 'cd /data; sha256sum -c -; sync' < data.sha256
   kubectl -n db delete pod restore --wait
   ```

   If extraction or verification fails, keep writers stopped. Recreate
   the fresh target on clean storage and retry from the saved archive.
   Keep the backup and the released PV record until the application's
   own checks succeed. If the old disk is recovered, verify its contents
   offline before considering a rollback.

## Acceptance fixture

On the disposable Spec 12 cluster, run the baseline Pod, agent and server
restart case first. Then run reclaim and permanent loss with the VM hook.
The loss case removes one disposable worker VM and its disk.

```sh
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
# Use bench/spec12-upstream.sh for the Kubernetes reference cluster.
SPEC12_RESTART_HOOK="$PWD/bench/spec12-cluster.sh" \
  compat/run.sh --tiers W1 --only workflow_pvc_recovery
export SPEC12_VOLUME_HOOK="$PWD/bench/spec12-volume-hook.sh"
compat/run.sh --tiers W1 --only workflow_local_pvc_reclaim,workflow_local_pvc_restore
```

The same scenario uses the pinned Kubernetes v1.33.13 reference fixture's
local-path provisioner. The bundled case additionally requires the PV to
show deletion in progress while the worker is offline. The Kubernetes PV
controller tracks the claim UID, leaves a retained PV `Released`, and
delegates deletion to the owning volume plugin.
[Kubernetes v1.33.13 PV controller](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/persistentvolume/pv_controller.go#L528)

### Static local backing upgrade fixture

Use [the upgrade fixture](../bench/spec12-static-upgrade.sh) on an already
running disposable bundled Spec 12 cluster. Set `BENCH_WORK` to the
cluster's scratch directory. Use a separate cluster started with the named
starting binary for each command.

```sh
# Starting commit 608ca9c730775322e65f6745588c4102803b647a
bench/spec12-static-upgrade.sh legacy-runtime "$historical_bin" "$candidate_bin"
# Starting commit 16c1f6f4430736cf1e72803948c9c1a1f71b1046
bench/spec12-static-upgrade.sh declared-path "$piece2_base_bin" "$candidate_bin"
```

The fixture checks the kube-system UID, owned VM processes, and running
binary hashes before using the cluster. It writes distinct same-length
sentinels to both backings, checks that the upgrade preserves the claim
and PV UIDs, and verifies the mount guard, immutable selection, and checksum
after Pod replacement. A fresh static PV checks that a live Node label
update permits the correct worker to mount the declared path and that the
same label on a different worker fails the `metadata.name` affinity term.
The fixture removes its objects, labels and sentinel data and leaves the
running cluster on the candidate binary.

### Planned move fixture

Run [the planned move fixture](../bench/spec12-planned-move.sh) against an owned
disposable bundled Spec 12 cluster whose nodes run the candidate build. Set
`BENCH_WORK` and `KUBECONFIG` to that cluster and pass the candidate's host CLI.

```sh
for scenario in unsupported-source unsupported-target wrong-target-hostname finished-holder \
    dropped-copy-acl late-source-write changed-destination changed-destination-xattr success; do
  bench/spec12-planned-move.sh "$PWD" "$host_bin" "$BENCH_WORK/move-$scenario" "$scenario" || exit
done
```

The negative cases check runtime preflight on either endpoint, destination
hostname affinity before writers stop, a finished Pod holding the old claim,
a missing default ACL before cutover, a write during the old claim's drain,
and data or xattr corruption before mount verification. The success case
checks both replacement UIDs, destination affinity, file contents, POSIX
access and default ACLs, and a binary xattr through the resumed workload's
mount. It also verifies removal of the source. Failure cases check the
retained copies before deleting their namespace.
