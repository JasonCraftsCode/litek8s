# Spec 17i · Implementation plan for the actor dashboard

**Proposed · 29 December 2026** · [Dashboard spec](17h-actor-dashboard.md) · [Prototype](17-dashboard/index.html) · [Actor delivery plan](17a-actor-implementation.md) · [Español](../es/specs/17i-dashboard-implementation.md)

**First usable result.** Lee can find the work consuming capacity, see what stopping it would free and verify the result. Lee can also review Ana's changed request for order R-17, recover a lost reply and see a single charge. Rehearse both journeys with synthetic data. Qualify real operations individually on an isolated site.

## Boundaries and starting points

Build the PWA independently and publish one versioned static bundle to any trusted HTTPS host. The browser connects directly to the selected coordinator. No dashboard service or credentials are required on the host. Keep UI assets, API schemas and fixture tests independently buildable. The [reference](17-dashboard/index.html) is an offline design fixture. It opens the map to show scope arithmetic. The product opens Work by default.

For cross-origin hosting, qualify a browser sign-in flow and CORS on the management API. Allow only configured HTTPS origins, paths, methods and headers. Handle credential-free preflight and return CORS headers on success and error responses for allowed origins. Test JSON writes from a second origin. The current mandatory client certificate handshake can prevent preflight before HTTP. Preserve the existing mTLS clients and private listeners. Reauthorize every operation and discard late replies after an organization switch.

| Existing input | Integration task |
| --- | --- |
| [Client workflow](../../src/agent_runs/mod.rs) and [tests](../../src/agent_runs/tests.rs) | Reuse the mock and trusted Job scenarios. Preserve the CLI and its journal. Keep one writer per Job. |
| [Resource metrics](../../src/obs/resource_metrics.rs), [API tests](../../tests/obs_api.rs) and [observability](../observability.md) | Read supported CPU, memory, network, object and volume series through a scoped site adapter. Resolve time-valid Pod UIDs. Mark unavailable signals explicitly. |
| [Multiple fleets](16t-multiple-fleets.md), [platforms](16s-platforms.md) and [oversight](17f-actor-oversight.md) | Negotiate identities, visibility, freshness, actions and limitations per source. Use separate capabilities for sessions, process data, accelerators, pricing, backups and provisioning. |

Keep the PWA outside the core binary and [terminal UI](../ui.md). The browser receives authorized projections. The site validates placement and owns local effects. The coordinator owns actor decisions and the ledger. Credentials for clusters, providers and runners stay with the appropriate adapter. Never give a dashboard a direct database connection, a general Kubernetes proxy or a second command path.

## Contract before screens

Add versioned schemas and deterministic examples to the proposed `contract/` and `tests/cases/`. The following are **proposed read models**. Agree their transport with the coordinator in 17a step 0. Do not assume deployed endpoints.

| Read model | Required fields and behavior |
| --- | --- |
| Context and capabilities | Verified person, active tenant, linked authorities, grants, capability versions, source status, supported verbs and safe reason codes. A switch obtains a fresh server context. |
| Inventory and directory | Stable source and object IDs, kind, revision, display name, typed edges, controller, ownership and registration scope. Return permitted fields and bounded pages of adjacent edges. Include an observation time and cursor. |
| Work and inbox | Subject, represented group, run, attempt and Pod UIDs, request revision, deadline, dependencies, eligible actions, operation state, receipt and cleanup. Resolve notification links through current access. |
| Readings and history | Selection IDs and inclusion rule, pool ID, metric definition, unit, aggregation, source time, validity, coverage and samples. Return selected use, all use where permitted, holds, total, availability basis and remaining or overage. Report missing and redacted values separately where safe. |
| Traffic and ledger | Filter dimensions, window, totals, sampling coverage, opaque retained-call reference, outcome, charge ID, holds, currency and reset. Authorize record lookup separately. |
| Recording and retention | Per source, return supported triggers, permitted fields, rule and policy revisions, age and byte limits, storage pool, effective allocation, reserves, pressure, coverage, drops and cleanup status. Limit pool details to authorized administrators. |
| Change preview | Stable target, before and after, base revision, dependencies, expected impact, required approvals, export mapping and unsupported fields. Include a digest for the exact intent. |

Use one server-calculated accounting model for Work, Capacity and both maps. Keep original precision until display. Store unrounded values and units, including integer native counts and currency minor units with scale. Never sum duplicate paths, incompatible windows or a shared quota per consumer. A site returns bounded aggregates and paged details. Indicate excluded or stale sources and observation skew. A federation query must not expose another organization's existence or reveal protected usage through differences.

Use [Spec 17's interfaces](17-actor-extensions.md#interfaces-and-consistency) for changes. Use `POST /runs` for approved templates, `POST /runs/{id}/cancel` for run cancellation, `POST /actors/{id}/changes` and `POST /ownership/{id}/accept` for handoff, and `POST /requests/{id}/decisions` for review. Model other effects as catalog operations through `POST /operations` only when a qualified adapter exists. A preview has no effect. Send the expected revision, reviewed digest and scoped idempotency key where applicable. Keep the operation reference on `202`, explain `403`, refresh and require a new review on `409`, distinguish congestion from a binding limit on `429` and block on unavailable checks. Resolve ambiguous replies through `GET /operations/{id}` before another submission.

Load a scoped snapshot. Resume from its cursor only with an authorized dashboard feed. The existing `GET /events` serves role-specific pages. Never grant audit access to refresh a screen. Otherwise refresh the visible selection on demand. Deduplicate by tenant and event ID, reject older revisions and refetch on gaps. Cancel obsolete queries and subscriptions when context changes. Check the context generation before rendering a late response. On revocation close affected streams, clear protected details and recheck permissions. Cache only versioned public shell assets for offline startup. No caching private responses, background mutation queue or offline approvals. Reconnect, reauthorize and refresh before enabling controls.

## Recording and retention

Use [17j](17j-telemetry-retention.md) for the policy and storage tests. The PWA edits policy. Add collection and enforcement to the existing site and actor processes. A cluster administrator can configure litek8s directly even without a coordinator. The dashboard needs a scoped site adapter for cluster changes and independent authorization for actor changes. Roll out one target at a time through the reviewed change path. Check the base revision and preview digest, then read back the applied revision. Keep editing disabled until the target supports enforcement.

Start with the existing [archive limits](../../src/obs/logs.rs), [metric tiers](../../src/obs/tsdb/mod.rs) and [node pressure signals](../../src/kube/agent/pressure.rs). The archive covers removed containers. Metric age and memory settings do not bound disk usage. Add accounting and cleanup in each store before enabling triggers. Keep diagnostics off the actor journal's write path.

The Spec 17 combined trial disables Agentgateway's stats listener. Qualify a private, bounded reader for selected counters and histograms before offering them. Match redacted detail to the verified attempt at the coordinator. Keep route aggregates separate from provider usage and receipts. Avoid a mandatory collector, full request index or database for the dashboard.

## Delivery sequence

Each row is a reviewable increment with an exit test. Numbers in the dependency column refer to [17a milestones](17a-actor-implementation.md#milestones-and-merge-criteria). A simulated capability carries a Demo label. A failed live qualification keeps that capability unavailable.

| Increment | Depends on | Deliverable and exit test |
| --- | --- | --- |
| A · Contract and fixtures | 0 | Define the read models, action matrix, metric registry and a fixed clock. Seed both organizations, two fleets, duplicate names, one offline connection and a retained volume. Validate the schema and completeness of the [actor cases](17-actor-cases.json) and the numerical examples in 17h. Fail on missing cases. |
| B · Read-only workspace | A, 1 | Build shared navigation, scoped queries, account switch, Work, Directory, both maps and current capacity. Use one selection model and a table equivalent of each graph. Pass the walkthrough below on desktop and phone. |
| C · Rehearsal | B, 2–3 | Add review, explanations, cancel, impact previews, timeline, export, PWA manifest, offline shell and update handling. Run the actor cases. Demonstrate R-17 and a stopped Pod. Show that an expired review, duplicate click or lost reply causes no duplicate effect. |
| D · First site | C, 4–7 | Bind a disposable Linux site, private coordinator, approved inventory service and trusted Job. Verify one read route and one reviewed write against CLI outcomes. Stop and reconcile a real fixture Job. Record limitations, resource cost and rollback evidence. |
| D1 · Logs and metrics | D plus each enabled store | Expose effective limits read-only first. Qualify separate cluster and actor edits, expiry, pressure recovery and concurrent writes using 17j. |
| E · Analytics and management | D plus enabled sources | Add time ranges, folded periods, distributions, forecasts, sizing, API drill-down, oversight and selected backup coverage. Preview configuration drift and export a redacted patch. Match aggregates to source fixtures and verify a restore separately. |
| F · Fleet and session operations | D plus qualified sites | Connect multiple managers read-only first. Add move previews, then fenced transfers and node-advertised sessions. Test partial outages, single-writer handoff, shared viewing, turn expiry and simultaneous Pod execution per platform. |
| G · Provider extensions | E, relevant F capabilities | Link provider inventory to workloads. Qualify one managed resource and one export format before expanding. Require review, receipt, drift detection, cost disclosure and recovery evidence per write adapter. |

A–C deliver the interactive rehearsal. D is the first site release. E and F can progress independently. Keep provider writes, native desktop sessions, cross-fleet moves and process-level monitoring out of the initial site requirement.

## Walkthrough and acceptance

Open the [prototype](17-dashboard/index.html) from a checkout. Reload before each independent scenario. Use [Work](17-dashboard/work.png), [the map](17-dashboard/map.png), [Capacity](17-dashboard/capacity.png) and [mobile review](17-dashboard/mobile.png) as visual baselines. The live checks below are implementation targets.

1. **Scope and release.** In the initial map select Storage. Change **Capacity scope** from win-02 to Compute, then Pod limits. Current stays 12 GiB. Free goes from 34 to 418 GiB, then Room reads 12 GiB. Choose win-02 and verify both device readings. In Work stop Document agent. After cleanup, the node has 38 GiB free, the scans volume remains and the desktop still works. Deleting a controlled Pod in a separate trial shows replacement risk.
2. **Identity.** Open Actors → Identities. Follow each Support record to its owner and Pod. Switch to Northwind from an unconfirmed action. Verify one Support actor with distinct grants, no Shop 8 data or pending confirmation, and independent filters on return. Test a late reply from the old context. Reject ownerless transfer, expired shared duties and cross-tenant links.
3. **Review.** In Inbox open Reserve stock. Identify the change from two units to three. Answering grants nothing. For site qualification lose the reply after commit, restart and reconcile one receipt and one charge. Repeat with a revoked reviewer, stale digest and stopped event stream. Keep containment available independently of notification delivery.
4. **Analysis.** In Capacity open History, Distribution and Sizing. Exercise a custom interval, a daylight-saving boundary, a gap and a counter reset. Verify the peak of simultaneous samples, a rate cap, predicted token exhaustion before reset and no recommendation for inadequate history. In API traffic trace a timeout to retained metadata. A sampled-out success has no invented log.
5. **Site actions.** Preview Move on Sales report and compare free resources, data and cost at both sites. Reject an incompatible target and an unrelated actor with the same name. Disconnect mid-handoff and reconcile before retry. On a node supporting both roles, queue two actors for input while a Pod runs. An expired holder can no longer send input.
6. **Configuration.** In Directory → Changes, inspect the PostgreSQL backup retention drift from 7 to 14 days. Download the sample baseline and export the selected patch. In a scratch directory place the baseline at `infra/shop8.auto.tfvars.json` and run `git apply --check shop8-infra.patch`. Repeat after changing the original retention value and expect a conflict. Confirm that export leaves live resources untouched and omits secrets, transient decisions and unselected changes.
7. **Offline recovery.** In the installable build disconnect with a review open. Confirm the offline indicator and disabled submission. Reload offline and verify that only the public shell is available. Reconnect after revocation and an asset update. Confirm that no review is replayed and that old data stays inaccessible.
8. **Recording policy.** In [Logs & metrics](17-dashboard/index.html#recording), select Debug and set Trigger to Timeout. Verify that the runner test shows both the error summary and the temporary debug capture. Set the same trigger under Metrics → Incident. Review and confirm. In Simulate pressure select 3 GiB Pod and check that the limit drops from 409 to 102 MiB. Apply the simulation, then release the reservation. Deleted history stays deleted. Open the recording rule from a retained API call. Switch to Northwind to verify read-only access. Reload resets the demo. On a live site separately verify that recording and cleanup continue with the PWA closed.

## Qualification and rollback

- Run schema, accounting and interaction tests with fixed inputs before site tests. Compare the five reference states at their recorded sizes and test keyboard-only, touch, dark theme, zoom and 320 px reflow. Include a nontechnical operator finding unused work and a technical operator explaining the difference between Current and Free. Record completion, errors and unexpected effects.
- Exercise slow, partial and disconnected sites. Bound fan-out and history queries. Measure initial load, event lag, catch-up traffic, memory and time to open a large graph. Test concurrent readers and repeated switches for leaked subscriptions. Publish results and supported capability versions with [17a's qualification](17a-actor-implementation.md#integration-checkpoints).
- Enable per tenant in read-only mode first. Add reviewed mutations by capability. On failure disable the affected action, restore the prior compatible shell and API, invalidate stale asset caches and reconcile outstanding operations and holds. Keep the journal and audit history intact. Verify that removing the UI leaves the CLI, workloads and recovery usable.
