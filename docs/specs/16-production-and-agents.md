# Spec 16 · Managing fleets, services and isolated workloads

**Draft for discussion.** Based on `a444c19e`. The profiles and workflows below are proposals. They add no runtime defaults. [Spec 15](15-bundled-microvm-pods.md) covers the VM implementation.

**Goal.** Let operators combine independently maintained tools to keep diverse fleets up to date and run user tasks, agents and cloud services safely. They should be able to see what runs where, why it was placed there and which updates need attention. Show when a disconnected site last confirmed its state.

**Portability is a core goal.** A team should be able to build an application once, run it on a development machine or LAN without a cloud account, then deploy it on a self-hosted cloud or any provider offering suitable machines. Start with compute, storage and network access. Choose managed services independently of the machine provider. Require a [tested path back with the data](16r-migration.md#one-application-across-environments) before describing a configuration as portable.

**Where litek8s fits.** Offer a lightweight Kubernetes implementation for a site. A team can run litek8s alone, connect it to tools it already operates or choose a tested set of defaults. A fleet can also include other Kubernetes distributions and machines without Kubernetes. Replacing litek8s at one site must leave the rest of the fleet usable.

Start with one machine. Add a local cluster when machines need to share scheduling and availability. Group independent clusters and machines into a [fleet](16t-multiple-fleets.md) when they share deployment or maintenance policy. A fleet can span networks without making every machine a peer or sharing a control-plane quorum across sites. Fleet management is optional. A standalone installation must still boot, run and recover on its own.

The application team owns business rules, the data model, schema migrations and required storage behavior. Ship the same image digest and base Kubernetes manifests across environments. Operators supply endpoints, identities, storage classes and public exposure through environment-specific configuration. Prefer existing protocols and tools so an application can also run on another Kubernetes distribution without a litek8s SDK. A recommended installation pins compatible versions and documents how to remove or substitute each piece. Disabled features add no watches, processes or polling.

## What the operator should get

| Use | Starting point | Add only when needed |
| --- | --- | --- |
| Local or LAN development | Existing dev cluster, crun on Linux, built-in DNS and logs | Registry cache, LAN ingress or private remote access |
| User task | One authorized run on a compatible machine with a time limit and explicit outputs | Idle-only placement, local data constraints or a temporary workspace |
| Preview or CI | One namespace per run, deadline, quotas, automatic cleanup | Temporary hostname, dedicated VM for untrusted builds, short-lived publish permission only after approval |
| Agent session | One Job, one dedicated VM, one workload identity, restricted egress | Sidecars in that Pod, explicitly retained workspace, human takeover |
| Application self-service | Turn a request or alert into a private preview with synthetic data and simulated actions | Save a permitted setting, request code review or roll out an authorized fix |
| Staging and production servers | Same image digest and policy through promotion, Deployment, Service, readiness probes and backups | Dedicated VM for exposed workloads, replicated ingress, HA control plane and independent storage failure domains |

These choices compose. For example, a developer on a Mac could run a trusted preview locally or submit exactly the same Job to a remote KVM worker. If the requested isolation is unavailable, explain why the Job cannot start. Never silently reduce isolation.

## Proposed project boundaries

**litek8s owns one cluster.** An operator should be able to create it, run isolated workloads, inspect it, upgrade it and recover it with the fleet manager and every AI service offline. A cluster can span networks. The boundary is the set of resources it governs, regardless of geography.

Keep the single-binary distribution. The [CLI](../../src/cli.rs) already starts development tools, the TUI and MCP as separate commands. Keep those, SSH installation, cluster files and the Docker-compatible API in this project. Measure the cost of each enabled mode. An OCI monitor or guest helper can have a separate executable and upgrade lifetime while remaining part of the litek8s release.

### What litek8s should implement

| Area | litek8s responsibility | Delegate through a public interface |
| --- | --- | --- |
| Cluster integrity and lifecycle (16a–16f, 16s) | API, state, HA, controllers, scheduling, namespace isolation, resource limits, cluster upgrades, safe drain and readiness. Qualify each supported client and worker platform. | A host manager selects OS versions, maintenance windows and reboots. It must respect eviction and capacity checks. |
| Storage and recovery (16e, 16l, 16r) | CSI integration, local volumes, control-plane export and restore, bootstrap keys and a recovery path when the API is down. | Storage drivers, application backups, off-site retention and scheduled restore drills. Publish consistency requirements and verify an end-to-end restore together. |
| Workload execution (15, 16g–16j) | The [Pod worker](../../src/kube/agent/pod.rs) owns placement enforcement, sandbox lifecycle, identity, limits, cancellation and cleanup through the [runtime interface](../../src/kube/agent/runtime.rs). Verify artifacts when admitted and used. | Runtime providers and monitors implement execution. A workflow tool maps tasks to Jobs and owns attempt history, approvals, model budgets and external effects. |
| Connectivity (16i, 16n, 16o) | Service discovery, Pod routes, optional WireGuard topologies, host enforcement and disjoint controller ownership. Deny restricted traffic if the required gateway is unavailable. | CNI drivers, cloud controllers, tunnel clients and gateways own provider APIs, ingress rules, upstream credentials and request limits. |
| Application visibility (16m) | Keep bounded local logs, metrics, alerts and a namespace-authorized view of an app and its revisions. Expose resource identities, timestamps and health. | External collectors, long-term storage, cross-fleet queries and incident management. Losing a dashboard must leave enforcement and recovery intact. |

Keep the existing [integration settings](../../src/integrations.rs) as the starting point for selecting owners. Give each resource or field a single writer. A provider outage may block a dependent workload. It must never silently weaken isolation or prevent unrelated recovery.

### Two candidates for independent projects

1. **Fleet management (16q, 16t).** Manage inventory, placement across sites, update policy, rollout waves and disconnected reconciliation. Support other Kubernetes distributions and machines that only need maintenance. Use existing host managers and GitOps tools where available. Start with a read-only planner that explains eligibility across two inventories. Each cluster retains the final scheduling and admission decision.
2. **Application maintenance (16u, parts of 16j and 16p).** Turn a report or alert into a reproducible test, preview, review and verified release. Start with one application and one cluster, with no fleet dependency. The application supplies fixtures and business rules. Independent approval and delivery tools control production changes. The model, runner and issue tracker can each be replaced.

Prototype both as clients of documented interfaces. Test the fleet planner without litek8s and the maintenance workflow without the planner. Create a separate release when a prototype has users who need to install or upgrade it independently. Keep reusable sandbox submission as a Job template and client library until multiple consumers demonstrate a need for a service.

### What to package and test

**Maintain a set of optional installation profiles (16k–16p, 16r).** Start with the [platform example](../../examples/platform/README.md). Split it into independently selectable recipes for secrets, OCI registry, backup, observability, ingress, egress, Git, CI and delivery. Pin versions and include a resource estimate, offline assets, health checks and an exit guide. Let each recipe adopt an existing or managed service from first boot. Profiles can ship here as manifests and tests without adding a resident package manager.

**When to build something new.** Try an existing implementation against a concrete acceptance test first. If only configuration differs, publish a recipe. If the interfaces differ, add a small adapter. A missing capability justifies a new tool when it has a clear owner, its own users and a way to prove that replacing it preserves the agreed behavior.

**Replacement rule.** Document the smallest public interface between each pair of tools. Prefer an existing API or file format. Where translation is necessary, keep it in an optional adapter. Each tool owns its data and release cycle. Avoid shared private databases, mandatory brokers and a universal plugin runtime. Apply the [interoperability checks](16k-service-lifecycle.md) and [migration tests](16r-migration.md) to the recommended tools, including the fleet manager and site orchestrator.

Use the smallest supported profile that meets the requested guarantees. The proposed idle budget is 20 MiB preferred, 30 MiB maximum and under 1% of one CPU core per node for the orchestrator. Publish total cost including helpers, services and guests separately. Treat near-linear growth with active work as a hypothesis to test. For example, mesh peer relationships grow with every pair of nodes.

## Implementation specs

Each draft has a first deliverable, acceptance evidence and links to relevant code. Dependencies identify behavior to verify together. An existing tool can satisfy a dependency by passing the same checks. Fixtures and prototypes can start earlier. Spec 15 owns the VM backend. Spec 16j owns how an agent uses it. Keep the [current security limitations](14-security-status.md) visible until each affected combination passes.

| Draft | First outcome | Depends on |
| --- | --- | --- |
| [16a · Capacity and scaling benchmarks](16a-capacity-benchmarks.md) | Measure idle cost and the first bottleneck. | — |
| [16b · Node capacity and pressure](16b-node-resources.md) | Make scheduling, quotas and node limits agree. | 16a |
| [16c · Namespace isolation](16c-namespace-isolation.md) | Prove isolation across two identically named apps. | 16b |
| [16d · Release compatibility](16d-release-compatibility.md) | Define a supported upgrade and rollback window. | — |
| [16e · Backup, restore and CSI](16e-recovery.md) | Recover a stateful app after losing a disk. | 16d |
| [16f · Rolling upgrades](16f-rolling-upgrades.md) | Replace a server and reboot a worker safely. | 16d, 16e |
| [16g · OCI monitor lifecycle](16g-oci-monitors.md) | Upgrade the agent while a container keeps running. | 16a, 16d |
| [16h · Artifact and image trust](16h-artifact-trust.md) | Verify artifacts and authorize cached image use. | 16c, 16d |
| [16i · Workload identity, egress and DNS](16i-egress.md) | Call an approved API without disclosing a key. | 16c |
| [16j · Isolated agent runs](16j-agent-runs.md) | Bound one VM Job and recover a lost attempt. | 16b, 16c, 16h, 16i, 15 |
| [16k · Optional services and offline installs](16k-service-lifecycle.md) | Adopt or install a service without a dependency cycle. | 16d, 16h |
| [16l · Secrets and OCI registry](16l-secrets-registry.md) | Rotate a secret and pull a private image after a cold start. | 16e, 16k |
| [16m · Application observability](16m-app-observability.md) | Follow an alert to the affected revision and logs. | 16a, 16c |
| [16n · Pod routes and WireGuard gateways](16n-pod-routing.md) | Connect two sites and fail over a gateway. | 16a, 16c |
| [16o · Cloud controllers and ingress](16o-cloud-ingress.md) | Roll a tunnel and prove disjoint controller ownership. | 16c, 16k |
| [16p · Git, builds and delivery](16p-delivery.md) | Promote a verified digest from preview to production. | 16j, 16l |
| [16q · Fleet and disconnected operation](16q-fleet.md) | Coordinate OS updates and reconnect an isolated site. | 16f, 16h |
| [16r · Provider and Kubernetes migration](16r-migration.md) | Rehearse cutover, exit and rollback with real data. | 16c, 16e, 16k |
| [16s · Platform qualification](16s-platforms.md) | Publish separate results for clients, guests and workers. | 16d |
| [16t · Managing multiple fleets](16t-multiple-fleets.md) | Select eligible sites, preview changes and observe a rollout across independent fleets. | 16c, 16q |
| [16u · Self-service changes and application maintenance](16u-application-maintenance.md) | Reproduce a bug and try a feature without affecting live customers. | 16j, 16m, 16p |

## Delivery and shared checks

Start with 16a and 16d. Record the current footprint and an upgrade fixture before changing resource accounting or on-disk state. In parallel, feed the read-only placement preview in 16t from two independent inventory sources. Replace one source without modifying the planner. Apply each of the four milestones to the product or profile offering that capability. A litek8s release must preserve its supported interfaces and combinations. It can ship independently of progress on the fleet and application maintenance projects.

1. **Production.** Place the same stateful service in two isolated namespaces. Drive a node into pressure, restore one application onto a clean host, enforce a disruption budget, roll a worker and replace a control-plane member. Verify the other application remains available and its data stays private. Cover 16a–16f.
2. **Agent.** Run a time-limited Job in a dedicated VM, call an authorized API without exposing credentials, lose the response, disconnect the worker and cancel the run. Prove the budget and single external effect survive retry. Verify teardown and denied access after revocation. Cover 15, 16b–16c and 16h–16j. Qualify 16g independently.
3. **Fleets.** Run a user task, an isolated agent and a replicated service across two separately authorized fleets. Update a pilot group, disconnect a site and recover from a bad release. An operator must see the impact, know which reports are stale and stop further rollout without interrupting healthy local services. Switch fleet managers while a service runs. Verify the former manager can no longer issue changes. Cover 16q and 16t with the eligible platforms from 16s.
4. **Self-service.** With internet access disabled, let a user try and save a permitted report change. Hand a calculation bug to a developer with a failing test. Verify the fix on a canary and report the outcome. Cover 16u without requiring multi-fleet management.

Package and replace one service at a time. Use 16k and 16r for every package, including its offline install and exit guide. Qualify 16l–16p on the affected combinations. Defer shared guests, warm pools and native ports until isolation, resource and maintenance costs are known.

**Release evidence.** Attach the revision, build hashes, supported versions, host profile, resource delta, positive and denial tests, failure recovery and last safe rollback step. Record missing evidence as untested. Changes must preserve existing installs, require no new always-on dependency when disabled and document migration in both directions. Publish exact commands and limitations in English and Spanish. Keep implementation status separate from these proposals.

**Future tenancy.** Key ownership, caches, logs, budgets and cleanup by cluster and namespace UID plus workload identity. Test deletion and name reuse. Defer tenant APIs, billing and shared-cluster isolation claims.

For every change rerun the affected unit and integration tests, the default compatibility suite and the applicable [conformance checks](13-conformance-status.md). Publish supported combinations, disabled-feature costs and rollback evidence with each release.
