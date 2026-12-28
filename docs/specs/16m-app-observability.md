# Spec 16m · Application rollout health

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md), [16c](16c-namespace-isolation.md)

## Did the new revision break the app?

A Deployment can become Ready while returning HTTP 500s. Give its owner a verdict, the evidence for it and a way to inspect the affected Pods. Keep this check optional per Deployment.

**Today.** The [rollout controller](../rollout-policy.md) checks progress, readiness and availability. After availability, policies can also sample application gauges, counter ratios and histogram tails. See [observability](../observability.md) for resource metrics and log searches. An optional failure-rate budget compares a revision with its last healthy predecessor.

The [mixed ARM64 trial](../spec16-core.md) runs two rollouts and a third application without metrics on one node. One policy omits the sampling interval and uses 30 seconds. The other uses 45 seconds. The trial checks both a verified recovery and failure to verify a rollback without traffic.

## What to check

Use readiness, restarts, OOM kills, CPU, memory and events to explain a rollout. Collect only the application signals selected by its policy.

| Question | Evidence for the new revision |
| --- | --- |
| Did it serve enough traffic? | Count requests during the window. Require an operator-selected minimum before judging rates or latency. |
| Did it return errors? | Divide failed requests by total requests. Use HTTP 5xx for server errors. |
| Did it slow down? | Measure the fraction over a configured latency target using a matching histogram bucket and total count. |
| Does a worker still process jobs? | Allow a workload-specific check such as the fraction of finished jobs that failed or a queue depth limit. |

Compute counter differences per Pod before summing across replicas. Account for resets and require fresh pairs of samples. Never average Pod percentages. Compare against configured limits or a retained summary of the last healthy revision with the same criteria and sufficient traffic. Use absolute limits to establish the first baseline.

## Collect only during the observation window

1. Configure application sampling per Deployment in its `RolloutPolicy`. When application metrics are enabled, sample every **30 seconds** by default during the observation window after availability. Set `spec.observation.applicationMetrics.intervalSeconds` to a positive integer to override the interval for that app. Leave container metrics at their configured interval (10 seconds by default) and preserve `samplePeriodSeconds` for existing single-gauge checks.
2. Choose one source per signal. Select [Agentgateway](16i-egress.md) metrics only when they reliably distinguish the candidate revision. For direct collection, let the node agent scrape an explicitly approved Prometheus endpoint on each selected Pod. Reject mixed Service totals, redirects and arbitrary target URLs. A gateway is optional.
3. Use one scheduler per node to track when each app is due. Stagger requests across Pods and reuse the [text parser](../../src/obs/expo.rs), metrics transport and embedded store. Limit concurrency, timeouts and queued bytes so a slow endpoint cannot delay container samples or autoscaling. Judge freshness against the app's interval. If the window yields too few samples for a counter difference, report `Inconclusive`.
4. Start with proposed limits of 64 KiB per response and 100 selected series per Pod. Keep application metric names and labels separate from trusted resource metrics. Bound label sizes, series churn and total application usage per namespace and cluster. Reserve capacity for platform metrics. Report dropped data and treat incomplete required inputs as missing.
5. Stop polling on completion, cancellation, timeout or supersession. Release target state and keep a bounded revision summary for comparison. With no active policy, add no scrape task, timer or watch. Leave broad application monitoring, distributed tracing, log indexing and long-term telemetry storage to optional external tools.

## Verdict and operator action

Bind observations to verified namespace, Deployment, ReplicaSet and Pod UIDs. Resolve membership at collection time and reject stale samples after replacement or name reuse. Application labels cannot establish identity. Authorize access before querying or streaming. Show the same scoped verdict, time window, effective sampling interval, counts, reason, events and links to matching local logs in the CLI, UI and MCP. Keep cluster-wide queries and alert management restricted to operators.

- **Healthy** requires adequate coverage and passing checks for the full window.
- **Failed** requires a confirmed breach or an existing rollout failure such as an exceeded progress deadline.
- **Inconclusive** covers insufficient traffic, a missing baseline when comparison is required, or missing, stale or ambiguous application data. Preserve the healthy baseline and pause promotion. Show the difference between zero requests and missing instrumentation.

Default to `Observe`. Only an explicitly selected `AutomaticRollback` may restore a known healthy Pod template after a confirmed failure. Leave rollback to Helm or GitOps when it owns recovery. Keep existing single-gauge `onMissing` behavior.

## Acceptance tests

- Roll out two apps named `web` in separate namespaces. Keep the old revision healthy while the new one returns 500s or slows down. Verify the verdict, isolated logs and absence of duplicate rollback after failover. Repeat with a healthy update and with a queue worker.
- Observe two apps on one node. Omit the interval for one and set `intervalSeconds: 45` for the other. Verify independent 30- and 45-second sampling while container metrics stay at 10 seconds. Cancel one rollout and verify the other keeps its schedule. Reject zero and negative intervals.
- Exercise little or no traffic, counter resets, missing buckets, mixed revisions, a replaced Pod, a stalled endpoint and excessive labels. Verify coverage, bounded memory, timely resource samples and HPA operation.
- Compare disabled, idle, observing and completed runs using [16a](16a-capacity-benchmarks.md). Check that polling stops and report the incremental CPU and memory of litek8s separately from workloads and external collectors.

[Rollout controller](../../src/kube/controllers/rollout.rs) · [Node sampler](../../src/kube/agent/obs.rs) · [Observability tests](../../tests/obs_api.rs) · [Rollout fixture](../../bench/rollout-policy-e2e.sh)
