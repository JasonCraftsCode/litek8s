# Spec 16f · Rolling upgrades

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16d](16d-release-compatibility.md), [16e](16e-recovery.md)

The [upgrade trial](../spec16-qualification.md) checks container identity and monitor adoption across a binary replacement. The leader controller now stops with its server. A [separate worker trial](../../bench/spec16-worker-reboot.sh) tests blocked eviction, replacement readiness, a real guest reboot and resuming the same maintenance plan.

## Worker maintenance first

**Roll workers and hosts.** First test in-place agent replacement with unchanged container IDs. For a reboot, cordon, check local data and replacement capacity, call the [Eviction API](https://kubernetes.io/docs/concepts/workloads/pods/disruptions/), respect disruption budgets and wait for healthy replacements. The [API](../../src/kube/server.rs) already checks budgets on eviction. Pause on refusal. [Worker removal](../../src/cluster.rs) also uses eviction, then uninstalls the agent. For routine maintenance, preserve membership and verify the new boot and runtime before restoring scheduling. Expose the resumable plan to the [fleet client](16q-fleet.md). Keep scheduling decisions and budget checks in this workflow.

Persist the original cordon state, host identity, boot ID, phase and target version. Re-read them on retry. Stop before eviction for an unreplicated local writer without a recovery plan. Treat a disruption-budget refusal as a pause and never substitute deletion. Restore the original scheduling state after verification.

## Planned handoff

**Roll the control plane.** Build on [embedded HA and the client load balancer](../ha.md). Preflight version skew, storage format, healthy quorum, backup and spare capacity. Replace one follower at a time. Let a fresh learner catch up before changing voters, preserve quorum at each step and check reads and writes through the stable endpoint. Implement and test planned leadership transfer before retiring the leader. Fence the old controller and drain its connections. Stop on failed health checks. Allow binary rollback only while the data format remains compatible.

Track application availability, API write gaps, watch reconnection and long-lived streams separately. A single WAL server needs a maintenance window or prior migration to HA. Existing leader-kill tests saw seconds of write interruption. Prove planned handoff under continuous reads and writes before claiming uninterrupted API access.

**Exit test.** Attempt a reboot with a blocking disruption budget, then add capacity and retry. Test an interrupted upgrade, failed learner, leader change and stale plan. Count lost acknowledged writes, failed requests, longest gap and duplicate controller actions separately. Require zero lost acknowledged writes and zero duplicate effects. Stop the rollout on a failed probe and follow the [format compatibility decision](16d-release-compatibility.md).

## Code and tests

[`src/cluster.rs`](../../src/cluster.rs) · [`src/kube/server.rs`](../../src/kube/server.rs) · [`src/kube/ha/mod.rs`](../../src/kube/ha/mod.rs) · [`tests/ha.rs`](../../tests/ha.rs)
