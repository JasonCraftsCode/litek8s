# Spec 16 on Fedora x86_64 · December 26, 2026

All 15 trials in the [native report](../bench/results/2026-12-26-spec16-amd64/summary.json) passed their functional checks. **The idle memory goal is still open.** After 14,400 writes the candidate leader settled at 42.36 MiB PSS. Its followers used 37.96 and 38.05 MiB. The proposed ceiling is 30 MiB per server. All three stayed below 1% of a core during the final 90 seconds.

## Matched write workload

Three Ubuntu 24.04 KVM guests on [Fedora 45](../bench/results/2026-12-26-spec16-amd64/qualification/host.txt) each had one vCPU, 512 MiB RAM, no swap and separate 8 GiB system and data disks. Four clients updated 128 ConfigMaps at a combined 160 writes/s in three 30-second bursts. A second namespace had to make progress. The test deleted both namespaces after each burst.

| Measure | Previous HA build | Rollout comparison build |
| --- | ---: | ---: |
| Initial idle leader PSS | 30.27 MiB | 29.34 MiB |
| Leader PSS during writes, median of burst medians | 43.53 MiB | 42.98 MiB |
| Cluster CPU across write windows | 49.758 s | 48.238 s |
| Cluster CPU per write | 3.455 ms | 3.350 ms |
| Median of sampled Pod LIST p99 values | 14.29 ms | 12.88 ms |
| Final idle leader PSS | 43.13 MiB | 42.36 MiB |
| Final idle leader CPU | 0.393% | 0.374% |

The server includes its in-process agent once. The write windows include monitors, read probes and the two seconds bracketing each burst. CPU comes from the service and monitor cgroups. Measurements exclude workloads, test clients, VMs, the registry, OpenBao, etcd, Agentgateway and fleet managers. The 3.05% lower total CPU is one observation per build. The uncapped test had a different outcome. The candidate completed 283.13 writes/s against 225.78, while LIST p99 rose from 17.57 to 26.26 ms. After saturation the candidate leader used 43.57 MiB and the previous leader 41.41 MiB. The original uncapped control run failed its service identity check. A complete retry in fresh guests passed. These differences do not establish a general speedup.

### Why the memory gap remains

Compare only the final 90-second idle windows after three equal bursts on the [ARM64 build](spec16-arm64.md) and x86_64. The x86_64 leader used 27.78 MiB file-backed and 14.58 MiB anonymous PSS. ARM64 used 22.56 and 12.77 MiB. File-backed pages account for about 5.22 MiB of the 7.04 MiB gap, roughly 74%. Anonymous pages account for the remaining 1.82 MiB. This does not identify the individual files or separate CPU architecture from host, kernel and code layout. The twelve-burst test and signed manager handoff were additional ARM64 trials.

## Retained control-plane memory

This comparison uses the [same three source variants as ARM64](spec16-arm64.md#retained-control-plane-memory). The baseline is the rollout comparison server above. The second build shares keys in the watch history and evicts entries before the buffer would grow. The third also groups consecutive Raft log locations. The [build records](../bench/results/2026-12-26-control-plane-amd64/builds.json) identify the native level 3 x86_64 PGO profile, partial LLVM profile matches and the identical monitor used throughout.

Each build completed six bursts of 4,800 writes per round. Each ran on three disposable Ubuntu guests with the same sizing as above. PSS is the median for the leader over the initial 15 seconds and the final 90 seconds after cleanup. CPU per write divides CPU time across all three servers and their monitors during the six loaded windows by 28,800. The counters use server process ticks and monitor cgroups. They exclude child processes, clients, applications and third-party services. The earlier three-burst trial used different CPU counters.

In [round 1](../bench/results/2026-12-26-control-plane-amd64/round-1/summary.json), QEMU could not bind an SSH port for the combined build. Setup stopped before sampling. That group restarted in fresh guests 126 seconds later. [Round 2](../bench/results/2026-12-26-control-plane-amd64/round-2/summary.json) used the same binaries and started all three groups together.

| Round | Build | Initial PSS (MiB) | Final PSS (MiB) | Final anonymous PSS (MiB) | Final leader CPU | Cluster µs/write |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | Baseline | 29.56 | 45.00 | 14.85 | 0.304% | 3039 |
| 1 | Watch history | 30.34 | 42.99 | 13.66 | 0.293% | 2989 |
| 1 | Watch history and Raft index | 30.22 | 42.67 | 12.25 | 0.272% | 2854 |
| 2 | Baseline | 29.67 | 35.97 | 14.63 | 0.283% | 3064 |
| 2 | Watch history | 30.23 | 43.27 | 13.83 | 0.272% | 3072 |
| 2 | Watch history and Raft index | 30.37 | 41.68 | 12.13 | 0.293% | 3042 |

Across all three voters, the combined build used **7.07 MiB less anonymous PSS in round 1 and 6.98 MiB less in round 2**. On the leader alone, the differences were 2.60 and 2.50 MiB. All 172,800 updates succeeded. All 36 bursts ended with 4,096 history entries, with no controller relists or read probe failures. Every voter purged through index 17,999 or 18,001.

**Total memory varied.** The sum of the three final PSS medians fell from 123.73 to 117.79 MiB in round 1 and rose from 114.04 to 115.37 MiB in round 2. During the fifth burst in the [second baseline trial](../bench/results/2026-12-26-control-plane-amd64/round-2/control.json.gz), the leader's file-backed PSS fell by 7.48 MiB between consecutive samples. Anonymous PSS changed by only 8 KiB. The process identity was unchanged. The samples cannot establish why those pages stopped contributing to PSS. Both combined leaders exceeded the proposed 30 MiB ceiling.

CPU per write fell by 6.09% in round 1 and 0.71% in round 2. In the [second round](../bench/results/2026-12-26-control-plane-amd64/round-2/alignment.json), launches were within 2 ms and corresponding bursts began within 3.44 seconds. The two runs show no increase in overall CPU per write for the combined build. The magnitude of any improvement remains uncertain.

Replay any of the three raw files in either round directory with `python3 bench/spec16-churn.py --paced --bursts 6 FILE.json.gz`. The files are `control.json.gz`, `watch-only.json.gz` and `combined-index.json.gz`. See the [fixture instructions](spec16-qualification.md#repeating-a-trial) to repeat the workload with `SPEC16_BURSTS=6`.

## Functional groups

Short trials report server and monitor PSS where observed. CPU percentages use one core. Endpoint samples report CPU seconds between observations of the same process. The 100 Hz process counters can miss short-lived tasks.

| Trial | Observed cost | Result |
| --- | --- | --- |
| Live upgrade and rollback | Final median 29.98 MiB, 0.20% CPU | Four Pods and monitors survived three switches. HTTP resumed within 0.85 s. |
| Rollout health | Healthy 34.12 MiB, 1.51% CPU. Fault and recovery 36.08 MiB, 2.64% CPU | Verified rollback with traffic and failed recovery verification without it. The cost includes Pod turnover. |
| Sustained pressure | 37.46 MiB, 0.24% CPU | API and Lease progress continued under injected signals. |
| Site loss | 36.33 MiB after writes resumed | Restored reads in 1.96 s and wrote again 6.11 s after fencing. |
| Gateway | 40.55 MiB, 2.62% CPU over 7.25 s | Direct access and new connections after revocation were denied. |
| Services and image access | Service trial 30.85 MiB, 0.05 CPU s. Image grants 30.71 MiB plus 0.62 MiB monitor, 0.17 CPU s | Registry authentication, snapshot restore, image revocation and namespace recreation passed. |
| Private pull | Worker 28.63 MiB plus 0.55 MiB monitor, 0.15 CPU s | Anonymous access failed. Authorized cold start reached Ready in 0.78 s. |
| Worker moves | Servers 39.79 and 30.73 MiB, 0.44 and 0.13 CPU s | Disruption budget, replacement, credential revocation and 15 stale requests checked. |
| Routing | Ingress 34.08 MiB, 0.33 CPU s. Server relay 39.17 MiB, 0.28 CPU s | DNS, stream and ownership checks passed. Forced WireGuard failures caused a 40.38 s HTTP gap. |

## Build and replay

The [receipt](../bench/results/2026-12-26-spec16-amd64/qualification/receipt.json) covers snapshot `fe9723ca`, using the same release inputs as ARM64. Native Rust 1.100.1 and LLVM 23.1.5 reused the existing level 3 profile. Independent replay reproduced the 56,837,912-byte server. The monitor was byte-identical to the control. LLD verified 9,980 ordered functions. Both LLVM probes recorded positive counts. [Missing and mismatched counters](../bench/results/2026-12-26-spec16-amd64/qualification/lookups.txt) mean coverage was partial. All [19 rollout tests](../bench/results/2026-12-26-spec16-amd64/qualification/rollout.json) and [10 HA tests](../bench/results/2026-12-26-spec16-amd64/qualification/ha.json) passed with no panic markers.

The first private pull stopped during image preparation. The amd64 layer exceeded the verifier's 4 MiB response limit. The [fixture](../bench/node/platform-services.py) now verifies bounded byte ranges and the complete digest. The fresh pull passed. The [reproduction instructions](spec16-qualification.md#repeating-a-trial) include the required images and services.

```sh
python3 bench/spec16-report.py bench/results/2026-12-26-spec16-amd64 --target x86_64-unknown-linux-musl
```
