# Spec 16m · Application observability

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md), [16c](16c-namespace-isolation.md)

## Owner workflow

An owner selects a namespace, application and time range in the UI or CLI. Show the deployed revision, request rate, errors, latency, custom metrics, CPU, memory, restarts, events and firing alerts together. Follow an alert to the affected revision, Pod and container logs in the same time window. Preserve history across replica replacement. Distinguish missing instrumentation from zero traffic.

**Current gap.** [Built-in observability](../observability.md) reads container logs and platform metrics. It lacks application scraping. [AlertRule is namespaced, while receivers and silences are cluster-wide](../../src/obs/server.rs). The [evaluator](../../src/obs/alerts.rs) runs expressions against a shared store. A rule's namespace alone does not scope its inputs. Keep global endpoints and unrestricted rule management with operators until scoped access passes the tests below.

## Implement in order

Start with a namespaced read API backed by the existing log and metrics stores. Authorize the resolved workload and its Pods before opening a stream. Exclude older records without trustworthy scope from owner queries. Add the application scrape and alert path next, then qualify external collectors. Keep the same authorized view in the CLI, UI and MCP. Use a stable workload identity to join revisions, without granting access through an app label. Scrub sensitive fields before retention and export. Bound retries, shed excess telemetry and report dropped samples per scope.

- Reuse stdout/stderr and the local store. Add opt-in Prometheus scraping of authorized Pod endpoints and optional [OpenTelemetry](https://opentelemetry.io/docs/platforms/kubernetes/collector/components/) ingestion for application logs, metrics and traces. Attach verified namespace and Pod UIDs, workload owner and revision at collection. Treat app-supplied labels as descriptive only.
- Authorize before reading logs or evaluating selectors, joins, aggregations, rules, label discovery and exports. Apply the same scope to history, notifications, acknowledgements and silences. Provide separate read and rule-management permissions. Enforce per-namespace ingestion, series, query and retention budgets. Keep cluster-wide access explicit.
- Test two apps named `web`. Generate HTTP 500s in one. Its owner should see the spike, matching logs and a single notification through failover, then resolution. Verify the other owner cannot discover or silence it, even with conflicting labels. Repeat with external storage. Check that a stalled exporter cannot block the app.

**Exit test.** Force high cardinality in one namespace and fail an exporter. Verify the other app's queries and alert deadlines, API health and bounded memory. Roll back the exporter without disabling local logs, resource metrics or autoscaling. Document history gaps and deduplicate notifications across failover.

## Code and tests

[`src/obs/api.rs`](../../src/obs/api.rs) · [`src/obs/logs.rs`](../../src/obs/logs.rs) · [`src/obs/alerts.rs`](../../src/obs/alerts.rs) · [`tests/obs_api.rs`](../../tests/obs_api.rs)
