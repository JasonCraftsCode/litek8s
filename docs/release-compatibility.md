# Release compatibility

The candidate pair is 0.2.28 (source commit `c6e4b89d`) and the 0.2.29
development line. The latter has changes beyond tag 0.2.29. Compare commit
and artifact hashes as well as version strings. Qualification covers the
plaintext WAL fixture in `tests/fixtures/compatibility/0.2.28.wal`. It is
one unmodified Secret record written through the HTTPS API by a build of
that release. Its sequence is 42, revision 56 and UID starts with 970a51bc.
Run `bench/release-compatibility/run.sh` from the checkout to build the
pinned release and test it against this branch. It uses temporary directories
and loopback TLS. It checks an old client joining and receiving a heartbeat,
a mixed three-voter write and follower reads, rollback before encryption
and a separate restore preserving Secret data and UID. Run
`dev/cargo test --lib compatibility::tests` for crash recovery and downgrade
refusal after activation. Skipped versions, mixed production clusters and
full application downgrades remain unverified. There is no production support commitment.

The same command stops one old voter, commits with the remaining quorum, upgrades the stopped voter and checks catch-up. It then exercises standalone WAL recovery and a three-voter Raft restore after a leader handoff. The drill deletes the original state, rejects an unfenced restore, a wrong key and a truncated manifest, checks seven acknowledged records and their UIDs on every restored server and verifies a new write. The application check restores a separately archived SQLite database, checks its integrity and reads it through a local HTTP endpoint. The fixture checks the bound volume objects separately. The [separate Linux guest trials](spec16-qualification.md) remount a volume in a fresh Pod and exercise a worker reboot after a disruption budget blocks eviction.

The compatibility drill also runs the full HA integration suite with worker output visible. It fails on a background task panic even when Rust reports a passing suite. It checks that the acknowledged-write and watch-resumption case ran to completion.

Each JSON result reports elapsed time, restore time and CPU seconds of the litek8s subprocesses. These are measurements of the disposable drill, not recovery guarantees.

## Check a stopped server

```sh
litek8s server compatibility --data-dir "$DATA" --target 0.2.29
litek8s server compatibility --data-dir "$DATA" --target 0.2.28
```

The check reads the local storage record and verifies plaintext WAL replay
for the older target. It cannot verify feature use, removed APIs or the
installed binary. An absent record denotes legacy input. Startup checks the
reader before opening storage. A WAL rewrite saves a staged record after
successful replay and before compaction. It marks the result active after
the atomic replacement and directory sync. Restart with the same storage
mode and keys to resume. Keep the complete stopped directory, PKI, keys,
configuration, volume exports and previous executable off the node.

**Last reversible step** for this pair is the verified plaintext WAL backup
before enabling a new policy, joining HA, changing storage, or using a new
API or node feature. After that step, restore the previous recovery set on
a fenced host. The original binary cannot enforce the new marker. Never
point it directly at active or partially converted data. Do not downgrade
a registered voter or learner in place.

## Format inventory

Generation 1 is the common envelope. Individual formats keep their own versions.

| Component | Read and write | Transition and rollback boundary |
| --- | --- | --- |
| Kubernetes API and CRDs | Served API versions from discovery, per-CRD served and stored versions | Keep old served versions until all clients switch and stored objects are converted. Revert before retiring a reader. |
| Worker | Agent v1, optional Hello features | Join checks both readers. Omitted offers get the legacy baseline. Only use advertised extensions. Drain before removing a required feature. |
| OCI monitor | Legacy PID or standalone v1, new records v1 | Adopt the recorded owner. Drain before removing its reader. |
| VM assets | Manifest, state and VMM control v1. Guest wire v2, exact guest release | Before upgrade or rollback, drain with the original release and wait for idle shared guests to exit. Replace the complete set together. If v1 guests remain live, restore the v1 package to drain them. |
| WAL | Plain JSON lines on both builds, AES-GCM v1 on the development build | Replay and rewrite under the new policy. Stop downgrade before the first encrypted write. |
| Raft entries and snapshots | Legacy entries, mutation guards 0–2 and Event guard 1, counted snapshots on the development build | All voters and learners must advertise each required guard. Keep the pre-activation snapshot and readers. |
| etcd | Current object JSON and optional AES-GCM v1 | Use a verified offline export and fresh prefix. No direct downgrade. |
| CSI | Current node journals and CSI 1.x driver registration | Finish detach and recovery with the original driver before changing readers. |
| Keys | Named AES-GCM readers, first configured writer | Add readers everywhere, switch writers, rewrite, then retire old keys after backup expiry. |

## Security maintenance and incidents

As of 2026-12-15 the 0.x security window runs from release publication
until the next release replaces it. Only the latest release receives fixes.
Publish the superseded version and end date in the replacement release notes.
No fixed production end date has been approved. For an emergency, isolate
affected nodes, report privately per SECURITY.md, verify the patched archive
and its provenance offline, canary on restored data and roll one node at a
time. If a signing key is compromised, revoke it and distribute an independently
verified replacement root before accepting updates. If a storage key is lost,
recover the matching key from separate escrow, test decryption on a copy,
then rotate and rewrite. Without a working key use the last decryptable set.
