# API object encryption in external etcd

Start the etcd-backed API server with `--encryption-provider-config FILE`.
This uses the [WAL policy's Kubernetes EncryptionConfiguration
schema](wal-encryption.md), resource selectors and provider order. Use
`aesgcm` with 16- or 32-byte keys and `identity` to read or write plaintext.
Use a unique name and fresh key material for each rotation. Protect the
policy file and keep recoverable copies of the keys separately from all
etcd snapshots. Follow the same 200,000-encryption rotation cadence as the
WAL, including all API writes, imports and rewrites under each key.
The canonical `events` selector protects both stored copies of an Event.

Each protected value includes its entire JSON object, including data,
metadata, annotations and managed fields. etcd keys and MVCC metadata
remain visible. The value uses the Kubernetes AES-GCM envelope and
authenticates the full etcd key path. litek8s retains its own key layout
and JSON object encoding. Move data between backends using the documented
[storage archive procedure](kubernetes-integrations.md#offline-cutover).
[Upstream AES-GCM transformer](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/storage/value/encrypt/aes/aes.go) ·
[Upstream etcd key authentication](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/storage/etcd3/store.go)

## Enable encryption and migrate live values

1. Back up the etcd prefix and local API identity. Prepare a policy
   with the selected resources, an AES-GCM writer, and a trailing
   `identity` reader for existing plaintext. With that policy the API
   can read plaintext and writes encrypted values. Startup verifies
   every live object before serving. Missing and incorrect keys, invalid
   ciphertext, or a missing plaintext reader stop startup.
2. Stop every API frontend using the prefix. Run the rewrite with the same
   etcd connection options as the API servers. Omit `--etcd-api-endpoint`.

   ```sh
   litek8s storage rewrite-etcd --data-dir /srv/litek8s/lab \
     --etcd-endpoints=https://etcd1.example:2379 --etcd-prefix=/clusters/lab \
     --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
     --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key \
     --encryption-provider-config /etc/litek8s/encryption.yaml
   ```

   The command acquires the API server's writer lease and verifies the
   live snapshot before writing. It replaces only values written with
   a different provider or key, comparing the source revision and
   writer token in each transaction. If either copy of a same-UID Event
   needs rewriting, both copies receive the same new revision in one
   transaction that checks both old revisions. This preserves the source
   of the logical Event, its finalizers and any pending deletion. If
   interrupted or fenced, run the command again with the original readers.
   Completed replacements are skipped on retry.
3. Restart with the same policy. Verify readiness and read representative
   objects. Have watchers relist at the new revision after an expired
   cursor. Continued and exact lists use the stored etcd revision, so
   retain readers for versions that are still accessible. Follow the
   [compaction procedure](#compact-before-removing-a-reader) before
   removing the plaintext reader.

## Resolve Event rewrite errors

If `rewrite-etcd` reports reversed legacy import authority, keep all API
frontends stopped. Run `storage import-etcd --repair-event-order` with the
original archive, the same prefix, and a policy that can read all live values.
The rewrite leaves both original Event rows available for the repair. Use
all old readers when retrying the rewrite because other rows may already
have been rotated. If an earlier binary rewrote the pair and the repair
rejects those rows, restore a pre-rewrite backup to an isolated etcd cluster.
[Offline Event repair](kubernetes-integrations.md#offline-cutover)

The etcd `--max-request-bytes` default is 1,572,864 bytes (1.5 MiB).
A paired request must fit both encoded values, including encryption
headers, plus both key paths, revision and writer comparisons, and etcd's
internal Raft request header. Two values that fit separately can exceed
this limit together. When a paired request fails, the error names the
Event in both API groups and reports the protobuf transaction size before
etcd adds its internal envelope.

For a size rejection, increase `--max-request-bytes` on all serving etcd
members to above the reported size with room for the Raft envelope and
any auth metadata. Ensure proxies on the etcd connection accept the full
gRPC request as well. Apply the setting through the etcd maintenance
procedure, then rerun the same offline command with the same prefix,
policy and readers, and the same archive and repair flag for an import.
A size rejection commits neither copy. A retry skips completed rewrites
and resumes an import from its existing progress marker. Raising etcd's
limit still requires the transaction to fit litek8s's 16 MiB gRPC message
limit. Keep the existing readers if the rewrite cannot finish.
[etcd request size limit](https://etcd.io/docs/v3.6/dev-guide/limit/) ·
[etcd 3.6.5 request handling](https://github.com/etcd-io/etcd/blob/v3.6.5/server/etcdserver/v3_server.go#L683-L712)

## Compact before removing a reader

After the rewrite, read the raw etcd revision from the header of a
linearizable range request against the prefix. Run these commands with
the maintenance identity and endpoint settings for that etcd cluster.
Coordinate compaction with every etcd client because it applies to the
whole cluster. Older list cursors receive HTTP 410 after compaction.

```sh
revision=$(etcdctl get /clusters/lab/ --prefix --consistency=l --keys-only --limit=1 -w json |
  jq -er '.header.revision | select(. > 0)') &&
  etcdctl compact "$revision"
```

litek8s adds a per-prefix offset to raw etcd revisions when it reports
Kubernetes `resourceVersion`. The offset is zero on an unimported prefix.
An import sets the offset to the source archive's revision to keep the
destination's resource versions above the source's. litek8s subtracts the
offset when resolving historical reads against etcd. Always give
`etcdctl compact` the raw header revision from the range request.

The rewrite covers current object values. Earlier values can persist in
etcd history, WALs, snapshots and storage blocks. Follow the etcd
maintenance procedures for compaction and defragmentation, and retain or
dispose of older backups under the controls their contents require.
[etcd maintenance](https://etcd.io/docs/v3.6/op-guide/maintenance/)

## Rotate keys, restore a snapshot, or return to plaintext

To rotate a key, put the new key first and retain every key needed for
live and historical reads. Provision the policy and its keys locally on
each frontend. The shared etcd frontend identity does not contain
encryption policies or keys. Run the same quiesced rewrite, restart and
verify access through each frontend. Once [earlier revisions are compacted](#compact-before-removing-a-reader),
remove the old key from the serving policy. Keep any keys required by
retained backups.

Restore the snapshot into an isolated etcd cluster using a revision
bump and `--mark-compacted`. Keep the original etcd prefix because it is
authenticated by the ciphertext. Copy the backed-up API identity into a
fresh data directory and supply the policy and keys that read the snapshot.
The backend marker in the source directory binds it to its original etcd
cluster ID. Verify readiness, readable objects, and client relists before
resuming traffic. [Recovery procedure](kubernetes-integrations.md#offline-cutover) ·
[etcd revision bump](https://etcd.io/docs/v3.6/op-guide/recovery/)

To return to plaintext, move `identity` to the front of each affected
rule and keep its AES-GCM keys as readers. Run the quiesced rewrite and
verify current values. Compact earlier revisions before removing the
encryption flag. Use a binary that understands paired Event rewrites when
serving a prefix that contains those records.

`storage import-etcd` and `storage export-etcd` accept the same
`--encryption-provider-config` flag. An encrypted import uses the
destination's write providers. For a resumed import, keep its original
archive and all readers for objects already committed. Exported archives
are plaintext and created with mode `0600`; protect them as you would
the decrypted data. [Cutover commands](kubernetes-integrations.md#offline-cutover)

## Piece 14c qualification

Run in a disposable, quiet Linux environment with etcd, etcdctl and
etcdutl **3.6.5**, kubectl **v1.33.13**, Python 3, OpenSSL, jq and Cargo. Use
the [fixture](../bench/etcd-encryption-e2e.sh) from the candidate revision
for all runs. Prepare release binaries with the same toolchain, build
flags, architecture and PGO setting. Use qualification-owned Cargo target
directories and fresh fixture state for each invocation. Build each litek8s
revision with the candidate checkout's `dev/cargo build --release --locked --bin litek8s`
and record its binary size and SHA.

| Binary | Revision | Fixture mode |
| --- | --- | --- |
| Fixed Spec 12 baseline | `9957e58db63f89eb5461bc0b66014456870ce702` | `plain` |
| Piece 14a only | `fc3ac990cb49196d4f69b17945b5ede99b07b7c0` | `plain` |
| Piece 14c candidate | Record the full implementation SHA | `plain`, `encrypted` |
| Stock kube-apiserver | `v1.33.13` | `upstream` |

```sh
export ETCD_ENCRYPTION_SAMPLES=1000
bench/etcd-encryption-e2e.sh plain /absolute/bin/litek8s-fixed
bench/etcd-encryption-e2e.sh plain /absolute/bin/litek8s-14a
bench/etcd-encryption-e2e.sh plain /absolute/bin/litek8s-14c
bench/etcd-encryption-e2e.sh encrypted /absolute/bin/litek8s-14c
bench/etcd-encryption-e2e.sh upstream /absolute/bin/kube-apiserver-v1.33.13
```

All modes use the same mTLS etcd version, sample count, API Secret
workload, ConfigMap control, snapshot restore and HTTPS timing client.
The candidate verifies writer exclusion, plaintext migration and
idempotency, old-key reads during rotation, revision-pinned lists across
restart, watch events and relist on restore, rejection of unreadable
values, and imports and exports. Stock Kubernetes uses API replacements
to migrate and the same AES-GCM policies to verify storage and read
semantics.

On the imported prefix, the encrypted fixture runs a Cargo test that
revokes the offline rewrite's lease immediately after its first committed
replacement. The fixture checks that the next write is fenced and that
the CLI retry rewrites the remaining old value while preserving the
already migrated value's etcd modification revision. It then compacts
the raw etcd revision, restarts with only the new key, and checks that a
previously readable historical list now returns HTTP 410. A separate
same-UID Event case interrupts a paired rewrite, resumes it, and checks
payloads, finalizers and deletion intent through etcd and WAL archives.
The fixture also rotates keys on two frontends with separate local policy
files and checks forwarding and writer failover.

Repeat the litek8s comparisons for at least three paired trials, rotating
the execution order. Save the fixture's JSON samples, release SHAs and
tool versions. Report median, spread and absolute delta for write and
write-to-watch p50/p99 and operations per second by phase. Compare
candidate plaintext to each plaintext control and candidate AES-GCM to
candidate plaintext. Record snapshot and rewrite duration and startup
to readiness with the same object population. Also run the standalone
WAL and external etcd regression gates.

```sh
cargo nextest run
bench/etcd-integration-e2e.sh /absolute/bin/litek8s-14c
bench/perf-compare.sh --pairs 3 9957e58db63f89eb5461bc0b66014456870ce702
bench/perf-compare.sh --pairs 3 fc3ac990cb49196d4f69b17945b5ede99b07b7c0
```

Record the process and full profile resource costs and the remaining
[Spec 12 gates](specs/12-kubernetes-workflow-coverage.md#validation-and-resource-gates)
with the candidate's review evidence.
