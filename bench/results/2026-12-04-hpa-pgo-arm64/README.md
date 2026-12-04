# HPA-default PGO and upstream comparison

The refreshed release uses source revision `bf8ac058`, Rust 1.90.0, LLVM
20.1.8, and static ARM64 musl linking. The training run exercised crun shims,
a worker, a Raft follower, a single node, and a Raft leader. HPA drove a
Deployment scale-up in all four controller scenarios using live Pod memory
metrics. The single-node and worker Deployments grew from two to three Pods.
Both Raft Deployments grew from three to four. The role weights were 5:4:3:2:1.
The release build selected the merged profile through `dev/cargo`.
[Release provenance](release-provenance.txt) ·
[Training observations](training/) · [PGO procedure](../../PGO.md)

LLVM reported control-flow hash mismatches for some generated functions and
discarded those counts during optimization. The release log records the merged
profile selected by the build. The release binary and the compressed profile
were verified against the tracked checksums.

The upstream merge base is `392bf1c7`. Its stripped static musl build and the
refreshed fork release use the same warmed BusyBox fixture in Ubuntu 24.04
ARM64 guests with two vCPUs and 2 GiB of RAM. The archived milestones use
the same guest shape and workload family. PSS is the process's proportional
share of resident memory. The peak PSS is the largest sample during the
Deployment and Service workload. The cgroup peak is the kernel's
`memory.peak` reading for the service. [Upstream merge base](https://github.com/jairoFernandez/litek8s/commit/392bf1c7a17343338a1276dbeb75be0f9ebe7d3e)

The published footprint figures use litek8s v0.2.1 on x86_64/KVM. The new
footprint reruns use the checksum-verified upstream ARM64 v0.2.1 release and
the refreshed fork release on the same Apple M4 Max with QEMU/HVF. Each
fresh Ubuntu guest has two vCPUs, 1 GiB of RAM, and no swap. Each run records
idle and five-nginx windows with a 60-second settle, 300-second CPU sample,
PSS and cgroup memory at both boundaries, and five warm-image readiness
trials. [Published numbers](https://litek8s.dev/docs/numbers/) ·
[Upstream footprint method](https://github.com/jairoFernandez/litek8s/blob/main/bench/RESULTS.md#footprint-of-the-v021-release-2026-10-21-x86_64kvm)

The historical HA comparison uses three API servers, a worker, and an external
load-balancer client. The reruns use the same node shapes under ARM64/HVF and
the fixture's userspace LAN switch. The footprint and HA probes use the
historical unauthenticated HTTP method, so the fork uses
`--allow-http --authorization-mode=AlwaysAllow` inside those isolated guests. The
qualification cluster uses the normal authorization configuration.
[Upstream HA method](https://github.com/jairoFernandez/litek8s/blob/main/bench/HA.md)

The original compatibility inventory comes from upstream revision `89fc0676`.
Its 119 case IDs match the published passing result in order. The L4 cases
retain readiness waits and use the 47 chart versions recorded in that run.
The client tools were kubectl v1.33.9 and Helm v4.3.0.
[Case inventory](manifest.txt) · [Pinned charts](charts-published.txt) ·
[Published compatibility results](https://github.com/jairoFernandez/litek8s/blob/main/compat/RESULTS.md#without-docker-2026-10-19-119-cases)

## Single-node resource progression

Each value is the median of three trials. The fork-point and HPA-default
rows come from the new paired runs. The intervening rows come from the
archived ARM64 musl PGO runs. [CSV and raw data locations](resource-progression.csv)

| Source | Idle PSS | Sampled peak PSS | Idle service cgroup | Peak service cgroup |
|---|---:|---:|---:|---:|
| Upstream fork point `392bf1c7` | 28.01 MiB | 28.97 MiB | 6.24 MiB | 12.19 MiB |
| Spec 12 PGO `5e3332fc` | 23.27 MiB | 25.97 MiB | 7.15 MiB | 14.30 MiB |
| Spec 13 PGO `1e807359` | 24.46 MiB | 27.26 MiB | 8.10 MiB | 15.13 MiB |
| Spec 13 and 14 PGO `0489493b` | 25.57 MiB | 28.02 MiB | 8.08 MiB | 15.38 MiB |
| HPA-default PGO `bf8ac058` | 25.05 MiB | 27.66 MiB | 8.16 MiB | 15.57 MiB |

The refreshed build used 2.96 MiB less idle PSS and 1.31 MiB less peak PSS
than the upstream fork-point build. Idle and peak cgroup memory rose by
1.91 MiB and 3.38 MiB. Median idle CPU was 0.036% of one core upstream and
0.037% on the fork. The two builds differ in source and compiler optimization.
An earlier measurement switched the controller on using the same binary.
[HPA mode comparison](../2026-12-03-spec13-arm64/hpa-mode/)

The five-role suite completed 30 matched trials. Normal Service traffic had
zero probe errors on both builds. While the Raft leader was down or rejoining,
the upstream build had 3 errors in 366 probes and the fork had 4 in 385.
The median time to a committed write was 5.043 seconds upstream and 5.051
seconds on the fork. [Five-role benchmark and raw observations](real-pods/comparison.md)

## Footprint in a 1 GiB guest

Memory figures use six samples per build and workload. CPU figures are medians
of three 300-second windows. Readiness uses 15 warm-image trials per build.

| Measure | Published v0.2.1 x86_64/KVM | v0.2.1 ARM64/HVF | Fork PGO ARM64/HVF |
|---|---:|---:|---:|
| Orchestrator PSS, idle | 23.2 MiB | 20.23 MiB | 20.54 MiB |
| Orchestrator PSS, five nginx Pods | 33.5 MiB | 24.44 MiB | 29.54 MiB |
| Service cgroup memory, idle | | 2.31 MiB | 3.57 MiB |
| Service cgroup memory, five nginx Pods | | 82.70 MiB | 85.33 MiB |
| Guest MemAvailable, idle | | 720.31 MiB | 716.70 MiB |
| Guest MemAvailable, five nginx Pods | 631 MiB | 694.94 MiB | 690.94 MiB |
| Guest CPU at idle, percent of one core | 0.07% | 0.073% | 0.070% |
| Guest CPU with five nginx Pods, percent of one core | 0.16% | 0.153% | 0.157% |
| Apply to first Ready Pod | 0.08 s | 0.077 s | 0.076 s |

The ARM64 fork used 0.31 MiB more idle orchestrator PSS and 5.09 MiB more
PSS with five nginx Pods. Median warm readiness was 1 ms faster.
[Raw footprint trials](footprint/)

## Local development

Each startup value is the median of three fresh clusters. The Linux runs
used the rootless sandbox in an Ubuntu 24.04 ARM64 guest with four vCPUs
and 4 GiB. The macOS runs used Virtualization.framework with two vCPUs,
2 GiB RAM, and a 12 GiB data disk. Both loaded the same nginx archive.

| Measure | Published upstream | v0.2.1 on this host | Fork PGO on this host |
|---|---:|---:|---:|
| Linux `dev up` to Node Ready | 0.17 s | 0.21 s | 0.25 s |
| Linux idle cgroup memory minus inactive file cache | 47 MiB | 45.7 MiB | 49.0 MiB |
| Linux cgroup memory with five nginx Pods | | 66.2 MiB | 70.4 MiB |
| macOS `dev up` to Node Ready | 1.28 s | 2.09 s | 2.43 s |
| macOS VM footprint after one Pod | | 230.8 MiB | 245.6 MiB |
| macOS VM footprint after five Pods | | 256.9 MiB | 269.0 MiB |

The Helm example's workload steps took 12.4 seconds on the upstream binary
and 12.5 seconds on the fork in the Linux guest. The published 21-second
figure includes setup on a GitHub Actions runner. [Original CI timing](https://github.com/jairoFernandez/litek8s/blob/main/docs/ci.md#numbers)

## Docker API

The benchmark used the classic builder and Docker CLI 29.1.0, with the same
rootless Linux ARM64 guest shape as the published benchmark (four vCPUs and
6 GiB). Each run pulled its images before timing.

| Measure | Published upstream Linux | v0.2.1 ARM64/HVF | Fork PGO ARM64/HVF |
|---|---:|---:|---:|
| `docker run --rm alpine true` | 54 ms | 48 ms | 44 ms |
| Start nginx and reach its published port | 52 ms | 45 ms | 49 ms |
| Compose application, including healthy PostgreSQL | 1.7 s | 1.635 s | 1.637 s |
| Classic build, cold | 0.05 s | 0.04 s | 0.03 s |
| Classic build, cached | 0.02 s | 0.01 s | 0.01 s |

Both builds passed 16/17 Docker compatibility cases. The network case's
initial BusyBox ping failed to resolve a name in both runs. The diagnostic
lookups resolved both the container name and its `db.local` alias. The
earlier fork run also had a Compose image-pull error. Compose passed in the
matched run after the benchmark had warmed the images.
[Published Docker numbers](https://github.com/jairoFernandez/litek8s/blob/main/docs/docker.md#numbers) ·
[Docker results](docker/)

## High availability

| Measure | Published upstream x86_64/KVM | v0.2.1 ARM64/HVF | Fork PGO ARM64/HVF |
|---|---:|---:|---:|
| Sequential ConfigMap PUT p50 | 4.1 ms | 1.457 ms | 1.620 ms |
| Sequential ConfigMap PUT p99 | 13.6 ms | 1.984 ms | 3.360 ms |
| Each server's idle PSS, min–max | 32–36 MiB | 22.7–29.3 MiB | 26.0–34.1 MiB |
| Write gap after systemd restart | 2.2–2.5 s | 2.238–2.241 s | 2.316–2.474 s |
| Write gap with leader held down for 20 s | 4.7–15.3 s | 5.439–5.603 s | 4.902–6.057 s |
| Linearizable operations under leader kills and partitions | 109,912 | 466,216 | 651,346 |

The fork completed all 17,847 sequential latency-probe writes and recorded
three gaps over 500 ms in each three-kill scenario. The 240-second workloads
remained linearizable. The matched fork run selected `--http-check` on the
load balancer to use the original fixture's health-check protocol. Two
exploratory runs used the fork's default HTTPS check and recorded gaps of
24.152 and 53.434 seconds. The paired table uses the HTTP fixture.
[Raw upstream run](ha/original/) · [Raw fork run](ha/fork/)

## Argo CD

Each build completed three fresh runs in two-vCPU, 2 GiB Ubuntu ARM64
guests. The runs used Argo CD chart 10.10.5, Helm 3.19.0, kubectl 1.34.1,
three warm repeats per run, and the same GitOps applications. Idle PSS uses
the two window boundaries and peak PSS is the median of the three sampled
sync maxima.

| Measure | Published upstream x86_64/KVM | v0.2.1 ARM64/HVF | Fork PGO ARM64/HVF |
|---|---:|---:|---:|
| Orchestrator PSS, one synced app idle | 90 MiB | 79.33 MiB | 92.37 MiB |
| Orchestrator PSS, sync peak | 130 MiB | 84.42 MiB | 92.48 MiB |
| Helm install to Ready, cold | 19.9 s | 24.1 s | 22.7 s |
| Helm install to Ready, warm | 13.4 s | 12.2 s | 12.4 s |
| First application sync and health check | 18.1 s | 11.1 s | 11.4 s |
| Managed Deployment deletion to recovered application | 0.4 s | 0.4 s | 0.4 s |

[Published Argo CD method](https://github.com/jairoFernandez/litek8s/blob/main/bench/RESULTS.md#argo-cd-on-k3s-and-on-litek8s-2026-10-19-x86_64kvm) ·
[Upstream three-run report](argo/original/report.md) · [Fork three-run report](argo/fork/report.md)

## Observability

The equal-uptime A/B uses separate, two-vCPU, 2 GiB guests per build
with observability on or off. Each guest ran the same three nginx Pods and
two log generators, settled for 20 minutes, and measured for 15 minutes.
PSS is the midpoint of the two API server samples.

| Measure | Published upstream x86_64/KVM | v0.2.1 ARM64/HVF | Fork PGO ARM64/HVF |
|---|---:|---:|---:|
| API server PSS, observability off | 30.2 MiB | 24.98 MiB | 32.29 MiB |
| API server PSS, observability on | 32.0 MiB | 26.54 MiB | 33.80 MiB |
| API server PSS added | +1.8 MiB | +1.55 MiB | +1.51 MiB |
| API server CPU added, percentage points of one core | +0.032 | +0.047 | +0.035 |

[Published observability method](https://github.com/jairoFernandez/litek8s/blob/main/bench/RESULTS.md#observability-built-in-vs-kube-prometheus-stack--loki-2026-10-20-x86_64kvm) ·
[Equal-uptime A/B measurements](obs-ab/)

The full observability run used two-vCPU, 3 GiB guests, a 5-minute
workload-only sample, a 15-minute warm-up after restarting with
observability, and a 60-minute measured window. Both runs had zero Pod
restarts and completed 20 repetitions of all 16 queries.

| Measure during the 60-minute window | v0.2.1 ARM64/HVF | Fork PGO ARM64/HVF |
|---|---:|---:|
| API server PSS | 21.11 MiB | 25.26 MiB |
| Orchestrator PSS | 23.37 MiB | 27.39 MiB |
| Guest CPU, percent of one core | 1.46% | 2.77% |
| Active metric series | 348 | 386 |
| Samples ingested per second | 34.8 | 38.6 |
| ERROR logs in the last hour, median | 18.49 ms | 19.80 ms |
| Timeout logs in the last 15 minutes, median | 7.59 ms | 7.90 ms |

The upstream wrapper exited after retaining the measurements, query results,
and cluster snapshot because the benchmark script was edited while the shell
was still reading it. The report was regenerated from the retained data.
[Upstream observability report](obs/original/report.md) ·
[Fork observability report](obs/fork/report.md)

## Three-node churn and recovery

A 45-minute recovery run used three ARM64 guests with two vCPUs and
1 GiB of RAM each. The unchanged workload experienced all four outage
types from the original fixture at ten-minute intervals. All three nodes
were Ready at the end. The prober recorded 2,144 successes and 8 failures.
API server PSS rose from 37.44 to 55.42 MiB as the object count grew from
212 to 1,128. The published soak lasted 21.1 hours.
[Fork churn run](soak/summary.md) · [Published soak](https://github.com/jairoFernandez/litek8s/blob/main/bench/SOAK.md)

## Qualification

| Check | Result |
|---|---|
| Kubernetes v1.37.3 conformance, default RBAC | 462/462, including 433 parallel and 29 serial specs, zero failed, skipped, or missing |
| Linux ARM64 Rust suite | 1,530 passed, 11 configured skips |
| macOS Rust suite | 1,523 passed, 9 configured skips |
| Python fixture tests | 51 passed |
| Original compatibility corpus, historical authorization | 119/119, including all 47 Helm charts |
| Original compatibility corpus, default RBAC | 118/119, including 46/47 Helm charts |
| Fork L0–L3 and M1 compatibility, default RBAC | 91/91 |
| Spec 12 bundled HPA workflow coverage, default RBAC | 100/100 weighted points, all 12 workflows passed |
| HPA resource-metrics acceptance | Scaled up and back down through the configured stabilization window |
| GitHub Actions example steps on the local Linux guest | Helm, Compose, and multi-node passed |
| Fresh three-node dev cluster loop | 10/10 |
| Spec 13 live upgrade | Passed |
| In-process Rust benchmarks | Micro and API load finished with zero failed API requests |
| Paired native macOS API-load gate | Passed at 20% tolerance over three pairs against the fork point. The benchmark reported high shared host load |

Envoy Gateway 1.9.2 was the sole exception in the default-RBAC original
corpus. Its Helm role omitted read permissions for ClusterTrustBundles.
The chart passed a focused retest after the fixture granted its ServiceAccount
only `get`, `list`, and `watch` on that resource. The full historical-mode
rerun used the original authorization behavior in its own disposable fixture.
[Official conformance report](conformance/summary.md) ·
[Historical-mode results](compat/original/summary.md) ·
[Default-RBAC results](compat/default-rbac/summary.md) ·
[Focused Envoy retest](compat/envoy-rbac/results.jsonl)

The Linux Rust benchmarks used the refreshed profile. The paired regression
gate used native macOS binaries compiled without Linux PGO.
[Linux API-load data](cargo/api-load.json) · [macOS paired API-load report](api-perf-macos/report.md)

[Machine-readable benchmark summaries](numbers.json) ·
[Resource progression data](resource-progression.csv)
