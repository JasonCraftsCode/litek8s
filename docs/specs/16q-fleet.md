# Spec 16q · Fleet and disconnected operation

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16f](16f-rolling-upgrades.md), [16h](16h-artifact-trust.md)

## Fleet client

Reuse the installer and [maintenance plan](16f-rolling-upgrades.md). Let machines pull signed plans during maintenance windows. Start with a canary group and provide a fleet-wide stop switch. Keep MeshCentral optional for interactive access. Enroll each machine with a revocable identity. Accept signed, expiring desired versions and maintenance windows. Persist the highest accepted generation and execution status. Reject replay, overlapping reboot owners and plans outside the authorized machine set. Start with Linux systemd hosts and one OS updater.

## Using an existing host manager

Allow a site's existing management agent to perform the same steps without installing another resident client. The cluster owns eviction and reports whether the node is drained. The host manager obtains a time-limited maintenance grant for that machine and operation, invokes the chosen updater once and reports the observed boot identity and version. The cluster checks readiness before returning the node to service. An inventory reader needs neither reboot rights nor shell access.

Test the same maintenance plan with the reference client and an external manager on separate runs. Lose the updater's reply and restart the manager. Require it to inspect actual boot state before retrying. Block unattended updates if the integration cannot respect the drain result or enforce a single reboot owner.

## Behavior during a partition

| Workload | Local decision | Before resuming |
| --- | --- | --- |
| Existing local service | Continue where policy permits using verified cached dependencies. | Reconcile desired revision and remove stale routes. |
| Agent with delegated authority | Bound local execution by the remaining lease and deadline. Deny new privileged actions without fresh authority. | Revalidate identity, attempt ownership, budget and checkpoint. |
| Exclusive writer | Stop writes when the storage lease expires. Block replacement until the former writer is fenced. | Verify exclusive ownership with the storage backend. |

Keep telemetry queues bounded on disk. Reconcile after reconnect using current state, discard superseded commands and resume interrupted operations once. Prefer independent clusters for sites requiring autonomous scheduling during long partitions. Coordinate revisions across clusters without sharing quorum over an unreliable link.

**Exit test.** Disconnect a site during a canary OS update, expire one grant and change the plan centrally. Observe no duplicate reboot, no concurrent writer and bounded disk use. Halt the next wave on failure. Verify a local recovery path with the fleet service unavailable.

## Code and tests

[`src/cluster.rs`](../../src/cluster.rs) · [`src/remote.rs`](../../src/remote.rs) · [`src/kube/controllers/node_lifecycle.rs`](../../src/kube/controllers/node_lifecycle.rs) · [`src/kube/agent/mod.rs`](../../src/kube/agent/mod.rs)
