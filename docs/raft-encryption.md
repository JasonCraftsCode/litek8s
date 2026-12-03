# API object encryption in embedded Raft

Pass `--encryption-provider-config FILE` to every embedded Raft member,
including `--cluster-init`, `--server`, and restarts of existing members. The
server loads the file at startup. Use the same resource selectors and the same
named key material on every member. An operator supplies the policy locally on
each member. The cluster join token and bootstrap response contain no storage
keys. See [the shared configuration syntax](wal-encryption.md) for `aesgcm`,
`identity`, resource selectors, and nonce-usage guidance. Count encryptions on
all members, including snapshot creation and receive-side rewrites.

Each member encrypts selected mutation commands as it appends them. The CRC
frame keeps its original length and checksum fields. The encrypted payload
starts with `\xfflitek8s:raft:entry:v1:` and carries the full Raft log ID and a
shared AES-GCM envelope. The authenticated data binds the log ID, object key,
and key name to the command. The command includes retry and precondition
fields, along with the object value when present. Blank and membership
entries, and commands for unselected objects, use the existing JSON encoding.
The leader sends mutations over the authenticated TLS Raft connection.

Snapshots carry the Raft header and one WAL-format record per live object.
Every new snapshot includes an object count, including plaintext snapshots
and initial snapshots seeded from the standalone WAL. The count catches
transfers cut short at a record boundary. Older snapshots without a count
remain readable. Their records are checked individually, and completeness at
a record boundary depends on the sender delivering the full file.

The receiver validates the transfer before submitting it to Raft and writes
an atomic snapshot with its local write policy. It syncs the snapshot and
directory before publishing state or allowing the covered log segments to be
removed from disk. Snapshot metadata, object keys, resource versions, key
names, and sizes are visible. Use normal access controls for the entire data
directory, including temporary files, and keep policy backups separate from
data backups. On startup, the server checks the retained snapshot and log
before removing abandoned snapshot staging files in the snapshot directory.

Raft log recovery repairs only a recognizable incomplete frame at the end
of the final segment, and only when verified entries or a durable snapshot
cover the recorded commit index. It stops and preserves the segment when
the frame boundary is ambiguous, when a complete frame fails validation,
or when later bytes indicate another frame. The commit index file can lag
and is insufficient by itself to authorize repair.

## Enable and rotate

1. For an existing plaintext cluster, back up a quiesced copy of each data
   directory. Upgrade every member to a Raft-encryption-capable binary before
   introducing encryption. Deploy AES-GCM first and `identity: {}` last in each
   selected rule, one member at a time. Keep quorum and verify `/readyz` and the
   expected API objects after each restart. During this roll, an unconfigured
   member can still append plaintext and cannot install an encrypted snapshot.
   Prefer a maintenance window without API writes when every member has to
   start enforcing encryption together. For `--cluster-init` migration from a
   standalone WAL, import a plaintext WAL as before. The Raft seed snapshot
   uses the supplied encryption policy. Treat `objects.wal.pre-ha` as plaintext.
2. For key rotation, first roll the new key to every member as a read key,
   behind the old write key. Then roll the same keys with the new key first.
   Either leader can fail over during the roll, and a snapshot from either
   order can be read once every receiver has both keys. The member's log appends
   and snapshot writes use its current first key.
3. Keep `identity` and old keys until all members have completed a new snapshot
   and the retained files no longer need those readers. Restart alone does
   not rewrite a log segment or a snapshot. Raft retains a recent log suffix
   and purges entire segments, so even a partially purged segment can require
   an old key. On low-write clusters this can take more than one snapshot cycle.
   Verify the actual retained files on every member or rehearse startup with
   the narrower policy on quiesced copies. Keep the readers for any retained
   backups separately. Roll the retirement only after these checks pass.

Startup with a missing key, the wrong key bytes, a selected plaintext record
without `identity`, or an unsupported complete record version fails before
starting Raft. Correct the policy and start again with the same files. A
receiver in this condition rejects the incompatible snapshot before Raft
changes its log. Restore a quiesced data copy with the matching policy and
cluster identity. For a rollback to a previous write key, restore it as the
first key and temporarily retain the newer key as a reader. For a plaintext
rollback, put `identity` first, retain the AES-GCM readers, and wait for new
snapshots and whole-segment purge on all members. Older binaries can mistake
encrypted entries for a damaged tail. Use a verified plaintext backup when
rolling back to a binary that predates this format.

## Spec 12 qualification

Use these exact comparison points for Piece 14b.

| Arm | Revision | Policy |
| --- | --- | --- |
| Fixed baseline | `9957e58db63f89eb5461bc0b66014456870ce702` | none |
| Prerequisite only | `fc3ac990cb49196d4f69b17945b5ede99b07b7c0` | none |
| Candidate control | Piece 14b commit | none |
| Candidate treatment | same Piece 14b commit | AES-256-GCM for Secrets |

The first two revisions run the same workload without a policy. The
prerequisite-only binary rejects the encryption flag in Raft mode. The
candidate control isolates the cost of changes to log scan, snapshot install,
and purge from the cost of encryption.

### Focused and upstream checks

```sh
cargo test --lib raft_encryption
cargo test --lib kube::ha
cargo test --lib wal_encryption
cargo test --test ha
cargo nextest run
KUBECONFIG=/path/to/isolated/config compat/run.sh --tiers L0,L1,E1 --out /path/to/new/results
```

For the stock reference, start disposable **Kubernetes v1.33.13** against real
etcd with the same `EncryptionConfiguration` shape selecting `secrets` and
leaving `configmaps` unselected. Pin `kubectl` to v1.33.13. Run the same E1
cases on stock and the Raft candidate. Separately create a Secret before
enabling encryption, enable `aesgcm` with `identity` trailing, and verify it
can be read. Write a second Secret, add a new read key, then promote it to first
and update both Secrets. Inspect only the etcd value prefixes for those two
keys after each write. Verify first key writes, the older key remains readable
until the records are rewritten, and wrong key material makes a matching
value unreadable. Include an explicit `identity` exception before a wildcard
and check that upstream rejects a rule masked by an earlier wildcard. The
reference behavior follows the pinned configuration parser and prefix
transformers. Upstream also accepts other providers and 24-byte AES keys.
The litek8s scope is the Piece 14a AES-GCM and identity subset. Evaluate Raft
segment format, startup failure, durability and snapshot transfer using the
candidate's own fixtures. Stock uses etcd and may start with a policy that
later fails when reading a value.
[Kubernetes configuration](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/server/options/encryptionconfig/config.go) ·
[Configuration validation](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/apis/apiserver/validation/validation_encryption.go) ·
[Provider and key order](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/storage/value/transformer.go)

### Same-host native comparison

Build release binaries independently at all three revisions with identical
toolchain, target, profile, linker and PGO state. Provide their absolute paths
to the native fixture. It starts three loopback-only, no-node processes and
later joins a fresh fourth member. It uses an isolated `LITEK8S_HOME` and
kubeconfigs. Keep the run directories private.
They retain fixture secrets and policies for inspection. The fixture uses the
same object bytes, API operations, rotation restarts, leader kill, lagging
member outage and restart schedule on every arm. Before retirement, the
treatment also checks rejected configurations on the stopped replica and
compares that replica's durable file hashes, including abandoned staging
files. It verifies staging cleanup at the next successful startup.

```sh
python3 bench/raft-encryption-workload.py "$FIXED_BIN" "$RUNS/fixed-1"
python3 bench/raft-encryption-workload.py "$PREREQ_BIN" "$RUNS/prereq-1"
python3 bench/raft-encryption-workload.py "$CANDIDATE_BIN" "$RUNS/candidate-off-1"
python3 bench/raft-encryption-workload.py "$CANDIDATE_BIN" "$RUNS/candidate-on-1" --encrypted
```

Start with a fixed-versus-fixed pair to establish jitter. Run at least three
paired trials per arm, reversing order between trials, on the same filesystem
and hardware under the same load and cache conditions. Preserve `results.json`,
member diagnostics, binary SHA-256 and source revision. Report median, spread,
and absolute deltas for write median and p99, startup/replay, failover to first
acknowledgment, lagging member recovery, snapshot observation and retained file
sizes. The snapshot timestamp includes continued writes and purge. Time build
and install in isolation as well when attributing a delta to those operations.
Record API throughput, watch latency, idle and peak CPU and memory with the
same sampling scope for all arms. Use the existing
[Spec 12 performance gates](specs/12-kubernetes-workflow-coverage.md#validation-and-resource-gates)
for the remaining Linux footprint and workload measurements.

The native evidence is complete when all members agree on the Secret's value
and revision, the post-failover write is acknowledged, the stopped voter
installs a snapshot beyond its last log index, and all three original members
restart after old key retirement. The fresh learner joins after compaction,
installs a snapshot, catches up to the latest revision, and becomes a voter.
During treatment its installed snapshot uses its local first key, which
differs from the sender's. The fixture removes the fourth member before the
original members retire the old key. Record the absence of the selected marker and presence of the
unselected marker in the qualifying treatment snapshot and log evidence. On
the controls the selected marker is visible on disk. Treat the focused Rust
tests, native trials, pinned stock runs, and broader Spec 12 gates as separate
evidence.
