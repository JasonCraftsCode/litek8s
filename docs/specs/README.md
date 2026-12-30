# litek8s Specifications

The current project implements the Kubernetes API in Rust. To locate code and tests, see [code map](../code-map.md). The plans retain their initial assumptions. Choose only the topic of your task and check the status in the corresponding report.

## Plans and implementation

| Item | Status and references |
| --- | --- |
| [09 · Pod certificates](09-pod-certificates.md) | Implementation and [Substrate tests](../substrate.md) |
| [10 · BuildKit facade](10-buildkit-facade.md) | Proposal. [Available builders](../docker.md#builds-two-builders) |
| [11 · Kubernetes Integrations](11-kubernetes-integrations.md) | [Current settings and values](../kubernetes-integrations.md) |
| [12 · Kubernetes workflows](12-kubernetes-workflow-coverage.md) | [Results](12-workflow-status.md), [reference](12-workflow-baseline.md) and [HPA adapters](12-hpa-adapters.md) |
| [13 · Conformance v1.37.3](13-kubernetes-1.37-conformance.md) | [Results on Linux ARM64](13-conformance-status.md#release-candidate-after-review) |
| [14 · Security](14-security-hardening.md) | [Completed and validated](14-security-status.md) |
| [15 · Pods in microVM](15-bundled-microvm-pods.md) | Proposal for Linux with KVM |
| [16 · Managing fleets, services and isolated workloads](16-production-and-agents.md) | [Project boundaries](16-production-and-agents.md#proposed-project-boundaries) and [21 implementation drafts and dependencies](16-production-and-agents.md#implementation-specs). Start with [capacity](16a-capacity-benchmarks.md), [release compatibility](16d-release-compatibility.md) and [fleet inventory](16t-multiple-fleets.md). See the [self-service example](16u-application-maintenance.md). |
| [17 · Running services and agents on litek8s](17-actor-extensions.md) | Proposed extension architecture. [Implementation plan](17a-actor-implementation.md), [standards and research](17b-actor-evidence.md), [open-source components](17c-actor-components.md), [decision cases](17-actor-cases.json) and [access, approvals and costs](actor-access.md). |
| [17h · Actor dashboard](17h-actor-dashboard.md) | Proposed PWA for Work, Inbox, Directory and Capacity. [17i · Implementation plan](17i-dashboard-implementation.md), [17j · Recording and retention](17j-telemetry-retention.md), [interactive prototype](17-dashboard/index.html) and [map example](17-dashboard/map.png). |
| [18 · Event-driven reconciliation and default plugin support](18-event-driven-reconciliation.md) | CSI, DRA and device plugins default on for eligible nodes. See [remaining timers](18-event-driven-reconciliation.md#remaining-timers-and-scope) and [focused benchmarks](18-event-driven-reconciliation.md#focused-checks-for-quiet-workloads). |

The [session tracker](SESSION-TRACKER.md) retains the milestones. The links to `target/` in the reports point to local artifacts from the test machine. The published results are saved in
[bench/results](../../bench/results/) and [compat](../../compat/).

## Historical proposals

Proposals 01–08 were drafted for the orchestrator prior to 0.2.0. The [history of changes](../../CHANGELOG.md) documents the removal of the daemon and its custom manifest format. Here the original designs are preserved.

| Original design | Related implementation |
| --- | --- |
| [01 · Security](01-security-baseline.md) | [Cluster security](../../SECURITY.md) |
| [02 · Secrets and configuration](02-secrets-and-config.md) | [Encryption in the WAL](../wal-encryption.md), [Raft](../raft-encryption.md) and [etcd](../etcd-encryption.md) |
| [03 · VPN](03-vpn-pack.md), [07 · VPC](07-vpc-lite.md) | [WireGuard, relays and network policies](../networking.md) |
| [04 · Observability](04-observability.md) | [Metrics, logs and alerts](../observability.md) |
| [05 · Isolation](05-sandbox-isolation.md) | [Runtimes](../runtime-integrations.md) and [untrusted namespaces](../networking.md#untrusted-namespaces) |
| [06 · Cost-aware scheduling](06-scheduler-cost-aware.md) | [Built-in and external schedulers](../kubernetes-integrations.md#external-scheduler) |
| [08 · Distributed Inference](08-ai-inference-mesh.md) | [Example with llama.cpp](../llm-cluster.md) |
