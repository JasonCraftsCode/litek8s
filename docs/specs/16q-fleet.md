# Spec 16q · Node inventory, cluster membership and maintenance

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16f](16f-rolling-upgrades.md), [16h](16h-artifact-trust.md)

The [worker drill](../spec16-qualification.md) moves a standalone worker to A, then B, back to A and finally out of both clusters. The source can defer removal on a disruption budget or warn about capacity. The four-host fixture waits for a replacement Pod on another worker and verifies that old worker credentials no longer work. A manager outside both clusters inspects the result of each interrupted enrollment.

## One machine throughout its lifetime

Manage a machine whether it runs alone, belongs to a cluster or is moving between clusters. An operator can inventory, maintain and upgrade its OS in any of these arrangements. Leaving a cluster preserves fleet enrollment, maintenance history and the ability to manage the host.

[One or more fleet managers](16t-multiple-fleets.md#where-fleet-managers-run) can run outside all managed clusters. A machine keeps its fleet identity through a change of Kubernetes leader or fleet manager.

**Today.** [Cluster files](../clusters.md) support installation and worker removal. The leader can assess a worker join, leave or maintenance request. The external client previews a transfer using a timestamped inventory. [Rolling maintenance](../clusters.md#rolling-maintenance) still requires a managed Node. Standalone updates and resumable transfers remain proposals.

## Inventory first

Start with a [read-only inventory](16t-multiple-fleets.md) outside the litek8s server and node agent. Give each enrolled machine a stable ID and a revocable management credential independent of any cluster. Keep the record in the fleet or host manager so it survives removal of the Kubernetes Node. Hostnames, addresses and Node names may be reused.

| Inventory | What the operator sees |
| --- | --- |
| Machine | ID, owner, site, architecture, CPU, memory, storage, devices and connectivity |
| Software | Current and desired OS and kernel, boot ID, runtime and litek8s versions when installed, available updates and pending reboot |
| Membership | Desired and verified current cluster, role and cluster-specific Node UID, or confirmed standalone status. Show transfer progress and blockers separately. |
| Maintenance | Health, last contact, report source and age, maintenance window, pending work, last result and history |

A standalone host can run without Kubernetes. A machine running its own single-node cluster also belongs in the inventory. Apply cluster safeguards to that cluster, including downtime and recovery planning. An offline machine keeps its last confirmed membership with a stale marker. Loss of contact never makes it available for reassignment.

## How the cluster responds

The fleet manager asks the cluster to add a machine, release a member or prepare it for maintenance. The cluster decides whether it can proceed. Send the request through the cluster API to the current control-plane leader. Include the operation ID, plan generation, cluster and machine IDs, requested role and, for an existing member, the expected Node UID. Match each response to the request and its current step.

| Cluster response | Example | Fleet manager action |
| --- | --- | --- |
| Accept | The requested worker role is allowed. | Start the approved step and follow its progress. Wait for separate confirmation of completion. |
| Warn | Removing this node will leave only one eligible worker. | Show the impact. Resolve the warning through policy or operator acknowledgement for this plan. Wait for the cluster to accept the step. |
| Defer | A disruption budget protects the last ready replica. | Pause and show what must change. Ask again after another replica is ready. |
| Refuse | The cluster disallows this role or the Node UID has changed. | Stop the operation. Require a corrected request. An acknowledgement cannot override a refusal. |

Return a reason code, affected resources and an actionable explanation with each warning or blocker. Recheck conditions before acting and report changes during the operation. If an eviction fails after approval, report the blocked drain and keep the host attached. A timeout, stale response or lost connection never grants permission to proceed.

## Join, leave or move

Support standalone → cluster, cluster → standalone and cluster A → cluster B, including a return to A. Let the operator choose any authorized, compatible cluster through its adapter. Start with workers on two independent litek8s clusters. Qualify other Kubernetes distributions and control-plane roles separately. Show unsupported combinations before changing either side.

1. **Preview.** Bind the plan to the observed membership and the identities of the machine and all affected clusters. Ask each affected cluster to assess its part without changing state. For a move, check that B would admit the machine before A starts draining it. Check permissions, compatibility, capacity, data dependencies and the last safe rollback point. Serialize transfers, OS upgrades and maintenance on the same machine.
2. **Leave, if attached.** Request removal from the source. It stops new placement, respects disruption budgets and verifies replacements through the [drain procedure](16f-rolling-upgrades.md). Wait for it to confirm the node is safe to detach. Account for local workloads, volumes and writers before release. A node move does not migrate applications or erase disks. Plan [data and workload migration](16r-migration.md) separately. Control-plane removal also requires a safe handoff, backup and quorum checks.
3. **Confirm release.** Stop the source agent, revoke its cluster access and verify removal of its Node registration, routes, mounts and active workload state. Isolate retained source data and credentials from the next installation. Preserve fleet access and unrelated host services. Both the host and source cluster must confirm that the source can no longer assign work before the manager records the release. Finish here for a standalone target.
4. **Join, if requested.** Ask the destination to recheck admission and authorize enrollment. Use fresh, scoped credentials. The destination verifies the new Node UID, role, runtime, networking, policy and readiness before admitting workloads. Record membership from its confirmation. Never copy cluster credentials or reuse a previous Node identity.
5. **Recover.** Persist each verified step outside both clusters. After interruption, retrieve the operation by ID and inspect the host and both memberships before retrying. Repeating the same request must resume or return its result without repeating completed work. If enrollment fails after release, keep the machine managed and unavailable for scheduling until the partial join is reconciled. Return to the source through a fresh authorized join. Never let two clusters control the same worker.

## OS upgrades and node maintenance

Use an existing host manager or an optional client to pull signed, expiring plans and apply them during maintenance windows. Start with Linux systemd hosts and one OS updater. Track OS patches, upgrades, reboots, repairs and litek8s upgrades independently. Allow a maintenance hold until an operator releases the machine. Inventory access grants no shell, reboot or enrollment rights.

- **Standalone.** Check local services, data and recovery options. Run the approved work without a cluster API or a temporary Kubernetes installation. Verify the installed version, boot ID after a reboot, service health and renewed fleet contact.
- **Cluster member.** Request maintenance from the current cluster and wait for its clearance before a disruptive host change. It owns cordon, eviction, capacity and readiness checks. The host manager owns the OS change and reboot. Verify host health and cluster readiness before restoring the previous scheduling state. Keep membership intact for routine maintenance.

Give each machine one maintenance owner. Limit each grant to that machine, the approved operation and its time window. Block unattended updates if the host manager cannot enforce exclusive ownership or honor a required drain. Persist the highest accepted generation and result. Reject expired, replayed or conflicting plans. If an updater loses its reply, inspect the installed version and boot ID before retrying.

Use [pilot groups and stop controls](16t-multiple-fleets.md) for larger updates. Keep interactive access through tools such as MeshCentral optional.

## Behavior during a partition

| Workload | Local decision | Before resuming |
| --- | --- | --- |
| Existing local service | Continue where policy permits using verified cached dependencies. | Reconcile desired revision and remove stale routes. |
| Agent with delegated authority | Bound local execution by the remaining lease and deadline. Deny new privileged actions without fresh authority. | Revalidate identity, attempt ownership, budget and checkpoint. |
| Exclusive writer | Stop writes when the storage lease expires. Block replacement until the former writer is fenced. | Verify exclusive ownership with the storage backend. |

Bound offline queues on disk. Reconcile current state and discard superseded commands on reconnect. Keep local boot, scheduling and recovery independent of the fleet service. For sites that need autonomous scheduling during long outages, prefer independent clusters so quorum does not depend on the link between sites.

No fleet database, poller or resident client is required on a standalone litek8s installation.

## Acceptance tests

- Inventory a host without Kubernetes, upgrade its OS and reboot it. Join A, perform maintenance in place, move to B, return to standalone and rejoin A. Verify one continuous inventory record, fresh Node identities, retained history and rejection of former credentials.
- Have B refuse the requested role. Verify that A keeps scheduling on the node. Then let B accept the preview. Have A warn about reduced capacity. Acknowledge the warning, then block an eviction during the drain. Verify that the manager shows each reason and waits for A's clearance before detaching the node.
- Block a move on a denied eviction, local writer or unreachable source. Interrupt after release and during enrollment. Resume without duplicate membership, lost data or unintended scheduling.
- Run a maintenance plan separately through the reference client and an existing host manager. Lose a reboot reply, restart the manager, disconnect the pilot site, expire a grant and change the plan. Verify one reboot, bounded storage, no concurrent writer, a paused next wave and local recovery while disconnected.

## Code and tests

[Cluster lifecycle](../../src/cluster.rs) · [Maintenance](../../src/cluster/upgrade.rs) · [Remote installation](../../src/remote.rs) · [Enrollment](../../src/kube/join.rs) · [Node lifecycle](../../src/kube/controllers/node_lifecycle.rs) · [Cluster fixture](../../bench/cluster-e2e.sh)
