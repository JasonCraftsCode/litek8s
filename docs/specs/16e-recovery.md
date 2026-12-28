# Spec 16e · Backup, restore and CSI

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16d](16d-release-compatibility.md)

The [ARM64 drills](../spec16-qualification.md) cover WAL and Raft recovery, a CSI hostpath snapshot and an encrypted etcd export with server identity and Secret. The [two-volume trial](../spec16-core.md) fences the source before restoring a payload, a receipt and an offline SQLite database. The replacement reads the acknowledged data and commits another transaction. Live multi-writer databases and cross-provider snapshots remain untested.

## First recovery drill

**Back up a recovery set.** Start with the documented stopped-server [WAL](../wal-encryption.md) workflow and a quiesced [local volume](../local-volumes.md) on one node. Add a consistent committed [Raft](../raft-encryption.md) export with fresh membership on restore and a separate [external etcd](../etcd-encryption.md) snapshot path. Include PKI, version, configuration, key references, volume-to-claim mapping and checksums. Coordinate database backups, registry blobs, forge and OpenBao snapshots. Encrypt off-node copies and keep recovery keys separately. Restore into a fenced, empty cluster with external writes disabled. Verify a Secret, a data checksum, an image pull and a real application request before cutover. Record recovery time and data loss. Test missing keys and corruption.

Start with an inventory and an offline export that can be verified without a running API. Record each component's consistency point, format, restore order and required reader. Reuse verified litek8s snapshot exports where possible. Resume interrupted uploads and publish the completed manifest last. A missing volume, unreadable key or skipped database must make the result incomplete.

## Storage responsibilities

Keep local-path for a self-contained node and [CSI and StorageClasses](../kubernetes-integrations.md#csi-and-local-storageclasses) for other backends. Use the driver's supported provisioning, attachment, snapshot, restore and expansion operations. Document which failures the storage actually survives. Changing the default class affects new claims. For existing data, verify a compatible restore or copy into a new claim before switching writers. Test recovery after losing the source node and access to its disks. A snapshot on those disks cannot pass that test alone.

Publish a matrix for scratch, persistent local, shared, replicated and cloud storage covering topology, expansion, snapshots, clones, encryption, retention and failure domains. Let drivers and backup tools supply those capabilities. Automate scheduled restore drills. Keep the previous recovery set and its readers until the replacement passes.

**Exit test.** Restore a known write sequence and report the last recovered write and elapsed time against operator targets. Repeat after a partial upload and with the original host unavailable. Prevent simultaneous writers when reverting to the original data.

## Code and tests

[`src/kube/controllers/csi.rs`](../../src/kube/controllers/csi.rs) · [`src/kube/agent/csi/mod.rs`](../../src/kube/agent/csi/mod.rs) · [`bench/csi-snapshot-restore-e2e.sh`](../../bench/csi-snapshot-restore-e2e.sh)
