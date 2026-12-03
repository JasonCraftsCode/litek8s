# Spec 12 Piece 16 — HPA metric adapters

The fixed pre-Spec control is `9957e58db63f89eb5461bc0b66014456870ce702`.
The dependency-only control is `278fda43840f8df650ae528bc85b45f73368adee`.
It applies the Piece 15 delta
`d1bde8ed521dc82b9edebd91cd4d987a96cdbe58..655bbe845ac1b1ce3afee3b239d93d8d7020d191`
to Piece 3 at `d9bf827b5612338ca62c596c0fdccc7a94381bdc`. The overlap is
HPA target resolution. The prerequisite uses discovery and preserves the
resource sampling and replica calculation from Piece 3.

## Controller and adapter setup

With `--hpa-controller=builtin`, register the metrics adapter with a
verified serving certificate and its CA in the APIService. The controller
supports `Pods` (AverageValue), `Object` (Value and AverageValue), and
`External` (Value and AverageValue) metrics alongside CPU and memory.
Custom metrics uses the highest-priority registered APIService among
v1beta1 and v1beta2, with v1beta2 winning a tie. External metrics uses
v1beta1. The adapter receives the workload selector for Pod metrics and
the metric selector for each metric source.

Run the server with `--authorization-mode=RBAC --kubernetes-authentication`
for the delegated authentication profile. Give the adapter the
`extension-apiserver-authentication-reader` Role in `kube-system` and the
`system:auth-delegator` ClusterRole, plus access to the objects it
associates with custom metrics. litek8s uses a separate client CA to send
authenticated identities to verified custom and external metrics
APIServices. The built-in autoscaler uses a ServiceAccount with read access
to those metrics groups. Configure adapter rules to associate samples only
with the intended namespace and workload.

Adapter requests share a five-second deadline and run concurrently.
The controller checks its ServiceAccount's RBAC before contacting the
adapter. It marks unavailable or empty results and malformed samples for
selected Pods as failed. Missing Pod samples use the upstream conservative
weights, including when a sample predates the current Pod. Samples more
than 60 seconds old or more than five seconds in the future fail
validation. A failed metric blocks a downscale. Other valid metrics can
still justify a scale-up. The minimum of one replica still applies. A
selected adapter retains its role while unavailable.

For external ownership, start litek8s with `--hpa-controller=disabled`
and deploy the selected controller with HPA reconciliation enabled.
Use one owner per target. During a handoff, stop the old owner before
starting the new one. An external controller outage leaves the last
replica count in place. The fixture uses the unmodified kube-controller-manager
with only `horizontalpodautoscaling` enabled. For stock behavior see the
pinned [custom metrics version selection](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/metrics/pkg/client/custom_metrics/discovery.go),
[metric clients](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/metrics/client.go),
[replica calculator](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/replica_calculator.go),
and [controller](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/horizontal.go).

## Live qualification

Run the fixture once for each profile using a separate disposable cluster,
a dedicated kubeconfig and an explicit context. Use kubectl v1.33.13. The
fixture installs Prometheus Adapter v0.12.0, Prometheus v3.5.0 and a
Python 3.13.3 Alpine queue and consumer. The two litek8s clusters need
working Service networking, DNS and projected ServiceAccount tokens.
The upstream profile uses the existing [stock kubeadm harness](../../bench/spec12-upstream.sh)
and verifies the v1.33.13 API server's release commit.

```sh
# Use bench/spec12-cluster.sh with the candidate Linux release binary.
# Pass the following options as SPEC12_BUNDLED_OPTIONS for each litek8s run:
#   --authorization-mode=RBAC --kubernetes-authentication --hpa-controller=builtin
#   --authorization-mode=RBAC --kubernetes-authentication --hpa-controller=disabled
bench/spec12-hpa-adapter.sh "$builtin_config" "$builtin_context" builtin
bench/spec12-hpa-adapter.sh "$external_config" "$external_context" external
bench/spec12-hpa-adapter.sh "$upstream_config" "$upstream_context" upstream
```

For each source the fixture queues 90 jobs, waits for one worker to scale to
three, and removes the selected series while leaving an unrelated series
visible. It restores the series and then takes the adapter offline while
multiple workers process the queued jobs. It checks that the HPA reports
the outage and that the target's replica count and generation hold as the
queue drains. After the adapter restarts, it checks scale-in to one and
identifies the `/scale` field manager. The external profile also sets a new
minimum with both controllers inactive and observes an unchanged scale and
empty HPA status across two reconcile intervals. A watch from the worker's
initial resourceVersion follows its Deployment through scale-up, adapter
outage, scale-down and controller restart. Each replica transition must
advance the generation and show the stock controller's ownership of
`spec.replicas` on `/scale`. The fixture checks the full transition sequence
and rejects any competing Scale field manager seen in the watch. Exit
cleanup removes the fixture namespace, APIService registrations and named
RBAC bindings.

Run the Piece 15 `bench/spec12-hpa-scale.sh` and Piece 3
`bench/spec11-hpa.sh` for the affected litek8s profiles and retain the
stock and candidate transcripts, component image IDs and release SHAs.
Run the relevant L0–L3 corpus, the Rust suite and both independent reviews
against the integration candidate before merging.

## Native performance and footprint

Run on a quiet Linux host or dedicated Linux guest of the deployment
architecture. Build fixed, dependency-only and candidate release binaries
with the same Rust toolchain, target, opt-level, LTO, release flags and
PGO setting. Record exact build commands and binary byte counts. Keep all
output and Cargo targets in the piece's scratch directory. Measure current
`main` as the integration control when it differs from the dependency
stack. First run a fixed-binary A/A comparison if the test machine has
changed since Piece 1.

```sh
fixed=9957e58db63f89eb5461bc0b66014456870ce702
deps=278fda43840f8df650ae528bc85b45f73368adee
export CARGO_TARGET_DIR="$PWD/target/piece16-api"
export PERF_WORK="$PWD/target/piece16-perf"
bench/perf-compare.sh --pairs 3 "$fixed"
bench/perf-compare.sh --pairs 3 "$deps"
```

Use [the existing real-Pod pair runner](../../bench/PGO.md) twice, with the
candidate as `head` and each control in turn as `base` (and `stock` for
image warming). Run at least three pairs in alternating order. Use fresh
data directories, a consistently warm image cache and the same guest
size, node count, runtime and workload. Compare API and Node readiness,
idle and peak PSS, cgroup current and peak memory, one-core CPU percentage,
API throughput and p99, and write-to-watch latency. Use the Piece 1 jitter
bands and current CI thresholds.

Repeat the footprint comparison with the HPA disabled and zero HPA objects,
then built-in with zero objects. For the full adapter profile, measure idle
and active phases over the same time windows. Include Prometheus, the
adapter, the queue and the external controller in the workload cgroup and
report their cost separately from litek8s. A dependency build that cannot
complete the adapter scenario still supplies the same idle, ordinary API
and resource-HPA controls. Record an unsupported adapter scenario as such.
Measure elapsed time for each queue scale-up and scale-in, recovery after
adapter restart, and job throughput from its queue-drain interval. Repeat registration,
outage and cleanup to check that sockets, tasks and memory settle. Report
medians, spreads and absolute deltas for each pair, and review repeated
differences outside the established bands.
