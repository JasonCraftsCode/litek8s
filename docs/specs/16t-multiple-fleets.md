# Spec 16t · Managing multiple fleets

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md), [16q](16q-fleet.md)

The [external manager example](../spec16-qualification.md) persists the current action before invoking an adapter. A lost reply triggers inspection. A fresh, fenced report of no effect is required before retry. The fixture uses one manager store and two independent clusters. Several writers on disconnected sites still require coordination.

Clients sharing a site journal can read its revision with `--status` and require it with `--expect`. A command for an earlier revision is rejected before the adapter runs. The revision detects changes. The operator still controls authorization.

The [site handoff example](../spec16-qualification.md#site-handoff) uses separate manager signatures and one local authority per machine. The site rejects expired commands and commands from former owners. It preserves unacknowledged actions for the next owner to inspect. Loss of the site journal and recovery across disconnected sites remain unqualified.

## Start with the machine inventory

Show the operator one row per [managed machine](16q-fleet.md), including hosts with no cluster. Preview a move from A to B or a maintenance window across both clusters and standalone nodes. Show current and desired membership, affected workloads, blockers, order of operations and recovery options in the CLI, TUI and MCP. Start read-only. Use the same inventory for later workload placement.

A fleet groups machines and clusters under an administrative policy. A site is where work can continue independently during a network outage. Keep a stable identity for each fleet, site, cluster and machine. Scope grants and signing authority per fleet. Selecting multiple fleets requires authorization in each. Labels narrow an authorized set. They cannot grant membership or privilege. A machine has one maintenance owner even when selected by multiple policies. Surface conflicting policies before execution.

## Where fleet managers run

One manager can serve multiple clusters and standalone machines. Multiple managers can serve separate fleets or share an inventory under independent grants. Operators can run managers on dedicated hosts, in a separate management cluster or on a managed control-plane node. The role requires no participation in a managed cluster's quorum or access to its leader's local files.

Record each cluster's ID, stable authenticated API endpoint, supported operations and last verified membership. For litek8s, use [HA request forwarding](../ha.md) to reach the current leader even after an election. Reach the machine through its authorized host management channel.

Keep fleet identity, inventory and operation checkpoints independent of any managed cluster's leader. A leader election leaves the maintenance owner unchanged. Changing managers leaves cluster leadership unchanged. If a manager goes offline, pause only new actions that require its authority. Local services and recovery continue. If a cluster API is unavailable, continue managing unrelated standalone hosts and defer changes requiring that cluster's approval.

## First integration

Read a dated host inventory from a machine manager and enrich it with Kubernetes Node data from the [cluster API](../clusters.md). Use a separate adapter for each source and match verified machine identities across them. A missing Node record cannot prove that a machine is standalone. Show conflicting reports and block affected actions until reconciled. Missing isolation evidence must exclude a machine from an isolated run even if the host is healthy.

The [experimental Fleet adapter](../spec16-qualification.md) calls its public read-only API and verifies host ID, UUID and fleet assignment. Cluster membership remains in the trusted inventory. Tests use synthetic responses over HTTPS. Qualify a live installation, maintenance status and continuity of identity across cluster changes before selecting a provider.

Pass the planner only the authorized inventory, requested operation and requirements. Its output lists the source revision, eligible targets and exclusion reasons. It needs no join, deployment or reboot credentials. Test swapping one source while holding those facts constant. Expect the same choices without restarting a site or changing the workload.

After the read-only preview, use a separately authorized client to request joins, removals and maintenance. Require the adapter to return the [cluster's decision](16q-fleet.md#how-the-cluster-responds) for each operation. If an adapter cannot do this, offer inventory only for that operation. Never use a host command to bypass a cluster refusal.

Watch the active operation through the API so the cluster can send warnings, progress and the final result. Show the cluster, affected node, reason and next action in the CLI, TUI and MCP. After a disconnect, read the latest status by operation ID before resuming. Close the watch when the operation ends. Avoid a resident fleet process or polling loop on each node.

For delivery, allow either an existing GitOps workflow or a direct Kubernetes client to consume an approved plan. Keep OS maintenance with the site's [host manager](16q-fleet.md). No fleet database or litek8s-specific agent is required by the planner. Exercise a [manager handoff](16r-migration.md) separately from replacing a cluster.

## Placement and execution

1. Report supported roles, OS, architecture, available resources, devices, isolation, connectivity, data location and last contact. Distinguish a managed machine from a [qualified worker](16s-platforms.md). Require operator approval for trust-sensitive attributes. A machine can participate in inventory and updates without accepting Pods.
2. Filter by permissions, required isolation, locality, artifact compatibility and capacity before considering cost or proximity. Respect owner-defined hours and resource ceilings on personal machines. Explain unsatisfied requirements. Recheck them locally before launch.
3. Choose the site and send it a signed, scoped revision. Let the existing scheduler place Pods. Assign a one-off task to one site, bind an [agent run](16j-agent-runs.md) to its attempt and budget, and declare service replica counts per site. Never repeat a task elsewhere solely because its site stopped reporting.

## Automatic maintenance

Give each fleet a release channel, maintenance windows, maximum concurrent disruptions per site, health checks and pause conditions. Track the OS, litek8s, runtime and VM assets, add-ons and applications independently. Select the latest approved compatible release for each target. Stage verified artifacts, update a representative pilot for each affected platform and observe service health before widening the rollout. Reuse [worker maintenance](16f-rolling-upgrades.md) and [artifact verification](16h-artifact-trust.md).

Use outbound authenticated connections through NAT or an approved proxy. Management needs no shared Pod network. Support [signed offline bundles](16k-service-lifecycle.md) for disconnected sites. Limit each authorization to a generation, scope and expiry. A stop request halts new batches immediately at the coordinator. Report pending delivery to unreachable sites. Sites may finish only already authorized work within its limits. Pause on stale health or incompatible versions and roll back only where the underlying component permits it.

## Operations and scale

Show desired and observed revisions, last successful check-in, update age, failed health checks and next action. Separate offline, unknown, blocked and failed states. Allow drill-down from fleet to site, workload and [rollout health](16m-app-observability.md) under the caller's permissions. Audit who approved a policy, which revision each site applied and why it stopped. Send bounded summaries and changes. Fetch detailed logs on demand.

Keep long-term inventory and operation history in the fleet manager. Bound concurrent requests, status updates and retained results per cluster. Share inventory reads across a batch. On reconnect, resume from the last revision when possible and stagger retries. Retain enough state to reject stale commands after detailed results expire.

## Acceptance tests

- Put a manager outside both clusters. Change the leader of A while a drain is blocked. Reconnect through the stable endpoint and verify the same operation still reports the blocker. Resolve it and complete the transfer once. Take A's API offline and verify the manager can still patch an unrelated standalone host. Restore A and stop the manager while both clusters serve workloads. Verify local recovery and that a second manager cannot start a conflicting transfer or reboot. Hand over authority explicitly and reject delayed commands from the former manager.
- Use two fleets with separate operators, Linux amd64 and arm64 workers, a management-only host and a site behind NAT. Deny an unauthorized cross-fleet change and refuse an agent where KVM is missing. Interrupt a pilot update, expire its authorization and supersede the plan while offline. Verify no duplicate run, no rollout based on stale health and no dependency on the coordinator for healthy local services. Reconnect and verify convergence to the approved revision. Measure coordinator memory, per-site traffic and catch-up time as fleet count grows, and verify standalone costs with fleet management disabled.
- [Measure litek8s processes](16a-capacity-benchmarks.md) with fleet management disabled, enrolled but idle, refreshing inventory, adding and draining workers in batches, waiting for a blocked drain and reconnecting after an election. Report leader and worker CPU, peak and settled PSS, API requests and active watches separately from the manager. Verify a blocked drain causes no tight retry loop and completed operations leave no active watches.

## Code and tests

[`src/cluster.rs`](../../src/cluster.rs) · [`src/remote.rs`](../../src/remote.rs) · [`src/mcp/tools.rs`](../../src/mcp/tools.rs) · [`tests/mcp.rs`](../../tests/mcp.rs)
