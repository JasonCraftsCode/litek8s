# API object encryption in the standalone WAL

`litek8s apiserver --data-dir DIR --encryption-provider-config FILE` encrypts
selected API object values in `DIR/objects.wal`. The policy is read at
startup and requires persistent storage. The same policy works for
[embedded Raft](raft-encryption.md) and [external etcd](etcd-encryption.md).
Each backend uses its own durable format.

The file uses the Kubernetes v1.33.13 `apiserver.config.k8s.io/v1`
`EncryptionConfiguration` schema. The WAL supports `aesgcm` with base64
encoded 16- or 32-byte keys, and `identity` for plaintext. Startup rejects
`aescbc`, `secretbox`, `kms`, and 24-byte AES keys. The first provider in
the matching rule writes new records. When AES-GCM comes first, its first
key encrypts new records and any named key in the rule can decrypt its
matching records. Plaintext records for a selected resource require an
`identity` provider in that rule. Resources outside the policy use plaintext.
[Kubernetes v1.33.13 encryption configuration](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/server/options/encryptionconfig/config.go)

Use plural resource names, such as `secrets`, `deployments.apps`, and
`widgets.example.org` for a CRD. Wildcards are `*.` for the core group,
`*.example.org` for one group, and `*.*` for all groups. Put explicit
exceptions before a wildcard that covers them. Use `events` for Events in
both API groups. Keep key names unique within each resource's provider list.
Use a new name and newly generated key material for each rotation. Rotate
every 200,000 encryptions under the same key, following the upstream
random-nonce AES-GCM guidance. Count appends, compactions, and writes from
any other server using that key. [Kubernetes v1.33 provider guidance](https://v1-33.docs.kubernetes.io/docs/tasks/administer-cluster/encrypt-data/#available-providers)

The on-disk format is specific to litek8s's WAL. Each selected record includes
a versioned AES-GCM envelope and a random
nonce per encrypted record. The visible key name, resource, namespace, object
name and resourceVersion form part of the authenticated data. Object values
and selected-resource delete records use the same encryption path on appends
and compaction. File length, record order and the existence of objects remain
visible. The format protects individual values at rest. Treat the WAL directory
as trusted storage for replay ordering and completeness. API responses, process
memory, other server data such as TLS keys, and independently written
artifacts such as exports and logs have their own access controls.

## Enable encryption and migrate existing data

Keep the policy readable only by the service account and store backups of it
separately from WAL backups. For example, generate the first key in a protected
directory and set the policy to encrypt Secrets:

```sh
umask 077
wal_key="$(openssl rand -base64 32)"
cat > encryption.yaml <<EOF
apiVersion: apiserver.config.k8s.io/v1
kind: EncryptionConfiguration
resources:
- resources: [secrets]
  providers:
  - aesgcm:
      keys:
      - name: key-2026-01
        secret: ${wal_key}
  - identity: {}
EOF
unset wal_key
```

1. Stop the standalone API server and back up its data directory. Keep one
   writer per data directory. Restart with the existing flags and add
   `--encryption-provider-config /absolute/path/to/encryption.yaml`.
2. Startup replays the entire WAL using the configured readers, then rewrites
   live records through the current write providers. It syncs the new file,
   atomically replaces `objects.wal`, and syncs the directory before serving.
   This preserves object resourceVersions and the store's revision. As with
   ordinary WAL restarts, older watch clients can receive `410 Gone` and relist.
   A startup rewrite uses temporary disk space for one additional compacted WAL.
3. Verify that the server reaches readiness and that the expected objects and
   values are returned by the API. On a disposable fixture, inspect the WAL with
   `grep -aF 'litek8s:wal:aesgcm:v1:' DIR/objects.wal` and confirm that a known
   test value is absent. After a successful restart, remove the trailing
   `identity` provider for resources that must require encryption on read.
   Restart to apply the stricter policy.

The migration replaces the live WAL. Backups, filesystem snapshots, memory
dumps and blocks from the old file may still contain plaintext. Handle those
copies according to their original sensitivity.

## Rotation, backup, and recovery

1. Stop the server. Keep a consistent WAL backup and the policy that reads it.
   Put a fresh named key first within `aesgcm.keys`. Keep the previous key and
   any other keys needed to read retained records. Restart and verify readiness
   and readability. Startup compaction moves live objects to the first key.
2. After a successful restart, the active WAL needs only the new key for that
   rule. Back up the new active WAL and matching policy before retiring the
   old key from the running configuration. Retain keys for as long as any
   backups that need them are retained.
3. For a backup restore, stop the server and preserve the current data
   directory before changing it. Restore the quiesced data directory and
   use the policy and original keys that read that backup. Verify readiness
   and check representative objects. Restore an isolated copy first when
   rehearsing. Preserving the rest of the data directory preserves cluster
   identity, including the CA and service-account signing keys.

Startup and offline export discard an unterminated final WAL record as an
interrupted append. Invalid complete records, unknown encrypted record versions, missing
keys, and failed authentication stop startup before compaction. A stale
`objects.wal.tmp` is staging data and can be rebuilt from `objects.wal`.
If startup fails, preserve the live WAL and correct the policy or restore a
known-good backup. Removing the encryption flag while encrypted records remain
also stops startup. An append I/O error returns an error to the API caller
and fences future writes until restart. Earlier appends in a multi-object
operation can already be committed. An Event create or update can commit
before writing its other API representation. Event deletion records the
deletion timestamp before removing either representation. After restart,
cleanup resumes from that record and removes the two copies by UID. While writes
are fenced, `/readyz` returns `503 Service Unavailable` and the integrations endpoint reports
`storageReady: false`. Routine appends use the WAL's existing OS-buffered
durability model. The compaction and migration boundaries sync to disk.

## Roll back

For a key rollback, put the previous key first and retain the new key as a
reader until the restart and rewrite succeed. To deliberately return to
plaintext, stop the server and put `identity: {}` first in each affected rule.
Leave the old AES-GCM providers and keys in the rule so all records can be
read. Restart with the encryption flag and verify the rewritten WAL and API
objects. Stop again before removing the flag or using an older binary. The same
plaintext rewrite is required before importing the WAL into Raft or using
`litek8s storage export-local --wal` to prepare an etcd cutover. Apply the
appropriate access controls to the resulting plaintext WAL and export.

## Measure write and replay cost

Run these pairs against the same release build on a quiet host. Criterion
reports write time for each create and startup time for replay plus
compaction of a 10,000-object WAL. The encrypted cases use AES-256-GCM and
select every ConfigMap in the workload.

```sh
cargo bench --bench micro -- 'store/(create/wal|open_wal)'
```

Run at least three paired trials and record the median, spread, and absolute
delta. Use the same filesystem and cache conditions for all trials. The
envelopes add a nonce, authentication tag and base64 encoding overhead. Startup
also authenticates the old records and encrypts a new snapshot. This benchmark
covers the storage path. Use the paired API and footprint checks in
[Spec 12](specs/12-kubernetes-workflow-coverage.md) for the end-to-end gate.
