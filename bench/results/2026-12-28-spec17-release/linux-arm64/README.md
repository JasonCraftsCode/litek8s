# Linux arm64 · Installed actor site

[Español](README.es.md) · [Results across architectures](../README.md) · [Builds and fixture](environment.json) · [Calculated results](summary.json) · [Raw samples](site.tar.xz)

## Three matched trials

| Trial | Install to ready, s | Idle PSS, four / six / seven processes, MiB | Drained PSS, six, MiB | Idle CPU, six, % of one core | Peak with worker, seven + Job, MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 39.658 | 48.21 / 66.75 / 69.24 | 66.73 | 0.297 | 82.86 |
| 2 | 38.791 | 48.21 / 66.76 / 69.34 | 66.50 | 0.257 | 81.97 |
| 3 | 38.707 | 48.86 / 67.41 / 69.90 | 62.42 | 0.527 | 76.72 |

The six-process extension exceeded 64 MiB in every idle window, by up to 3.41 MiB. Coordinator and runner together used 11.63 MiB at the median. Across the three runs the worker alone peaked at 9.55 MiB. The coordinator database and sidecars grew from 378,672 to 2,591,112 bytes in each run. All 78 proposal/read tasks completed without busy retries. Three separate Jobs returned three receipts in total.

Median guest memory used was 131.39 MiB before installation, 139.70 MiB idle, 147.74 MiB drained and 136.43 MiB after removal. During the Job observations the largest guest sample was 178.58 MiB. Median idle CPU was 1.23% for the whole guest, including the observer. The server used 24.97 MiB PSS at idle and the six runtime monitors together used 0.83 MiB. The server, monitors and page cache are outside the process budget. Do not add guest memory to process PSS.

## Installed site

Each installation started from a fresh pair of copy-on-write disks on Apple Silicon with HVF. The [small-host fixture](../../../../CONTRIBUTING.md#small-host-fixture) had one vCPU, 512 MiB RAM, no swap and two 8 GiB disks. A fresh 6 GiB LUKS2 volume held ext4 state. The guest ran the litek8s server with crun, local networking, restricted egress, WireGuard and observability disabled, a private registry and two unrelated echo Pods. There was no pre-existing gateway. No external identity service or optional sender was running.

The Ubuntu 24.04 guest's original `nft` output omitted the interface that the verifier needs to check. That rehearsal failed closed. The measured guests used the three signed Ubuntu 26.04 packages pinned in [environment.json](environment.json). Qualification here depends on this change. The verifier and its checks stayed unchanged.

1. Build the core with `dev/cargo build --release --locked` and its checked PGO profile. The shim inherits release with size optimization and LTO. Build and capture the [actor manifest](../../../../extensions/actors/deploy/README.md) separately before compiling any test features. The actor binaries use optimization level 3, thin LTO and no debug assertions. Check each live executable against this manifest or the pinned Agentgateway 1.8.1 release. The two echo Pods use the same statically linked size-optimized helper.
2. Verify node readiness, DNS and an unrelated HTTP request. Sample the host for 15 seconds. Measure from the start of the management install through enrollment, trusted HTTP rollout, admission and access checks. Disk preparation, local image creation and the separate server startup precede this timer.
3. Sample the seven resident processes together every second for 300 seconds with [cost.py](../../../../extensions/actors/tests/site/cost.py). Capture PSS, CPU including reaped children, cgroup counters, server and monitor PSS, host CPU and memory availability. The gateway, verifier and bridge share a host service cgroup. Never sum those three cgroup counters.
4. Renew the disposable client identities. The coordinator loads its pins at startup and approval requires fresh verification. Scale only the coordinator to zero, apply the renewed pins, restart it against the same journal, then check all seven executables again. The coordinator PID changes between windows. There are no restarts inside either measured window. A preliminary run that only updated the Secret received HTTP 403 and was discarded.
5. From the private client Pod network, release 1, 5 and 20 simultaneous mTLS proposal/read requests in successive waves. Cancel all 26 pending proposals and check for zero receipts and holds. Separately approve a reservation, run one protected Job and verify the signed destruction evidence. Require a single receipt for three units, a successful cleaned attempt and no remaining Job, assignment or worker.
6. Sample another 300 seconds with the site installed and drained. Recheck the receipt and cleanup, fence writers, preserve the encrypted PVCs and remove the extension. Recheck cluster and echo health. Record a separate 15-second host sample after removal. The short host samples provide context only.

Each numbered directory in the archive contains both complete windows, the waves, worker samples, binary hashes and Pod snapshots. The 1 Hz samples include both endpoints. Worker polling sleeps 200 ms between observations. Reported peaks are observed sample maxima except for kernel cgroup peaks. Whole-host memory is `MemTotal − MemAvailable` and includes the test infrastructure. File growth counts database files and their sidecars.

## Separate write and claim workloads

The [load results](load/) used another Linux guest with 10 vCPUs and 14 GiB RAM in a loopback-only network namespace. Both guests shared a physical host during part of the run. These latencies describe the local test harness. The installed one-vCPU site ran the workload above.

Use the [protected write driver](../../../../extensions/actors/tests/common/throughput.rs) with the pinned `ACTORS_AGENTGATEWAY` and `ACTORS_LOAD=five-minutes`. Build the connector integration test with `dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml --features agentgateway-trial --test connector --no-run`. Run `throughput::protected_write_and_direct_inventory` first with the default listener and then with `ACTORS_LOAD_LISTENER=direct-rust-test`. The second listener runs the same optimized test executable. Follow with the [accounting example](../../../../extensions/actors/examples/accounting-bench.rs) built with `dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --example accounting-bench`. Repeat this sequence three times.

Each protected operation has an independent direct inventory control scheduled 50 ms later. CPU per pair includes the listener, load generation, database checks and both requests. Listener CPU alone comes from the child process. Claim CPU covers the local commit. Latency starts with the request and excludes scheduling delays. The raw reports retain those delays separately. The [listener smoke test](load/listeners.json) and [denial tests](load/denials.json) have distinct scopes and do not enter installed-site sizing.

The first test-only Rust listener round started 243 operations at least 100 ms late, with a maximum lag of 6.27 s. The other two rounds had no starts that late. After the installed guest shut down, a [separate diagnostic](load/direct-rust-diagnostic.json) repeated 3,000 pairs with identical release hashes, zero late starts, 22.117 ms p95 and 26.137 ms p99. No cause was established. The diagnostic is excluded from the three-trial medians.
