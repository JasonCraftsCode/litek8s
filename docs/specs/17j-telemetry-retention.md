# Spec 17j · Recording and retention for logs and metrics

**Proposed · 29 December 2026** · [Dashboard](17h-actor-dashboard.md) · [Delivery plan](17i-dashboard-implementation.md) · [Current observability](../observability.md) · [Español](../es/specs/17j-telemetry-retention.md)

**Keep recent failures useful even when debug output surges.** Give administrators the same controls for litek8s and litek8s-actors. Each system enforces its own policy with the dashboard closed. All numbers below are proposed starting values for small-host trials. Existing installations keep their settings until an administrator reviews and enables a policy.

## What to record

In **Capacity → Logs & metrics**, choose a site, storage location and component. Show separate settings for cluster and actor sources. Offer the same policy through each owning system's administrative interface. Require the appropriate permission for each target. Permission to configure a source does not grant access to its records. A cluster without actors must work independently.

1. **Select a source and scope.** Examples include a node, namespace, workload, coordinator, runner or enrolled gateway route. Offer only verified identifiers, supported signals and permitted fields. Keep the policy within the site's allocation and the caller's tenant.
2. **Choose a trigger.** Support continuous recording, severity, outcome, event type, a metric threshold held for a duration and manual activation with expiry. Configure the recording window, cooldown, rate and byte limits. A repeated trigger cannot extend a burst indefinitely. Show which rule matches a sample event before saving.
3. **Choose the detail.** For logs select fields, severity and sampling. For metrics select series, allowed labels, interval and rollups. Limit series count and churn. A trigger can start both a log rule and a metric rule with different expiry times. Capture only future detail unless a bounded, charged pre-trigger buffer is explicitly enabled.
4. **Set maximum age and maximum storage** independently for each rule, including each metric tier, and for logs and metrics as a whole. Accept days or shorter durations and byte limits in MiB or GiB. Apply the earliest age deadline and every enclosing byte cap. Retention is a maximum. Show actual coverage and gaps.

### Proposed presets

Start with maximum ages of 7 days for logs and 90 days for metrics. Percentages below divide each component's log or metric allowance. Show the calculated bytes beside each percentage. Administrators can replace shares with absolute ceilings, set priorities and disable optional rules. Reject a configuration that promises more reserved space than the parent provides.

| Log trigger | Default detail | Max age | Max share of logs |
| --- | --- | ---: | ---: |
| Error, failed operation or timeout | Every occurrence within the rate limit, with time, source, status, reason, duration and authorized correlation reference | 7 days | 50% |
| Warning | Same redacted fields | 3 days | 20% |
| Routine activity | Lifecycle summaries and a 1% sample of successful managed calls | 1 day | 20% |
| Debug | Off until enabled for a specific target, 15 min per activation | 6 hours | 10% |

| Metric rule | Default recording | Max age | Max share of metrics |
| --- | --- | ---: | ---: |
| Current | Selected resource and health series every 10 s | 6 hours | 40% |
| Recent | 1 min rollups | 7 days | 30% |
| Long term | 10 min rollups | 90 days | 20% |
| Incident | Off until configured, e.g. sample selected runner gauges every 5 s for 10 min after a timeout | 6 hours | 10% |

**Example.** On a runner timeout, keep the failure summary for up to seven days. An administrator can also enable 15 minutes of debug events for that run with a 6-hour, 8 MiB limit and the incident metrics above with a 1-day, 4 MiB limit. The debug window ends automatically even if the failure repeats. The baseline sampling schedule continues.

Record one copy of a matching event per destination. Apply the most restrictive field permissions first. Keep the highest-priority matching summary and separate any additional, shorter-lived fields under their own rule. Deduplicate identical metric samples. Resolve equal priorities by configured order. A debug rule must never prolong sensitive detail by attaching it to an error. Exclude credentials, sensitive headers, prompts and bodies from these presets. Keep individual call IDs out of metric labels.

## Space available to diagnostics

Budget each physical filesystem once, including when a node agent, API server and actor deployment share it. Check narrower volume or quota limits too. One site authority assigns disjoint byte budgets to the writers on that pool. If shared capacity cannot be verified, require explicit bounded allocations before enabling automatic growth. A writer cannot claim another writer's unused allowance independently.

| Quantity | Meaning |
| --- | --- |
| F | Bytes currently available to the writer, subject to filesystem and quota limits |
| U | Allocated bytes already charged to managed logs and metrics in this pool, including active segments, indexes and the metrics write-ahead log |
| R | Protected free space. Use the larger of 10% of usable capacity and the site's free-space or eviction floor. Add outstanding storage commitments for Pods and other components on this pool that are still unconsumed and not already covered. |
| W | Remaining workspace needed for the largest allowed concurrent append, rotation, checkpoint and compaction operations. Bound concurrency and establish this requirement before enabling a writer. |

Compute **safe capacity** as `S = max(0, F + U − R − W)`. Adding U back prevents existing diagnostics from repeatedly shrinking their own budget. Never count a shared reservation twice. When temporary files consume space, reduce both F and outstanding W by that amount. Exclude those temporary files from U. Evaluate each applicable quota separately with matching F, U, R and W.

- **Automatic** uses `min(S, configured maximum, max(preferred minimum, floor(S / 10)))`. Start at a 32 MiB preferred minimum and 1 GiB maximum per pool. The minimum yields to protected space, even down to zero.
- **Fixed** uses `min(S, configured maximum)`. Both modes respect pressure signals and in-flight allocations. Reject negative limits, incompatible tiers and unbounded configurations.
- Initially split the budget equally among enabled components, then equally between enabled logs and metrics within each component. Divide each share among its writers at the site. Allow explicit allocations. Leave rounding remainders unused. If a usable segment or a safe checkpoint cannot fit, report insufficient space.
- Recalculate on storage or reservation changes and during existing maintenance. Shrink immediately. Grow only after a minute of stable recovery. Use bounded checks between observations. Stale or missing capacity data blocks growth. Stop optional writes when safety cannot be established.

**Example in MiB.** With F = 5,000, U = 200, R = 1,000 and W = 104, S = 4,096. Rounded down to whole MiB for this example, the automatic limit is 409 MiB. If a new Pod needs another 3,072 MiB of unconsumed storage, S falls to 1,024 and the limit to 102 MiB. The 200 MiB already stored now exceeds the limit. Reclaim before admitting more data. As the Pod consumes its reservation, reduce the outstanding commitment by the same amount.

## Keep writes moving

Apply these thresholds to each enclosing budget. Count bytes promised to concurrent writers before accepting another batch. Protect R and the workspace for outstanding maintenance even in fixed mode.

| State | Action |
| --- | --- |
| Below 80% | Give new writes priority. Expire old records in bounded background batches. |
| At 80% | Start background reclamation toward 70%. Yield to writes while the next batch fits. The remaining 20% absorbs arrivals during cleanup. Never reuse the protected workspace for this buffer. |
| At 95%, or earlier if the next batch would breach a limit or protected space | Give reclamation priority. Pause debug, sampled successes and incident bursts first. Resume normal priority below 80% once free space and inode pressure have recovered. |
| No safe space, inode exhaustion or failed cleanup | Refuse any batch that cannot fit. Count drops by rule and reason, expose gaps and raise a rate-limited health signal outside the full store. Never block workload execution on optional diagnostics. |

Expire by trusted recording time, including across restarts. Hide expired records immediately. Reclaim expired segments first, then the oldest segments of the lowest-priority eligible rule inside the constrained budget. Protect error summaries and baseline metrics ahead of debug and burst data. A full debug bucket cannot evict another rule's errors. Under sustained pressure rotate out older errors to admit newer ones. Bound queues and retries. When a budget shrinks below usage, retain the new limit and show the excess until cleanup catches up. Credit space only after confirmed release, accounting for open readers and failed deletions.

## Storage ownership and rollout

- **litek8s logs.** The [existing archive sweep](../../src/obs/logs.rs) applies to whole files from removed containers. Preserve active CRI rotation and ordinary log access. Keep unclassified archives under their existing limits and account for their space. Use separate bounded segments for selected diagnostic records with different lifetimes. Do not infer severity from stderr, duplicate entire streams or promise per-line deletion from a mixed file.
- **Metrics.** Extend [tier maintenance](../../src/obs/tsdb/mod.rs) with byte accounting and pressure reclamation. Keep the existing memory and series limits. Group data by compatible retention rules. Seal and downsample safely before removing source blocks. Protect recovery files. If maintenance cannot proceed, report lost coverage and preserve current inputs needed by scheduling, autoscaling and alerts.
- **Actors.** Apply the policy only to optional diagnostics and supported gateway telemetry. Keep actor decisions, approvals, holds, receipts, required captures, audit history and recovery records under their own rules. Preserve mandatory evidence checks. Treat their storage needs as protected commitments. Never delete another component's files.
- **Administration.** Preview the effective policy, current use, expected deletions and the binding constraint per target. Require confirmation against the current revision. Audit changes, show applied revisions and surface partial failures. Reducing a cap can discard history permanently. Rolling back changes future recording only.

## Acceptance checks

Use a fixed clock and simulated disk, quota and inode readings before disposable-site tests. Repeat for each component alone, both sharing a disk and separate volumes.

1. Trigger a timeout while debug is active. Verify one redacted error, separate detail expiry and independent metric limits. Restart midway. Verify that duplicate triggers respect the original deadline and cooldown.
2. Hit age first, then bytes first, for logs and each metric tier. Verify immediate query expiry, bounded physical cleanup and intact coarser data. Check a mixed CRI file and a required audit record survive.
3. For a 100 MiB budget exercise 79, 80 and 95 MiB, then submit two concurrent 4 MiB batches at 94 MiB. Never admit both without reclaiming space. Test a pinned reader, failed deletion, full filesystem, interrupted compaction and recovery without a retry loop.
4. Reproduce the Pod example. Set S to 200, 12 and 0 MiB and verify 32, 12 and 0 MiB limits. Verify a fixed cap, a tighter quota, shared writers and sustained recovery. No actor installation or open browser is required for cluster enforcement.
5. Reject a stale edit and unauthorized cross-tenant access. Measure write latency, cleanup throughput, peak disk and memory, dropped samples and impact on Pods under load before adopting the presets.
