# Offline recovery sets

Use `litek8s server recovery` on a stopped server. The commands run without
an API and never start restored workloads. Use a trusted host, a private
working directory and a mounted off-node filesystem that supports atomic
renames, locking and fsync. Keep the previous set, its keys and its reader
until the replacement has passed a restore drill.

## Capture one consistency point

1. Stop all writers. Record the last acknowledged write number, the expected
   Secret and data checksums and the image digest independently. Quiesce the
   database, registry, forge and OpenBao together. Export each service with
   its own backup tool. Keep the configuration file or archive separate from
   storage keys. Include provider versions, CA trust, peer settings and the
   arguments used to start the server.
2. Stop the server and inspect its identity and storage. For encrypted storage
   add `--encryption-provider-config FILE` to inventory, export and restore.
   Keep that exact file separately. The set records its SHA-256 digest.
3. Include every PV, even retained and unbound volumes. The inventory shows
   PV UID, claim namespace, name and UID, CSI driver and handle. A missing
   bound PV or mismatched claim stops export. Follow the
   [local volume procedure](local-volumes.md) to produce a tar archive. For
   CSI use the driver's off-node snapshot export or a quiesced application
   copy. A snapshot handle alone cannot recover lost storage.

```sh
umask 077
openssl rand -out /secure/offline.key 32  # once per set, escrow outside the backup
litek8s server recovery inventory --data-dir /srv/litek8s > inventory.json
```

Use the returned CA hash, revision and PV UID in `plan.json`. The example
uses one volume and one database. Supply both maps explicitly. Use `{}`
only when there are no dependencies of that type. The operator owns the list
of application dependencies and the consistency of exported files. Every
declared file must be present and nonempty. Paths refer to regular files on
the export host. The `point` field names a transaction, timestamp or snapshot.

```json
{
  "ca_sha256": "REPLACE_FROM_INVENTORY",
  "revision": 123,
  "configuration": "/private/server-config.tar",
  "last_write": 42,
  "volumes": {
    "pv-data": {"volume_uid":"REPLACE_FROM_INVENTORY","path":"/private/data.tar","point":"write 42","format":"tar","reader":"tar"}
  },
  "applications": {
    "database": {"path":"/private/db.dump","point":"write 42","format":"pg_dump custom","reader":"pg_restore 17"}
  }
}
```

```sh
litek8s server recovery export --data-dir /srv/litek8s --plan plan.json --quiesced \
  --set /backup/site-42 --key-file /secure/offline.key > receipt.json
litek8s server recovery verify --set /backup/site-42 --key-file /secure/offline.key
```

Keep receipts and reports private. Each set uses AES-256-GCM with independent
random nonces, keyed chunk names, component checksums and an authenticated
`manifest.v1` published last. Repeat the same export to resume interrupted
uploads. It rechecks existing chunks and refuses to overwrite a complete
set. Verification checks all bytes and the logical store without connecting
to a cluster. It cannot validate application formats or recover absent
external keys. Use a new set and key for every completed backup.

## Refresh a quiet Raft cluster

Quiesce application writes first. On the **running leader**, use an
administrator context pinned to that server. Check the context and Docker
socket before running any clients. The TLS endpoint checks non-resource
`post` authorization and returns only the member name and applied index.

```sh
printf '{}' | kubectl --context "$LEADER_CONTEXT" create --raw /apis/server.litek8s.dev/v1/snapshot -f -
```

The endpoint waits for a newly written counted snapshot even below the
automatic threshold. Stop that member, run inventory and export with
`--raft`, and confirm that the reported index covers the response. Resume
the same member before taking another offline. On a restored cluster the
first `--cluster-init` publishes an indexed snapshot and purges the bootstrap
log before serving joins. After interruption, retry with the same flags and
directory. Keep the `raft/seed-pending` marker until the server removes it.

**Legacy transition.** The current reader accepts a stopped 0.2.28 plaintext
WAL without a pre-existing lock. A legacy Raft snapshot with no object count
cannot prove completeness. Never add a count by hand or submit it as an HA
upgrade backup. Before the first upgrade, schedule a maintenance window,
quiesce writes, take encrypted off-node copies of every stopped member and
the application data, and rehearse the original release in an isolated
network. Use a separate isolated copy of the complete quorum with the
candidate readers, verify the acknowledged writes and identities, then
request a fresh counted snapshot and rehearse the recovery set. A 0.2.28
leader lacks this endpoint. The initial transition requires offline
qualification before relying on the rolling upgrade workflow. Never point
a previous binary at converted data. See [release boundaries](release-compatibility.md).

## Restore to an isolated host

Disconnect access to the original cluster, upstream writers, cloud control
planes and production storage before restoring. Require an independent
network and storage fence. `--fenced` and `--quiesced` are operator
attestations. The WAL exporter also takes the server lock.

```sh
litek8s server recovery restore --set /backup/site-42 --key-file /secure/offline.key \
  --output /private/drill-42 --fenced > restore.json
```

The output must be new. A successful restore contains the server identity
and store under `server/`, the original `configuration`, and detached
`volumes/<pv>` and `applications/<name>` files. Nothing executes from the set.
Restore those files to **new** storage using the recorded readers, recreate
node topology or bind replacement claims, and review the configuration
before bringing up any controller. Do not reuse a live CSI handle.

- **WAL** restores every live object at its original revision and keeps the
  revision high-water mark. Use the restored server directory with the same
  [WAL policy](wal-encryption.md).
- **Raft** requires `--raft` on inventory and export. Use a stopped member
  with a recent counted snapshot. The recovery point is the applied snapshot
  index and revision in the receipt. Later log entries are excluded. Reject a
  snapshot older than the application's recovery point. Start **one** restored
  server with `--cluster-init` and the matching [Raft policy](raft-encryption.md).
  Enroll new peers. No previous term, membership, log or process is adopted.
- **External etcd** uses a logical snapshot from the fenced
  [storage export-etcd workflow](kubernetes-integrations.md#external-etcd).
  Pass `--etcd-archive FILE` on inventory and export with the corresponding
  identity directory. The operator must match the archive to that identity.
  Import the restored `etcd.json` into an empty isolated prefix using
  `storage import-etcd`. Protect these plaintext intermediate archives.
  Keep native etcd snapshots separately for full cluster recovery with
  [revision bump and compaction](etcd-encryption.md).

## Storage failure domains

| Storage | Topology and survival | Expansion, snapshots and clones | Encryption and retention |
| --- | --- | --- | --- |
| Scratch | Pod or node lifetime | Recreate, no persistent snapshot | Node policy, discard on teardown |
| Bundled local | One node and disk, survives Pod replacement | Check disk capacity, copy to a new claim | Encrypt disk and backup, retain a separate copy |
| Shared filesystem | Client loss if the server survives | Server or CSI capabilities | Check network and disk encryption, server backup policy |
| Replicated CSI | Only documented replica or zone failures | Driver expansion, snapshots and clones when supported | Driver keys, snapshot deletion policy, independent backup |
| Cloud CSI | Provider volume and zone constraints | Driver and provider APIs, verify cross-zone copy | Escrow key access and retain a copy outside the failure domain |

Changing the default StorageClass affects new claims. Before switching an
existing writer, restore or copy into a compatible new claim and verify it.
Exercise driver operations with [the CSI snapshot fixture](../bench/csi-snapshot-restore-e2e.sh).
Stop and fence the replacement before reverting. Preserve writes made after
cutover separately and reconcile them before the old writer resumes.

## Scheduled drill

Run [the drill](../bench/recovery-drill.sh) from an external scheduler on a
disposable host without source access. Use a different output path each time.

```sh
FENCED_RESTORE_HOST=yes bench/recovery-drill.sh /backup/site-42 /secure/offline.key \
  /secure/targets.json /secure/app-probe /private/run-42 /secure/storage-policy.yaml
```

Omit the last argument for plaintext storage. The trusted executable receives
`start OUTPUT`, `check OUTPUT` and `stop OUTPUT`. It owns the isolated service,
driver restore and teardown. Use `OUTPUT/staged` and the isolated kubeconfig
and Docker socket in the environment. Confirm the context and socket first.
On `check`, read a Secret, hash its decoded bytes and the restored data, pull
the image from the isolated registry and make a real application request.
Print one JSON object with `secret_sha256`, `data_sha256` (lowercase hex),
`pulled_digest` (`sha256:…`), `http_status` and numeric `last_write`. Keep
credentials out of reports. The targets file must include the two expected
hashes, `image_digest`, `head_write`, `max_lost_writes` and `max_seconds`.
The script checks for HTTP 200, matching evidence and last write, and writes
`report.json` with elapsed seconds and lost writes. A failed probe or missed
target fails the drill. It never authorizes cutover.
