# Spec 12 workflow and performance baseline

The workflow catalog fixes the weights, required workflows, and individual cases. Frequency and impact for local development, edge, and small production clusters guide the weights. A workflow earns its full weight only when every listed case passes. The bundled gate requires 80 points and all three required workflows. The reference gate requires every case to pass. [Workflow catalog](../../compat/workflows.json) · [Spec 12](12-kubernetes-workflow-coverage.md)

## Reproduce the coverage run

Use a disposable cluster with three Ready, uncordoned Linux nodes with unique hostname labels and no hard taints. The PVC case restarts one worker and the API server. Keep a dedicated kubeconfig and pass the executable that owns those restarts. The VM harness provides both.

| Component | Version or configuration |
| --- | --- |
| kubectl | `v1.33.13` |
| Helm | `v3.18.6` |
| Bundled cluster | Release build with crun, local provisioning, built-in networking and the default controller settings |
| Reference | `v1.33.13+k3s1` with its default storage, network policy and metrics components. The harness disables Traefik and ServiceLB. |
| Linux build | Cargo and Rust `1.90.0`, release profile, PGO disabled |

Download clients and the k3s binary for their host or guest architectures and verify their published checksums. Put kubectl and Helm first on `PATH`. The Linux litek8s binary can be built with `LITEK8S_RELEASE=1 cargo build --locked --release`. [Kubernetes client releases](https://dl.k8s.io/) · [Helm release](https://github.com/helm/helm/releases/tag/v3.18.6) · [k3s release](https://github.com/k3s-io/k3s/releases/tag/v1.33.13%2Bk3s1)

```sh
# Run from the workflow fixture checkout. Use a fresh scratch directory.
export BENCH_WORK="$(mktemp -d)"
report_dir="$(mktemp -d)"
export LITEK8S_BIN=/path/to/linux/litek8s
export SPEC12_K3S_BIN=/path/to/linux/k3s
profile=bundled                                   # or reference
bench/spec12-cluster.sh up "$profile"
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
python3 compat/workflow-coverage.py run --profile "$profile" \
  --kubeconfig "$KUBECONFIG" --restart-hook bench/spec12-cluster.sh \
  --output "$report_dir/workflows"
compat/run.sh --tiers L0,L1,L2,L3 --target "$profile" --out "$report_dir/compat"
bench/spec12-cluster.sh down
```

Run `down` after retaining the evidence even when a check fails. The VM harness uses three sparse overlays, 2 vCPUs and 3 GiB RAM per VM, and an SSH tunnel bound to loopback. A dedicated directory can reuse a read-only guest image by symlink under `images/`. Override `SPEC12_SSH_BASE`, `SPEC12_API_PORT`, and `BENCH_LAN_PORT` with unused ports when multiple runs overlap. Run performance checks with other guests and build workloads idle.

`run.json` records the measured profile, fixture commit, clients, server version, selected components, and checksums of the workflow catalog and results. Bundled runs verify WAL storage, crun on all nodes, built-in networking and policy, and the default local-path StorageClass. `corpus/results.jsonl` and the case logs retain passes, failures, and timeouts. Rescore a complete run with `python3 compat/workflow-coverage.py score "$report_dir/workflows"`. The compatibility corpus and Kubernetes conformance have separate results.

## Reproduce paired performance checks

Measure equivalent release builds on the same quiet Linux guest. Build the base and candidate with the same toolchain and flags. For base against base, use the same Kubernetes revision on both sides. The API driver can be run from the base checkout using its absolute path in a separate fixture checkout.

```sh
export PERF_WORK=/absolute/path/to/api-results
export LITEK8S_RELEASE=1
/path/to/fixtures/bench/perf-compare.sh --pairs 3 <base-sha>
```

The driver retains the raw trials and reports native-unit medians, ranges, and changes for API throughput and p99, including write-to-watch latency. Preserve the scenario knobs when comparing with these ranges. [API performance method](../../bench/PERF.md)

Use the real-Pod harness to measure a single WAL control plane with its own local crun node. Place the two Linux binaries in an otherwise empty build directory as `base` and `head`, and link `stock` to `base` for image warming. For base against base, both names can refer to one binary. Each trial starts with fresh data directories and a warm image cache.

```sh
export BENCH_WORK="$(mktemp -d)"
build_dir=/absolute/path/to/binaries-and-results
ln "$build_dir/base" "$build_dir/stock"
bench/pgo-run.sh up single
bench/pgo-run.sh run "$build_dir" warm single warm
bench/pgo-run.sh pair "$build_dir" baseline
python3 bench/pgo-report.py --paired "$build_dir" baseline
bench/pgo-run.sh down
```

The report uses three trials per binary in alternating order. PSS measures the litek8s process. Idle CPU and idle and peak memory use the server's systemd cgroup. The CPU interval is 15 seconds after an eight-second settle period. The readiness times are first successful probes sampled at up to 200 ms intervals. Report the probe uncertainty alongside any startup change smaller than that interval. Deployment, rollout, scale, replacement traffic and Service error counts measure the real-Pod workload. [Real-Pod performance method](../../bench/PGO.md)

## Initial measurements

The implementation base was `443bb63212035c61f27aa44ff36a53c9ce8d9557`. It advances the spec's starting revision `9957e58db63f89eb5461bc0b66014456870ce702` with documentation changes. The live fixture ran on Ubuntu 24.04.5 LTS arm64 with Linux 6.8.0-147 and QEMU 11.1.1 on Apple Silicon. The guest image SHA-256 was `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e`. The bundled release used crun 1.14.1.

The bundled profile earned **85/100**. Deployment, Services and DNS, and PVC integrity all passed. The PVC case verified 32 KiB of data by SHA-256 after replacing the writer Pod, restarting its worker agent, and restarting the API server. The missed weights were CPU HPA (5), memory HPA (3), hard topology spread (4), and required Pod affinity and anti-affinity (3).

The pinned k3s reference earned **100/100**, with all 23 weighted cases passing. Its default metrics components drove both CPU and memory HPA up and down. The bundled L0–L3 corpus also passed all 85 cases. The post-review fixtures reproduced both weighted scores on `9167918`, including bound PVC remounts after each restart and client-side apply for the Deployment rollout.

The supplemental reference L0–L3 run passed 84/85. It reproduced the base fixture's Job restart-policy message mismatch. Kubernetes v1.33.13 rejects explicit `Always` with a required-value error. The corpus expects an unsupported-value error. [Pinned Job validation](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/apis/batch/validation/validation.go#L278-L285)

- `workflow_hpa_cpu` and `workflow_hpa_memory` reported that the bundled profile has the built-in HPA controller disabled.
- `workflow_topology` bound the fourth Pod even though its requested skew allowed only one matching Pod per domain.
- `workflow_affinity` bound Pods that should have stayed pending under required affinity and anti-affinity rules with a peer-namespace selector.

All 825 tests passed on the base and fixture candidate using Rust 1.99.0 and `cargo-nextest` 0.9.140 on arm64 macOS. Six tests were skipped. The initial weighted suites ran using `a0d3446a22e7e8a550de39777cca1fe382d84df0`. The compatibility runner completed repeated immediate exits and terminated descendant processes on success, failure, timeout, and interruption in isolated checks. Helm lint, Bash syntax, ShellCheck, Python compilation, and Git whitespace checks passed.

### Linux performance

The real-Pod benchmark uses a 2-vCPU, 2-GiB Linux guest. The two invocations used `bench/pgo-run.sh pair "$build_dir" base-jitter` and `bench/pgo-run.sh pair "$build_dir" candidate`. Both revisions use identical Rust sources and release flags. All runs used the same 56,432,104-byte release binary, SHA-256 `f91b6bb5c38ccd51100d7ef59e59b107b250268329db21bf5d55b7c3ccfefb76`.

| Single-node measurement | Base vs base, observed range | Candidate pass, observed range |
| --- | ---: | ---: |
| API readiness | 242–249 ms | 69–248 ms |
| Node readiness | 276–290 ms | 105–284 ms |
| Idle PSS | 32.60–32.90 MiB | 32.66–32.88 MiB |
| Peak workload PSS | 35.61–35.98 MiB | 35.89–36.27 MiB |
| Idle cgroup memory | 8.75–9.04 MiB | 8.86–9.03 MiB |
| Peak cgroup memory | 21.14–22.04 MiB | 21.83–22.31 MiB |
| Idle CPU | 0.026–0.042% of one core | 0.028–0.069% of one core |
| Pod LIST p99 | 0.441–0.741 ms | 0.371–1.148 ms |
| Rollout | 0.076–0.112 s | 0.075–0.134 s |
| Scale and verify traffic | 0.695–1.829 s | 0.677–0.736 s |
| Pod recovery | 1.164–1.211 s | 1.186–1.206 s |

The base-against-base medians were 32.69/32.73 MiB idle PSS and 0.029/0.029% idle CPU. The process is within the 65 MiB idle PSS target. The unit cgroup exceeds the 0.01% idle CPU target. The candidate run had zero Service probe errors over 397 requests. The base-against-base run had two errors over 412 requests.

API measurements used a separate 8-vCPU Linux guest and three pairs with `PERF_SECS=1 PERF_RUNS=3 PERF_CONC=32 PERF_OBJECTS=1000 PERF_REPLICAS=100` and WAL enabled. The base-against-base run passed the CI regression threshold. Observed write-to-watch p99 was 0.150–0.216 ms, and GET throughput was 284,155–293,535 ops/s.

The three API comparisons against fixture revision `a78e71f1` passed the same gate. Median GET throughput moved from 295,619 to 299,354 ops/s and p99 from 0.184 to 0.183 ms. Median write-to-watch p99 moved from 0.173 to 0.162 ms. The load-average warnings include recent compilation and benchmark runs on the measurement guest. Samples are an initial repeatability estimate.

The local evidence under `target/spec12/` includes `bundled-post-review/` and `reference-post-review/` with case logs, `bundled-compat-verified/`, `nextest-base.log`, `nextest-post-review.log`, both footprint reports and raw trials under `footprint/results/`, and `api-pairs.tar.gz`. The paired reports reproduced the original summaries and rejected omission of a required scenario after review.
