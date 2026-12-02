# Spec 12 implementation status

**Updated December 1, 2026.** Piece 1 merged into local `main` at `613267d9f2cba072f6966588b7be2921f9eb87c6` after both independent approvals. PVC recovery, HPA, and the combined affinity and topology scheduler passed live checks on their development branches. PVC recovery is next for integration. CSI handoff is queued for live testing after the scheduling benchmark. [Spec 12](12-kubernetes-workflow-coverage.md)

## Piece 1 validation

| Check | Result |
| --- | --- |
| Bundled litek8s workflow score | **85/100**, with all three required workflows passing. |
| Upstream Kubernetes workflow score | **100/100**, with all 23 cases passing on stock kubeadm Kubernetes v1.33.13. |
| L0–L3 compatibility | **85/85** on both profiles. The two subsequently changed L1 Pod admission cases passed on both profiles. |
| Rust tests | **825 passed**, six skipped. |
| Fixture regression tests | **13 passed** on the current commit, including cancellation during a case or an in-flight peer namespace deletion, EndpointSlice readiness and overlap, timeout reporting, kubeconfig isolation, and stale SSH sockets. |
| Paired API performance | All three comparisons on `774f821` passed the regression gate. The guest reported load-average warnings. The separate zero-writer trial failed as expected. The latest fixture corrections leave the API benchmark and product code unchanged. [API report](../../target/spec12/api-pinned-report.md) · [Zero-writer check](../../target/spec12/api-zero-rollout.log) |
| Single-node footprint | Candidate median idle PSS was **32.8 MiB** and idle CPU was **0.034% of one core**. The baseline is under the 65 MiB PSS target and over the 0.01% CPU target. The base and candidate used the same release binary. |

The bundled profile passed deployment, Services and DNS, and PVC integrity across Pod replacement, worker restart and API server restart. The remaining 15 points are CPU HPA (5), memory HPA (3), hard topology spread (4), and required Pod affinity and anti-affinity (3). Both live suites stayed on the qualified API after their source kubeconfig switched to the other disposable cluster.

Both full weighted suites ran on `613267d` and confirmed the primary and peer namespaces were removed. The post-merge smoke passed all 13 fixture tests and reproduced both scorecards from the retained live results. [Post-merge smoke](../../target/spec12/piece1-merged-smoke.log)

Review notes, test logs, scorecards, and raw performance trials are under `target/spec12/` in the main checkout where the runs were collected. [Baseline guide](12-workflow-baseline.md) · [Review record](../../target/spec12/review-record.md) · [Bundled score](../../target/spec12/bundled-peer-cleanup-coverage/coverage.md) · [Upstream score](../../target/spec12/reference-peer-cleanup-coverage/coverage.md) · [Footprint report](../../target/spec12/footprint-base-v-head.md)

## Remaining pieces

Pieces 2–7 use separate worktrees and share the existing Cargo target. The combined scheduler and storage candidates have their own test branches. Builds reuse a single Linux build VM, and paired measurements use an isolated Linux guest. Each integration starts from the current `main` once its prerequisites merge. The table lists additional dependencies from the spec.

| Piece | Deliverable | Status | Additional prerequisite |
| --- | --- | --- | --- |
| 2 | Bundled local PVC recovery, reclaim behavior and backup restore | In integration. Development head `26dcd81` passed all three live PVC cases on both profiles and 830 Rust tests. Three paired footprint trials completed. Qualification on the merged baseline and both reviews remain. | |
| 3 | Bundled CPU and memory HPA | `7eda78f` passed live CPU and memory scaling and explicit disablement, plus 830 Rust tests. Three paired footprint trials completed. API comparison and review remain. | |
| 4 | Hard and soft topology spread | `6a8bea5` passed the live three-zone case on both profiles. The scheduler implementation passed 832 Rust tests. Scheduling-cost measurements, paired API comparison, and review remain. | |
| 5 | Pod affinity and anti-affinity | Integrated with Piece 4 at `35fa7c5`. The combined candidate passed 840 Rust tests, 57 L0/L1 cases, and five bundled scheduling cases. All three affected upstream scheduling cases passed. Paired scheduling-cost measurements are underway. | |
| 6 | CSI ownership and StorageClass handoff | `b0a4d8f` passed 138 controller tests. Combined with PVC recovery and a VM restart hook at `8ec522d`. Live handoff and full Rust checks are queued. | |
| 7 | CRI and CNI compatibility gate | In development on `t3/spec12-workflow-qualification`. | |
| 8 | External Service dataplane handoff | Queued | 7 |
| 9 | CSI subPath | Queued | 6 |
| 10 | CSI expansion | Queued | 6 |
| 11 | Service LoadBalancer ownership | Queued | |
| 12 | External cloud controller manager and one provider profile | Candidate based on `c7b7fcb5398daf674e86fad18e55f5d0802703eb`. Native mock node lifecycle and both v1.33.13 API comparisons pass. The fixed baseline and the dependency-only control reproduce both API gaps. Hetzner Cloud CCM v1.37.0 is pinned. Live provider verification and paired performance measurements remain. [Operator guide](../cloud-controller-manager.md) | 11 |
| 13 | API audit logging | Queued | |
| 14a | API object encryption for WAL | Queued | |
| 14b | API object encryption for Raft | Queued | 14a |
| 14c | API object encryption for etcd | Queued | |
| 15 | HPA targets via /scale | Queued | 3 |
| 16 | HPA metric adapters and external ownership | Queued | 15 |
| 17 | CSI snapshots | Queued | 6 |
| 18 | External scheduler | Queued | |
| 19 | API Priority and Fairness | Queued | |
| 20 | Dual stack | Queued | 8 |
| 21 | Multi-server external etcd | Queued | |
| 22 | Device plugins | Queued | |
| 23 | Raw-block CSI | Queued | 6 |
| 24 | Inline ephemeral CSI | Queued | |
| 25 | Dynamic Resource Allocation | Queued | |

PVC verification covered a remount after each restart, Retain and Delete behavior, and a checksum-verified restore after permanent worker loss. [Bundled results](../../target/spec12/piece2/bundled-coverage/summary.md) · [Upstream results](../../target/spec12/piece2/reference-coverage/summary.md)

The HPA candidate scaled from one replica to two and back under both CPU and memory load. After disabling the controller, the same VM cluster kept an explicitly scaled three-replica Deployment despite a stored HPA with a maximum of two. HPA remains opt-in. [Enabled results](../../target/spec12/piece3/builtin-coverage/summary.md) · [Disablement log](../../target/spec12/piece3/explicitly-disabled.log)

In three single-node footprint pairs per feature, median idle PSS rose by 0.164 MiB for PVC recovery and 0.160 MiB for HPA with the controller enabled and zero HPA objects. Median idle CPU for the HPA comparison was 0.106% of one core on base and 0.100% on the candidate. Both exceeded the existing 0.01% target. [PVC footprint](../../target/spec12/piece2/footprint.md) · [HPA footprint](../../target/spec12/piece3/footprint.md)

On stock Kubernetes and the litek8s topology candidate, three hard-spread Pods bound in distinct zones and a fourth stayed Pending. Soft spread chose the zone with no matching Pods even though it had more unrelated Pods. The candidate also passed the baseline hostname spread and placement cases. [Bundled topology](../../target/spec12/piece4/bundled-zones/summary.md) · [Upstream topology](../../target/spec12/piece4/reference-zones/summary.md)

The affinity implementation passed required and preferred cross-namespace placement checks against an isolated litek8s API server with three simulated Nodes. Existing Pods with unexpanded affinity label keys need recreation for those keys to take effect. [Affinity case](../../target/spec12/piece5/20261201-171648-piece5-affinity-final/summary.md) · [L0/L1 results](../../target/spec12/piece5/20261201-171649-piece5-l0-l1-final/summary.md)

The combined scheduler uses both preference scores and applies both hard filters to the same simulated preemption victims. Its Linux release build passed the required and preferred affinity, topology spread, and placement cases across three nodes. [Bundled results](../../target/spec12/piece5/integrated-coverage/summary.md) · [Upstream results](../../target/spec12/piece5/reference-coverage/summary.md) · [Combined Rust tests](../../target/spec12/piece5/integrated-nextest.log)

The scheduling benchmark uses one isolated Linux guest. It alternates base and candidate across three pairs, with 4,500 assigned Pods for topology spread and 5,000 for affinity. The CSI build and live tests start after that guest shuts down. [Scheduling benchmark log](../../target/spec12/piece5/scheduler-perf.log)
