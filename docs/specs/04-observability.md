# Spec 04: Observability

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P0
- Status: Draft
- Depends on: nothing strictly, but it benefits from `01-security-baseline` and `03-vpn-pack`.

## Context

`litek8s` already has good human observability for a demo: `top`, `events`, `tree`, `logs` and descriptions. What is missing is observability for other tools: scrapeable metrics, better retention, correlation between nodes and easier alerting states.

## Problem

Lack of exportable observability

- It’s not easily integrated with Prometheus/Grafana.
- There’s no basis for raising simple alerts.
- Event retention is very brief when it comes to real troubleshooting.
- The node state, control plane, services, and security are not appearing as stable operational signals.

## Objectives

- Presenting simple and useful Prometheus metrics.
- Increase the operational effectiveness of events and status.
- Maintain `top/tree/events` as a user-friendly experience, do not replace them.
- Design a basic system for alerts and health monitoring.

## Non-goals

- Do not implement a full, centralized logging stack in v1.
- Do not introduce the full OpenTelemetry implementation from the very beginning.
- Do not force the creation of dashboards within the product.

## Minimum metrics proposed

### Control plane

- `litek8s_control_plane_is_leader`
- `litek8s_control_plane_members`
- `litek8s_reconcile_duration_seconds`
- `litek8s_reconcile_errors_total`
- `litek8s_events_total`

### Deployments

- `litek8s_deployment_ready`
- `litek8s_deployment_restarts_total`
- `litek8s_deployment_next_retry_seconds`
- `litek8s_deployment_cpu_percent`
- `litek8s_deployment_memory_usage_bytes`

### Nodes

- `litek8s_node_ready`
- `litek8s_node_unschedulable`
- `litek8s_node_deployments`
- `litek8s_node_remote_query_failures_total`

### Services

- `litek8s_service_status`
- `litek8s_service_backend_ready`
- `litek8s_service_forward_errors_total`

## UX proposal

### CLI / daemon

Add an HTTP listener for metrics.

```bash
litek8s serve --metrics-addr 127.0.0.1:9464
```

Optionally, in a subsequent phase:

```bash
litek8s metrics
litek8s metrics --format prometheus
```

## Expected technical changes

Possible files:

- `src/daemon.rs`
- `src/protocol.rs`
- `src/store.rs`
- `src/service.rs`
- `src/reconciler.rs`

Changes:

- collection of counters/gauges
- listener HTTP simple, read-only.
- increase in event retention or export of recent events

## Logging and events

### Phase 1

- Configurable event retention
- stable reason codes
- Most useful timestamps for scraping/export

### Phase 2

- Structured logs from the daemon
- Node/deployment labels for significant errors

### Phase 3

- Audit export for security changes, secrets, and node joining.

## Risks

- Exposing TCP metrics without authentication can create an unnecessary vulnerability if not properly secured.
- Duplicating logic between `top` and `/metrics` can introduce inconsistencies.
- Collecting too much data can overload small nodes.

## Open decisions

- Should the endpoint for metrics always use HTTP, or can it also be accessed via a Unix socket?
- Should event retention remain in a local JSON file, or should it be separated into a more durable journal?
- Is it better to add the tracing function immediately, or to keep it outside of the core?

## Definition of Done

- There is a Prometheus endpoint that can be scraped.
- Minimum control metrics for planning, deployment, node, and service are being exported.
- Event retention has stopped being a bottleneck for basic troubleshooting.
- The documentation indicates a minimal integration with Prometheus/Grafana.

## Next recommended step

Define the minimum set of metrics and the `--metrics-addr` listener.
