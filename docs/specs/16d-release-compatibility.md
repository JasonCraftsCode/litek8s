# Spec 16d · Release compatibility

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — No other Spec 16 prerequisite.

The [compatibility drill](../release-compatibility.md) builds 0.2.28 from its pinned commit and replaces a voter while the other two accept writes.

## Compatibility contract

Today the [limitations](../limitations.md) allow incompatible 0.x formats and the [security policy](../../SECURITY.md) covers the latest release. Before designating a production release, publish supported source and target builds, a dated security maintenance window, end-of-support notices and an emergency patch and key recovery procedure. Start by qualifying one adjacent release pair. Treat skipped releases as unverified until tested.

1. Inventory API and CRD versions, agent protocol features, monitor state, guest assets, WAL, Raft entries and snapshots, etcd values, CSI journals and encryption keys. Give each format a reader range, writer version, migration step and downgrade boundary.
2. Stage compatible readers first. Negotiate features across voters, learners and workers before activating new writes. Block incompatible joins and downgrades before mutation. Record migration progress durably so a restart can resume without duplicating changes.

**Exit test.** Use fixtures from released binaries. Exercise old worker with new server, mixed control plane, restart during conversion, rollback before activation and an attempted downgrade afterwards. Verify data and identities after restoring an older backup in isolation. Publish the exact last reversible step with each release.

## Code and tests

[`src/kube/agent/protocol.rs`](../../src/kube/agent/protocol.rs) · [`src/kube/ha/types.rs`](../../src/kube/ha/types.rs) · [`src/kube/store.rs`](../../src/kube/store.rs) · [`dev/release/package.sh`](../../dev/release/package.sh)
