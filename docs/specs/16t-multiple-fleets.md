# Spec 16t · Managing multiple fleets

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md), [16q](16q-fleet.md)

## Start with one operator decision

An operator wants to run a task near its data, give an agent an isolated machine and keep a service available during updates. Show a plan listing eligible sites, excluded machines and reasons, affected workloads, rollout order and recovery options. Use the same plan in the CLI, TUI and MCP. Start read-only with two existing [cluster inventories](../clusters.md).

A fleet groups machines and clusters under an administrative policy. A site is where work can continue independently during a network outage. Keep a stable identity for each fleet, site, cluster and machine. Scope grants and signing authority per fleet. Selecting multiple fleets requires authorization in each. Labels narrow an authorized set. They cannot grant membership or privilege. A machine has one maintenance owner even when selected by multiple policies. Surface conflicting policies before execution.

## First integration

Read one site's inventory through the Kubernetes API and another's from a dated export supplied by a host manager. Give each source its own adapter. For the same machine, compare the same trusted facts through both paths. Missing isolation evidence must exclude the machine from an isolated run, even if the source reports it as healthy.

Pass the planner only the authorized inventory and workload requirements. Its output lists the source revision, eligible targets and exclusion reasons. It needs no deployment credentials. Test swapping one source while holding those facts constant. Expect the same choices without restarting a site or changing the workload.

For delivery, allow either an existing GitOps workflow or a direct Kubernetes client to consume an approved plan. Keep OS maintenance with the site's [host manager](16q-fleet.md). No fleet database or litek8s-specific agent is required by the planner. Exercise a [manager handoff](16r-migration.md) separately from replacing a cluster.

## Placement and execution

1. Report supported roles, OS, architecture, available resources, devices, isolation, connectivity, data location and last contact. Distinguish a managed machine from a [qualified worker](16s-platforms.md). Require operator approval for trust-sensitive attributes. A machine can participate in inventory and updates without accepting Pods.
2. Filter by permissions, required isolation, locality, artifact compatibility and capacity before considering cost or proximity. Respect owner-defined hours and resource ceilings on personal machines. Explain unsatisfied requirements. Recheck them locally before launch.
3. Choose the site and send it a signed, scoped revision. Let the existing scheduler place Pods. Assign a one-off task to one site, bind an [agent run](16j-agent-runs.md) to its attempt and budget, and declare service replica counts per site. Never repeat a task elsewhere solely because its site stopped reporting.

## Automatic maintenance

Give each fleet a release channel, maintenance windows, maximum concurrent disruptions per site, health checks and pause conditions. Track the OS, litek8s, runtime and VM assets, add-ons and applications independently. Select the latest approved compatible release for each target. Stage verified artifacts, update a representative pilot for each affected platform and observe service health before widening the rollout. Reuse [worker maintenance](16f-rolling-upgrades.md) and [artifact verification](16h-artifact-trust.md).

Use outbound authenticated connections through NAT or an approved proxy. Management needs no shared Pod network. Support [signed offline bundles](16k-service-lifecycle.md) for disconnected sites. Limit each authorization to a generation, scope and expiry. A stop request halts new batches immediately at the coordinator. Report pending delivery to unreachable sites. Sites may finish only already authorized work within its limits. Pause on stale health or incompatible versions and roll back only where the underlying component permits it.

## Operations and scale

Show desired and observed revisions, last successful check-in, update age, failed health checks and next action. Separate offline, unknown, blocked and failed states. Allow drill-down from fleet to site, workload and [application telemetry](16m-app-observability.md) under the caller's permissions. Audit who approved a policy, which revision each site applied and why it stopped. Send bounded summaries and changes. Fetch detailed logs on demand.

**Exit test.** Use two fleets with separate operators, Linux amd64 and arm64 workers, a management-only host and a site behind NAT. Deny an unauthorized cross-fleet change and refuse an agent where KVM is missing. Interrupt a pilot update, expire its authorization and supersede the plan while offline. Verify no duplicate run, no rollout based on stale health and no dependency on the coordinator for healthy local services. Reconnect and verify convergence to the approved revision. Measure coordinator memory, per-site traffic and catch-up time as fleet count grows, and verify standalone costs with fleet management disabled.

## Code and tests

[`src/cluster.rs`](../../src/cluster.rs) · [`src/remote.rs`](../../src/remote.rs) · [`src/mcp/tools.rs`](../../src/mcp/tools.rs) · [`tests/mcp.rs`](../../tests/mcp.rs)
