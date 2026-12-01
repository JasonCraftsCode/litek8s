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

`run.json` records the fixture commit, clients, server version, selected integrations and exact corpus command. `corpus/results.jsonl` and the case logs retain passes, failures and timeouts. A missing case aborts scoring. You can rescore a retained matrix with `python3 compat/workflow-coverage.py score --profile "$profile" "$report_dir/workflows/corpus/results.jsonl"`. The score measures the workflows in the catalog. The compatibility corpus and Kubernetes conformance have separate results.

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
