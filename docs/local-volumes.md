# Backing up and restoring local volumes

The bundled `local-path` StorageClass delays provisioning until a Pod can
be placed on a node. The PersistentVolume (PV) pins later Pods to that node.
On crun, the data lives under `<node-dir>/crun/volumes/litek8s-pv-<pv-name>`.
Keep the node directory across agent and server restarts. The API server's
WAL or Raft backups contain Kubernetes objects. Back up the volume files
separately to storage that survives loss of that node.

## Binding and backing

A claim with `spec.volumeName` requests a particular PV. A PV can also
reserve itself for a claim by setting `spec.claimRef.namespace` and
`spec.claimRef.name` and leaving the UID unset. A compatible reservation
takes precedence over provisioning, including for `WaitForFirstConsumer`.
An incompatible reservation leaves the claim pending for the administrator.
Binding records the claim UID on the PV. An existing bound claim repairs
a cleared reservation on its PV. A missing PV or a conflicting identity
sets the claim phase to `Lost` and keeps its `spec.volumeName`.

- Bundled PVs use the generated `/var/lib/litek8s/volumes/<pv-name>` source
  and a single hostname affinity. This declaration maps to the runtime
  volume, including for existing bundled PVs and manually restored copies
  that use the same convention.
- A static `local` PV binds an existing directory at `spec.local.path`.
  Set node affinity to identify the nodes where that path holds the data.
  At mount time the agent checks the current Node object's name and labels.
- A static `hostPath` PV binds `spec.hostPath.path`. Supported types are
  `Directory`, `DirectoryOrCreate`, `File`, and `FileOrCreate`. An empty
  type accepts an existing directory or regular file. Set node affinity
  when the path is available only on particular nodes.

Static PVs require crun or containerd to mount. They use a single source
with an absolute path below the host root, no `..` components, and
`Filesystem` volume mode. Static mount options, filesystem formatting,
block devices, and `subPath` mounts are unsupported. Use `Retain` for static
backing. litek8s manages cleanup of bundled runtime volumes.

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

Run on a disposable crun cluster. Repeat with an independent data directory
for each starting commit, `608ca9c730775322e65f6745588c4102803b647a` (runtime
volume) and `16c1f6f4430736cf1e72803948c9c1a1f71b1046` (declared path).

1. On a worker, create an empty `/srv/spec12-static` and make it writable by
   the fixture. Create a `Retain` PV named `spec12-static` with `local.path`
   `/srv/spec12-static`, `storageClassName: ""`, `1Gi`, `ReadWriteOnce`, and
   an `In` expression on `kubernetes.io/hostname` for that worker. Reserve it
   with `claimRef: {namespace: default, name: spec12-static}`. Create a claim
   with matching class, size and access modes and `volumeName: spec12-static`.
   The historical `608ca9c` scheduler accepts this explicit volume name even
   if the claim reports `Pending`.
2. Create a BusyBox Pod named `static-writer` mounting the claim as `/data`
   and running `sh -ec 'printf "%s\n" static-upgrade-sentinel > /data/sentinel;
   sync; sleep 3600'`. Save the expected digest from
   `kubectl exec static-writer -- sha256sum /data/sentinel`. On the worker,
   verify the digest under the runtime directory for `608ca9c` and under
   `/srv/spec12-static` for `16c1f6f`. Put a same-length different sentinel
   in the other directory as a control. Delete the writer Pod and wait for
   it to disappear.
3. Restart the API server and agent with the candidate binaries, reusing
   the existing API and node data directories. Create a `static-reader` Pod
   using the same claim mounted read-only and running `sleep 3600`. Check
   that it is blocked with the explicit backing choice error. Confirm the
   API still serves the original PV and claim UIDs.
4. Annotate the original PV with `legacy-runtime` for `608ca9c` or
   `declared-path` for `16c1f6f`. Wait for the reader to become Ready and
   compare `kubectl exec static-reader -- sha256sum /data/sentinel` with the
   saved digest. Check the control sentinel on the other backing again.
   Restart the reader and repeat the checksum. A patch changing the recorded
   choice should return HTTP 422.
