# Spec 17 · Optimized release benchmarks

[Español](README.es.md) · [Linux arm64](linux-arm64/README.md) · [Fedora x86_64 · 512 MiB](linux-amd64/small/README.md) · [Fedora x86_64 · Jobs](linux-amd64/jobs/README.md)

The [Spec 17a targets](../../../docs/specs/17a-actor-implementation.md#proposed-engineering-targets) allow 64 MiB for the coordinator, runner, connector and whole gateway. The protected deployment also needs a signing bridge and an independent verifier. Use the six-process figure to budget the extension and the seven-process figure when also running the synthetic inventory application. There is no double counting of Agentgateway.

All measurements here require optimized release builds. Source revision `0abdafee602187344a9c127e8ed54c764b5a95d2` has actor tree `264c961c522f17e162e479be269002688750abf3`. The earlier mixed-build sample is excluded. No unoptimized measurements enter this report.

## One vCPU and 512 MiB

**The protected deployment exceeded 64 MiB on both hosts.** The four services met their proposed target on arm64. The two additional processes required for this profile raised the median to 66.76 MiB on arm64 and 98.58 MiB on x86_64. Getting below 64 MiB would require saving more than 2.76 and 34.58 MiB respectively at the median. Budget additional headroom for active work.

| Measurement | Linux arm64 | Fedora x86_64 |
| --- | ---: | ---: |
| Coordinator + runner, idle MiB | 11.63 | 16.88 |
| Four services, idle MiB | 48.21 | 73.68 |
| Six-process extension, idle MiB | **66.76** | **98.58** |
| Seven with inventory, idle MiB | 69.34 | 104.70 |
| Six-process extension after drain, MiB | 66.50 | 107.97 |
| Seven after drain, MiB | 70.40 | 114.83 |
| Extension idle CPU, % of one core | 0.297 | 0.487 |
| Install to ready, seconds | 38.79 | 40.29 |

| Idle PSS by process, MiB | Linux arm64 | Fedora x86_64 |
| --- | ---: | ---: |
| Agentgateway 1.8.1 | 32.60 | 50.43 |
| Signing bridge | 10.01 | 14.43 |
| Site verifier | 8.54 | 10.47 |
| Coordinator | 7.30 | 10.18 |
| Runner | 4.32 | 6.73 |
| Connector | 4.01 | 6.64 |
| Inventory | 2.49 | 6.12 |

All six small installations completed 1, 5 and 20 concurrent proposal/read tasks, cancelled all 156 proposals and separately ran six reviewed Jobs. Each settled three units with one receipt and verified cleanup. The coordinator restarted between windows for renewed reviewer verification. The machines differed in OS, kernel, virtualization and hardware. The measurements cannot isolate an instruction-set effect.

The [separate concurrent Job test](linux-amd64/jobs/README.md) hit memory scheduling limits on the small host. The four-vCPU, 2 GiB fallback used 141.88 MiB for the extension and 147.97 MiB with inventory at idle. Only 7 of 78 launches succeeded, 47 failed and 24 were fenced. The fixed worker input could conflict across attempts. The workload peaked at 14 simultaneous workers. Treat the profile as experimental.

## Independent five-minute load tests

| Fixture and operation | p95 ms | p99 ms | Direct inventory p95 ms | CPU ms |
| --- | ---: | ---: | ---: | ---: |
| arm64 Agentgateway | 19.499 | 22.584 | 2.859 | 21.850 |
| arm64 Rust test listener | 40.435 | 78.757 | 6.739 | 21.943 |
| arm64 claim including commit | 4.457 | 6.402 | 2.580 | 1.433 |
| x86_64 Agentgateway | 44.978 | 59.042 | 6.393 | 60.100 |
| x86_64 Rust test listener | 46.649 | 60.494 | 7.428 | 59.350 |
| x86_64 claim including commit | 3.839 | 10.742 | 1.697 | 1.860 |

The [arm64 load guest](linux-arm64/load/) and [Fedora host](linux-amd64/load/) each completed three rounds per path at approximately 10/s, with 9,000 settlements per path and zero failures in the complete rounds. Both met the proposed 50 ms protected-write and 25 ms claim p95 thresholds in these harnesses. CPU covers the whole protected/control pair and load generation for the listeners, or a single successful claim for accounting. All six accounting rounds rejected all ten attempts after committed revocation and restart.

A separate [incomplete x86_64 Rust attempt](linux-amd64/load/direct-rust-failed.txt) returned HTTP 202. Settlement of that request remains unknown. The replacement used a fresh fixture. The arm64 diagnostic repeat is also outside the medians. Request latency excludes scheduling lag. Agentgateway had 58 starts at least 100 ms late on x86_64 and none on arm64. See the individual reports for delays on the comparison paths. These tests ran separately from the 512 MiB sites.

## Reading the measurements

The memory figures are proportional set size (PSS). Each trial sums the processes at each sample before taking the median of the 301 values. The tables show the median of the three trial medians. The individual role medians need not sum to the aggregate. CPU includes reaped children and is expressed as a percentage of one core. Each installation has two five-minute windows separated by work and cleanup. The drained window retains the installed services.

The load tests run separately. Each scheduled five-minute round sends 3,000 operations at 10/s. Percentiles summarize the three per-run percentiles by their median. The independent inventory client measures application cost. The direct Rust listener is a comparison implementation for tests only. The accounting run exercises SQLite claims and commits locally. None of these is a measurement of Job launch latency.

## Recheck the evidence

From the repository root with Python 3 and its standard library, run the following command.

```sh
python3 -IB bench/results/2026-12-28-spec17-release/verify.py
```

The [offline verifier](verify.py) checks the [file inventory](SHA256SUMS) and recomputes the sampled results. Replaying the stored measurements requires no credentials or running cluster. The checks establish internal consistency. They cannot independently recreate the original environment or rehash executables that are no longer running.
