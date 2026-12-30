# Spec 17h · The litek8s-actors dashboard

**Proposed · 29 December 2026** · [Actor contract](17-actor-extensions.md) · [Implementation plan](17i-dashboard-implementation.md) · [Interactive prototype](17-dashboard/index.html) · [Español](../es/specs/17h-actor-dashboard.md)

**A person should be able to decide what to stop so their next task can run.** Start with the work, who is responsible, what it costs and what stopping it would release. Let the same person follow a resource problem down to a Pod, a particular call or a proposed configuration change.

Distribute the responsive, installable progressive web app (PWA) as static files for any trusted HTTPS host. Let people save coordinator addresses and sign in to each organization independently. Keep it usable in a browser without installation. The coordinator's authenticated API serves the UI and CLI. [Spec 17](17-actor-extensions.md) governs identity, authority, approvals and effects. [Spec 16t](16t-multiple-fleets.md) governs fleet boundaries. This is a design for those interfaces. The demo simulates them.

## Visual reference

Open [index.html](17-dashboard/index.html) locally in a modern browser. If a repository viewer shows source, download the file and open it directly. It contains its own data, styles and scripts. Actions change the simulation in memory. Reload to reset. The initial selection is **Shop 8 → Directory → Map → Infrastructure → Document agent**, with **Usage** set to **All storage** and **Capacity scope** set to **win-02 · Node**.

| Reference screen | What to reproduce |
| --- | --- |
| [Work · desktop](17-dashboard/work.png) | Running items and sessions on the left. State, controller, owner, actions and resource use on the right. Technical details start collapsed. |
| [Inbox · phone, dark theme](17-dashboard/mobile.png) | One decision at a time. Highlight the changed quantity, affected people, data and payer above the confirmation. Back returns to the list. |
| [Directory · map and readings](17-dashboard/map.png) | A highlighted path, attached cloud resources, the selected object, a scope picker, resource rows and the selected metric's history in one continuous view. |
| [Capacity · overview](17-dashboard/capacity.png) | Align usage, trend, reservations and remaining capacity by resource. Open a row for history. Keep team forecasts and running work nearby. |
| [Capacity · Logs & metrics](17-dashboard/retention.png) | [Open recording rules](17-dashboard/index.html#recording). Test triggers, preview deletions and simulate how a Pod reservation changes the budget. |

![Work list with Document agent selected, the Stop action, current resource use and links to the two map views](17-dashboard/work.png)

Use the prototype for layout, vocabulary and interaction. Follow this spec for behavior when simulated permissions, platform support or data differ. Preserve the four destinations and focus order across widths. On a phone, use a list then details, a single connected path through a graph and labelled values below each resource. Keep the active organization and destination visible. Support keyboard and touch, visible focus, readable light and dark themes, text equivalents for graphs and status changes announced without stealing focus. Verify at 320, 390, 728 and 1024 CSS pixels.

## One workspace

| Destination | First question | Details on demand |
| --- | --- | --- |
| **Inbox** | What needs me now? | Questions, access requests, approvals, budget warnings, incidents, expiring duties and session turns. Show the next eligible reviewer, deadline and outcome. |
| **Work** | What is running and is it useful? | Start approved work. Group runs, sub-agents, services, Pods and sessions by purpose. Show progress, last useful result, idle time, owner, location, cost and impact of stopping. Treat missing activity as unknown. |
| **Directory** | Who and what can I use? | Map, API traffic, Locations, Actors and Providers. Show effective capabilities, why an action is blocked, who can help and a link to Changes. |
| **Capacity** | What is left and when might it run out? | Overview, History, Distribution, Sizing, Backups and Logs & metrics. Drill into consumers and open their Work details without losing the selection. |

Default to Work on a new visit. A review link opens the exact request after access checks. Preserve the active organization, locations, actor or group, inclusion mode, selected item, metric and time window across compatible views and Back. Explicitly label broader views such as **Your inbox · all actors** or **Infrastructure · all actors**. Explain a changed or unavailable selection. Never silently replace a selected actor, workload or action target with a namesake.

### Organization and identity

- The account menu shows the signed-in identity and role for each organization. One organization is active. **All locations** spans its authorized fleets and direct connections only. Resolve each organization to a verified tenant context. On switch, close streams and interactive attachments, discard pending confirmations and clear the previous organization's visible data. Restore only reauthorized preferences. A switch never stops remote work or abandons a submitted operation.
- Configure human sign-in independently of agent and service registration. Support local enrollment, a human-only identity provider plus litek8s-actors registries, a central provider for all types and combinations of organization, fleet and cluster registries. Map verified issuer and subject or workload bindings to immutable tenant actor IDs. Preserve the issuing authority and external ID. Cross-registry identity requires an explicit verified mapping.
- In **Actors → Identities**, show registration source and per-location grants separately from current placement. Qualify ambiguous names in pickers, maps, approvals and call filters. Shop 8's Support in Studio and Support in Windows lab have separate owners, usage and access. Switch to the read-only Northwind demo to see one Support identity with two grants. Count one identity once and each distinct workload once.
- **Actors → Oversight** distinguishes reporting, ownership, delegation, run control and time-bounded shared management. **Groups** show membership and mandates. Work, Directory and Capacity support just this actor, included sub-actors, owned actors, shared duties or a group. Follow the chosen relationship only, handle overlapping paths once and show what is included. Reporting and membership alone confer no access.
- Each enrolled agent or service has exactly one accountable, verified human owner. Transfer requires current authority and the successor's acceptance in one revision. Preserve attribution and suspend dependent work if the owner becomes invalid. Restrict transfer and shared management independently by actor type. Spec 17 permits only humans to accept ownership. A human, agent or service can have explicit, revocable, expiring management duties where policy permits. Never substitute a manager for the owner. See [oversight](17f-actor-oversight.md).

### Locations and maps

**Connect a location** verifies a fleet or direct site's identity, trust, capabilities, reachability and caller access before saving a binding. Support several fleet managers, standalone clusters and inventory-only machines. Show last contact, desired and observed revisions, and disconnected, stale, unsupported, denied and failed states separately. Deduplicate a cluster reached both directly and through a fleet by verified identity. Surface conflicting writers before offering a change.

**Infrastructure** follows fleet → cluster → node → Pod. A direct connection may start lower. Show which cloud account, network, VM or disk hosts a resource and which database, bucket or API it uses. **Actor links** follows owner, supervisor, manager or controller → actor → Pod or session → node and dependencies. Label edges by meaning. Never infer ownership from placement. Both maps have the same **Usage** selector, resource rows and **Capacity scope**. Selecting an object updates the inspector. Selecting a metric updates the graph, highlighted row and applicable detail chart. Keep navigation to the matching workload, actor, calls, backups and history.

## Current readings and capacity scope

**Current** measures the selected work. **Capacity scope** chooses the pool that supplies **Free** and **Total**. Changing the pool leaves the selected work and its history fixed. Default a Pod to its node, a node, cluster or fleet to itself, and a selection of actors' workloads to their smallest common authorized pool. Offer applicable ancestors and a single Pod's own limits. With one choice, show the scope as text. For work across independent pools, show separate rows or an explicitly labelled aggregate of compatible pools. Never imply a Pod fits on a particular node from a fleet sum.

Use a single row layout for CPU, memory, storage with temporary and durable children, GPU, NPU, inbound and outbound bandwidth, API requests and LLM tokens. Include the unit and timestamp. The bar and its text legend distinguish **Current**, **Other work**, **Reserved but idle** and **Free**. Keep spend, combined traffic, errors and warnings selectable even when no capacity applies. Do not invent a limit from an alert threshold.

![Directory map tracking Document agent through Windows lab to win-02, its cloud dependencies and the breakdown of 128 GiB](17-dashboard/map.png)

### Accounting contract

Use one authoritative observation per distinct pool, resource, unit and interval. Bind samples to stable IDs and time-valid placements. For an additive pool let `T` be its allocatable total, `U` all consumption, `C` selected consumption and `I` capacity held idle and unavailable to new work. Display other work as `U − C` and signed remaining capacity as `T − U − I`. Show a negative result as **over by** with zero free. Never calculate free from the visible selection alone.

Use the provider's available figure and accounting basis when supplied. In the demo's pooled reservation model, `I = max(0, held − U)`. For exclusive reservations count unused portions per allocation, then sum. Account for system reserves once. Keep physical idle, scheduling headroom and quota distinct when their rules differ. If the breakdown cannot be reconciled, flag incomplete data and show the known values. Never derive hidden tenants' usage by subtraction. Suppress unsafe aggregates. An absent reading, an unsupported resource and zero use are different states.

| Resource | Interpretation |
| --- | --- |
| CPU and memory | Cores and GiB in use, effective requests, configured limits and allocatable capacity from [16b](16b-node-resources.md). Show request and limit totals separately, including missing limits. For **Pod limits**, show **Room** to the configured limit and **Limit**. Bursting room does not promise placement capacity. |
| Storage | Count distinct filesystems and claims once. Separate measured bytes, reserved space and claim ceilings. Combine temporary and durable figures only on a compatible basis. Retained volumes remain charged after stop. A shared volume of unknown attribution stays shared. |
| GPU and NPU | Show assigned, unassigned and total devices or compatible slices. Show busy percentage and its history separately. A quiet exclusive device stays assigned. Report utilization only with telemetry. |
| Network, API and models | Show each direction separately in bytes per time, requests per interval and tokens per interval. Compare like windows and reset times. Count a shared quota once. Keep rate headroom, concurrency, token balance and money remaining distinct. |
| Spend and issues | Distinguish estimates, settled charges and outstanding holds, currency, payer and price revision. Distinguish errors, warnings and affected operations from individual attempts. Never double count model charges embedded in another price. |

Add a resource by registering its key, label, unit, scope, aggregation rule, capacity source and supported history. The same definition drives both Usage menus, readings, history and accessible labels. For example, a node may report an assigned NPU without a utilization sensor. Show the assignment and mark the percentage unavailable.

**Reference case.** Select Document agent and Storage. Switching scope changes the last columns only. All figures below are GiB. The Windows lab cluster has one reporting node.

| Capacity scope | Current | Other work | Reserved but idle | Free or room | Total or limit |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pod limits | 12 | — | — | 12 | 24 |
| win-02 · Node | 12 | 46.5 | 35.5 | 34 | 128 |
| Windows lab · Cluster | 12 | 46.5 | 35.5 | 34 | 128 |
| Compute · Fleet | 12 | 46.5 | 35.5 | 418 | 512 |

The Pod uses 3 GiB temporary and 9 GiB durable. Stopping it releases a 4 GiB temporary reservation and one GPU. The 16 GiB durable claim remains. After confirmed cleanup, win-02 shows 55.5 GiB in use, 90 GiB held and 38 GiB free. Its NPU and desktop session are unaffected.

### History, forecasts and sizing

- Provide presets and explicit **From / to** with time zone, resolution, retention, gaps and coverage. Store UTC instants and use half-open intervals. Keep live readings labelled when exploring the past. Use seconds, minutes or hours where available. Align typical days, weeks, months and years by local calendar position across the chosen interval. Show how many observations contributed, including daylight-saving changes and incomplete periods.
- Apply the same timeline and distribution controls to every supported metric. Aggregate concurrent readings before computing a scope peak. Use time-weighted averages for gauges and deltas with reset handling for counters. Show average, peak and time, standard deviation, median, p95, p99 and the middle 80%. Show empirical distributions first. An optional log-normal fit must identify positive samples, zeros, exclusions and fit quality.
- Separate observed history from projections. Name the baseline, horizon, uncertainty and next reset. Estimate exhaustion from remaining budget and net burn, and storage exhaustion from net growth. For fluctuating resources show projected threshold crossings. Suppress an estimate when coverage or trend is insufficient. Open likely consumers from a warning.
- Recommend CPU and memory requests and limits from comparable historical runs. Show sample coverage, percentiles, peaks, margin, throttling, out-of-memory events, current versus proposed values and placement impact. Withhold advice for sparse, capped or incompatible evidence. Preview, review and export changes. Never silently apply a recommendation.

The prototype illustrates a sizing policy using CPU p95 and memory p99 for requests, and the higher of peak or current use for limits. Its initial request margin is 20%. A limit must cover the proposed request. Treat these as trial parameters. Publish the actual policy, sample eligibility and rounding with each recommendation. Target the owning workload template so replacement Pods inherit the reviewed settings.

## Operating the system

**Review and act.** Separate answering a question, sharing access and approving an exact operation. Show what changed, initiator, owner, target, data destination, cumulative effect, payer, maximum cost, expiry and reversibility. Preserve independent review and a correction path. Explain denials in plain language. Link incidents to [notification routes](17g-notification-routes.md) and evidence. A missing receipt stays unresolved with its hold intact.

**Workload actions.** Offer Stop, Delete and Move on the selected work or Pod. Show what the controller will do, related sub-agents, sessions, data retained or lost, estimated release, outstanding charges and expected interruption. Stopping a service may scale its controller down. Deleting a Pod may trigger replacement. Confirm against fresh state and report pending, blocked, partial, unknown and verified outcomes. Update free capacity only from observed release.

**Move.** Within the active organization, preview a destination in another cluster or fleet. Recheck both sites' grants, actor binding, OS, architecture, image, isolation, locality, dependencies, storage, bandwidth, cost and capacity. Explain incompatible targets. Use a supported restart, checkpoint or migration plan. Fence the old writer, verify the destination before releasing the source and reconcile an uncertain handoff before retry or rollback. See [16r](16r-migration.md). A matching name never transfers authority.

**Sessions.** A node may run Pods and offer interactive sessions concurrently. Discover inventory, deployment, shell, shared desktop, observation, input, queue and singleton capabilities independently for each node. Use [platform qualification](16s-platforms.md) for Linux, Windows, macOS and FreeBSD. The node decides which combinations work. Show participants, controller, remaining lease and next turn. Multiple actors may collaborate. Reserve only conflicting resources such as keyboard and pointer control. The node grants, expires, fences and releases each lease, including after disconnect. Show unsupported queues explicitly. Leaving a session preserves unrelated Pods. Offer container and process drill-down only with authorized telemetry. Avoid counting process, container and Pod readings together.

**API traffic.** Pivot from any authorized scope by backing service, endpoint, API or method, caller actor, node, Pod, session, status, failure type and timeout. Break down inbound and outbound bytes, latency, volume, errors, warnings, model usage and spend by outcome. Link retained calls to attempts, operations and receipts. Default to recording redacted failure metadata including timeouts where permitted. Bound retention, sample successes and show coverage and drops. Aggregate counts can exceed retained detail. Keep prompts, bodies, credentials and sensitive headers out of default logs.

**Coverage.** Start with enrolled Agentgateway routes. Label gateway requests, coordinator calls and settled operations separately. Show which sources contribute to each breakdown. Link a call to a run only through a verified assignment. Keep unavailable dimensions explicit.

### Logs and metrics

In **Capacity → Logs & metrics**, let administrators choose litek8s or litek8s-actors, then configure when to record, what to include and how long to keep it. Link directly from a traffic failure to its recording rule. Show maximum age and storage per trigger or metric tier. Offer automatic and fixed budgets with the [17j presets and pressure rules](17j-telemetry-retention.md). A timeout can leave a seven-day summary while extra debug detail expires after six hours.

Show configured and effective limits side by side, space protected for Pods and maintenance, current use, oldest available observation, drops and the last cleanup result. Explain any reduction. Preview the data that would expire before applying a smaller limit. Show unsupported or read-only sources separately. Closing the PWA leaves recording and cleanup running.

### Other operations

**Backups and providers.** Show selected volumes, folders and files, exclusions, destination, schedule, last success, recovery point, retention, failure and last restore test. Distinguish unprotected durable data from temporary space. Authorize restore separately. Introduce cloud extensions in stages, starting with read-only discovery through the associated site or coordinator. Later allow typed plans for AWS, GCP, Azure and other providers, including VMs, networks, managed PostgreSQL and object storage. Expose dependencies, cost, blockers and reversal options before provisioning.

**Changes.** Distinguish observed, desired and proposed state. For manual changes, drift, sizing, backup and provider settings, show a field-level diff with affected resources and provenance. Export selected declarative changes as a reviewable patch against a named file and base revision. Use stable resource IDs and secret references. Mark unsupported mappings and runtime-only actions explicitly. Keep approvals, leases, credentials and spend out of infrastructure as code. Export, repository merge, application and verified convergence have separate states.
