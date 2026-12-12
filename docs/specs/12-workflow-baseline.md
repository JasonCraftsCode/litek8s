# Spec 12 workflow and performance baseline

> Links under `target/` refer to local artifacts on the qualification host.
> See [published benchmark results](../../bench/results/) for checked-in reports.

The workflow catalog fixes the weights, required workflows, and individual cases. Frequency and impact for local development, edge, and small production clusters guide the weights. A workflow earns its full weight only when every listed case passes. The bundled gate requires 80 points and all three required workflows. The reference gate requires every case to pass. [Workflow catalog](../../compat/workflows.json) · [Spec 12](12-kubernetes-workflow-coverage.md)

## Reproduce the coverage run

Use a disposable cluster with three Ready, uncordoned Linux nodes with unique hostname labels and no hard taints. The PVC case restarts one worker and the API server. Keep a dedicated kubeconfig and pass the executable that owns those restarts. The VM harness provides both.

| Component | Version or configuration |
| --- | --- |
| kubectl | `v1.33.13` |
| Helm | `v3.18.6` |
| Bundled cluster | Release build with crun, local provisioning, built-in networking and the default controller settings |
| Reference | Upstream kubeadm, kube-apiserver, and kubelet `v1.33.13`, with kube-proxy and CoreDNS from kubeadm |
| Reference runtime | Ubuntu containerd `2.2.1-0ubuntu1~24.04.4` |
| Reference networking, PVCs, and metrics | Calico VXLAN `v3.30.7`, Local Path Provisioner `v0.0.32`, and Metrics Server `v0.8.1` |
| Linux build | Cargo and Rust `1.90.0`, release profile, PGO disabled |

Download the clients for their host architecture and verify their published checksums. Put kubectl and Helm first on `PATH`. Build the Linux litek8s binary with `LITEK8S_RELEASE=1 dev/cargo build --locked --release`. The reference harness provisions the cluster with upstream Kubernetes binaries. [Kubernetes client releases](https://dl.k8s.io/) · [Helm release](https://github.com/helm/helm/releases/tag/v3.18.6) · [Creating a cluster with kubeadm](https://v1-33.docs.kubernetes.io/docs/setup/production-environment/tools/kubeadm/create-cluster-kubeadm/)

```sh
# Run from the workflow fixture checkout. Use a fresh scratch directory.
export BENCH_WORK="$(mktemp -d)"
report_dir="$(mktemp -d)"
export LITEK8S_BIN=/path/to/linux/litek8s
export SPEC12_BUNDLED_OPTIONS=--hpa-controller=builtin
profile=bundled-hpa
harness=bench/spec12-cluster.sh
# For the upstream reference, use profile=reference and harness=bench/spec12-upstream.sh.
"$harness" up
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
python3 compat/workflow-coverage.py run --profile "$profile" \
  --kubeconfig "$KUBECONFIG" --restart-hook "$harness" \
  --output "$report_dir/workflows"
compat/run.sh --tiers L0,L1,L2,L3 --target "$profile" --out "$report_dir/compat"
"$harness" down
```

Run `down` after retaining the evidence even when a check fails. Each harness uses three sparse overlays, 2 vCPUs per VM, and an SSH tunnel bound to loopback. Each VM has 3 GiB RAM, with 4 GiB for the upstream control plane. A dedicated directory can reuse a read-only guest image by symlink under `images/`. Override `SPEC12_SSH_BASE`, `SPEC12_API_PORT`, and `BENCH_LAN_PORT` with unused ports when multiple runs overlap. Run performance checks with other guests and build workloads idle.

The fixture records which harness owns its scratch directory and saves the API's `kube-system` UID at startup. The scorer uses a private, flattened copy of the selected kubeconfig context for qualification, cases, Helm, and namespace cleanup. Restart hooks verify the cluster UID through that same context before reaching the VM. On exit or cancellation, the scorer stops the active case and lets its supervisor request namespace deletion before releasing the temporary kubeconfig. Both harnesses tear down guests after a failed startup and recover from a missing or stale SSH control socket. Run `python3 bench/test-spec12-baseline.py` to exercise these checks, profile validation, and benchmark validation without starting guests.

The `bundled-hpa` profile matches the current server default. The example pins the flag so it also works with older binaries. To reproduce the HPA-disabled baseline, set `SPEC12_BUNDLED_OPTIONS=--hpa-controller=disabled` before provisioning and use `profile=bundled`. The scorer verifies the recorded controller mode for both profiles. Both use the same workflow weights and required cases.

The upstream harness verifies the add-on manifests by SHA-256. Its smoke test confirms cross-node traffic, policy, persistent storage, and node and Pod measurements before the workflow suite. Metrics Server uses the kubelets' self-signed serving certificates through the private VM network with TLS verification disabled for that scrape. The Ubuntu package mirror can retire the pinned containerd patch version. When updating that pin, record the new package version and rerun reference qualification. [Reference harness](../../bench/spec12-upstream.sh) · [Add-on configuration](../../bench/node/spec12-upstream/kustomization.yaml)

`run.json` records the measured profile, fixture commit, clients, server version, selected components, and checksums of the workflow catalog and results. Bundled runs verify WAL storage, crun on all nodes, built-in networking and policy, the default local-path StorageClass, and the HPA controller selected by the profile. Reference runs verify the pinned kube-apiserver and kubectl release commit and the kubelet version on each node. The Service workflow checks that the ready EndpointSlice addresses match both ready Pods. `corpus/results.jsonl` and the case logs retain passes, failures, and timeouts. Rescore a complete run with `python3 compat/workflow-coverage.py score "$report_dir/workflows"`. The compatibility corpus and Kubernetes conformance have separate results.

## Reproduce paired performance checks

Measure equivalent litek8s release builds on the same quiet Linux guest. Build the base and candidate with the same toolchain and flags. To measure repeatability, run the same litek8s revision on both sides. Run the API driver by its absolute path from the checkout containing the candidate revision.

```sh
export PERF_WORK=/absolute/path/to/api-results
export LITEK8S_RELEASE=1
/path/to/fixtures/bench/perf-compare.sh --pairs 3 <base-sha>
```

The driver verifies positive sample counts, zero request errors, and the comparison schema before using a trial. The rollout benchmark also requires successful background writes with zero errors. The driver retains the raw trials and reports native-unit medians, ranges, and changes for API throughput and p99, including write-to-watch latency. Preserve the scenario knobs when comparing with these ranges. [API performance method](../../bench/PERF.md)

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

The baseline merged into local `main` at `613267d9f2cba072f6966588b7be2921f9eb87c6` after both required independent reviews approved the same head. At that revision, bundled litek8s scored 85/100 with all three required workflows passing, and stock kubeadm Kubernetes v1.33.13 scored 100/100. Both runs verified that the primary and peer namespaces were removed. The post-merge smoke passed all 13 fixture tests and reproduced both scorecards. The retained API and Rust measurements come from `774f821`, which has the same product and benchmark code. [Review record](../../target/spec12/review-record.md) · [Bundled run](../../target/spec12/bundled-peer-cleanup-coverage/coverage.md) · [Upstream run](../../target/spec12/reference-peer-cleanup-coverage/coverage.md) · [Post-merge smoke](../../target/spec12/piece1-merged-smoke.log)

The implementation base was `443bb63212035c61f27aa44ff36a53c9ce8d9557`. It advances the spec's starting revision `9957e58db63f89eb5461bc0b66014456870ce702` with documentation changes. The live fixture ran on Ubuntu 24.04.5 LTS arm64 with Linux 6.8.0-147 and QEMU 11.1.1 on Apple Silicon. The guest image SHA-256 was `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e`. The bundled release used crun 1.14.1.

The bundled profile earned **85/100**. Deployment, Services and DNS, and PVC integrity all passed. The PVC case verified 32 KiB of data by SHA-256 after replacing the writer Pod, restarting its worker agent, and restarting the API server. The missed weights were CPU HPA (5), memory HPA (3), hard topology spread (4), and required Pod affinity and anti-affinity (3).

The bundled L0–L3 corpus passed all 85 cases. The post-review bundled fixture reproduced the weighted score on `9167918`, including bound PVC remounts after each restart and client-side apply for the Deployment rollout.

Upstream Kubernetes earned **100/100**, passing all 23 scored cases on fixture revision `a4af5eef85434059bedb2acfbd148fb28390fb22`, and passed all 85 L0–L3 compatibility cases. The API server and kubectl both reported release commit `c029d48d28322ad0369aabdcf8b656fd3195cd30`. The CPU and memory HPAs each scaled out under load and back in when it stopped. The PVC checksum survived both a changed worker kubelet PID and a replacement API server container.

After the fixture ownership changes, the bundled run at `431b066` and the upstream run at `d986d3c` reproduced their scores. Both passed the two affected L1 Pod admission cases. Each harness refused both restart actions when its kubeconfig selected the other live cluster. Both clusters were torn down after verification.

The original `invalid_job_restart` compatibility case reproduced a message mismatch against upstream. Both servers reject the invalid setting and identify the allowed policies. The revised case checks that behavior and the field path. [Pinned Job validation](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/apis/batch/validation/validation.go#L278-L285)

- `workflow_hpa_cpu` and `workflow_hpa_memory` reported that the bundled profile has the built-in HPA controller disabled.
- `workflow_topology` bound the fourth Pod even though its requested skew allowed only one matching Pod per domain.
- `workflow_affinity` bound Pods that should have stayed pending under required affinity and anti-affinity rules with a peer-namespace selector.

All 825 tests passed on the base and fixture candidate using Rust 1.99.0 and `cargo-nextest` 0.9.140 on arm64 macOS. Six tests were skipped. Separate runs marked the service account token binding test and the NetworkPolicy selector test as leaky. Both passed isolated reruns without that annotation. The compatibility runner completed repeated immediate exits and terminated descendant processes on success, failure, timeout, and interruption in isolated checks. Helm lint, Bash syntax, ShellCheck, Python compilation, and Git whitespace checks passed.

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

Three fresh pairs against `431b066c872c6a78df2fdcae339635f430046a9a` passed with sample validation enabled. Median GET throughput moved from 291,549 to 297,435 ops/s and median write-to-watch p99 from 0.168 to 0.149 ms. The raw trials and report are in `api-ownership-pairs.tar.gz`.

The local evidence under `target/spec12/` includes `bundled-ownership-coverage/` and `reference-ownership-coverage/` with workflow results and logs, `ownership-context-guard.log` with the restart rejection results, and both L0–L3 compatibility matrices. The reference package and component versions are in `upstream-package-versions.txt` and `upstream-components.json`. The nextest logs, footprint reports, raw trials under `footprint/results/`, and both API comparison archives are in the same evidence directory.
