# Spec 16 on ARM64 · December 26, 2026

The main memory risk is the control plane after sustained writes. The candidate leader began below the proposed 30 MiB idle ceiling and stayed **5.98 MiB over** it in the 30 seconds after saturation. Idle CPU returned below 1% of one core. The previous build also exceeded the memory ceiling after load. See the [qualification matrix](spec16-qualification.md) for the scope of each check.

## Three voters under load

Each arrow goes from the previous build to the rollout comparison build. Each voter had one vCPU, 512 MiB RAM, no swap and separate 8 GiB system and data disks. These Ubuntu ARM64 guests ran on Apple silicon with hardware virtualization. The in-process agent counts once. The figures include the server and its litek8s container monitors. They exclude workload processes, test clients, hypervisors, the registry, OpenBao, etcd, Agentgateway and external managers.

| Leader phase | Seconds | Median PSS (MiB) | CPU (% of one core) | Writes/s |
| --- | ---: | ---: | ---: | ---: |
| Before | 15 | 23.45 → 23.75 | 0.28 → 0.16 | — |
| 1 writer | 30 | 33.70 → 33.57 | 37.22 → 39.03 | 845 → 771 |
| 2 writers | 30 | 35.30 → 35.35 | 52.31 → 48.10 | 976 → 945 |
| 4 writers | 30 | 36.12 → 36.43 | 62.51 → 56.03 | 1760 → 1325 |
| 4 writers | 120 | 36.78 → 36.85 | 58.77 → 58.92 | 1074 → 1305 |
| After | 30 | 36.97 → 35.98 | 0.16 → 0.17 | — |

Four writers updated 128 ConfigMaps in one namespace. The candidate leader reached 38.03 MiB peak PSS during the long burst. Its followers used 33.18 and 32.84 MiB median PSS and 29.61% and 29.31% CPU. A Pod in another namespace became Ready in 263 ms. There were no failed read probes or relists. The 99th percentile for the sampled Pod lists was 61.78 ms previously and 3.73 ms in the candidate. Each build ran the ramp once with other host activity. The changing write rate and latency make the ramp unsuitable for estimating a speedup.

After cleanup, every voter had just its main process. The candidate leader's anonymous PSS rose from 4.21 to 12.30 MiB, and file-backed PSS from 19.54 to 23.68 MiB. Store history accounted for 1.57 MiB of logical data at the end of saturation. That counter cannot by itself explain the resident change or establish a leak.

## Equal write counts

Four clients each sent 40 updates per second for 30 seconds, three times per build. The harness verified every writer's count and final values, deleted both namespaces between bursts and checked that no monitors survived cleanup. CPU per write includes all three voters, the concurrent read and readiness checks and the two seconds bracketing each burst. It measures the cost of this mix.

| Phase | Seconds | Leader median PSS (MiB) | Leader CPU (% of one core) | Cluster CPU (µs/write) |
| --- | ---: | ---: | ---: | ---: |
| Before | 15 | 23.04 → 23.56 | 0.46 → 0.12 | — |
| Burst 1 | 30 | 32.00 → 32.17 | 11.00 → 8.55 | 1312 → 1024 |
| Idle | 20 | 33.23 → 33.17 | 0.51 → 0.25 | — |
| Burst 2 | 30 | 35.06 → 34.73 | 10.72 → 8.30 | 1281 → 999 |
| Idle | 20 | 34.57 → 34.11 | 0.27 → 0.25 | — |
| Burst 3 | 30 | 36.30 → 36.19 | 7.82 → 8.35 | 953 → 1005 |
| Idle | 90 | 36.71 → 35.32 | 0.39 → 0.40 | — |

Each build completed 14,400 updates. Median CPU across bursts was 1281 → 1005 µs per write for all three nodes. CPU varied between bursts and the ordering reversed in the third burst. The median difference cannot establish a general improvement. In the final idle window the candidate leader used 12.77 MiB anonymous and 22.56 MiB file-backed PSS. Its total went from 35.64 to 35.34 MiB between the first and last ten samples. The next trial extends this measurement to twelve bursts. A wrapper edit interrupted the candidate's output copy after all seven phases. The complete guest samples were recovered from the runner's temporary output and every original summary field was verified by replay.

## Twelve bursts on the same candidate

All three voters completed [57,600 writes](../bench/results/2026-12-26-spec16-arm64/paced-extended.json.gz) over 14 minutes and 52 seconds including cleanup. There were no restarts, leadership changes, read probe failures or controller relists. Median idle leader PSS was 23.50 MiB before load, 35.61 MiB after burst three and 37.05 MiB over the final 90 seconds. It ranged from 36.97 to 37.84 MiB over the last six idle windows. Followers finished at 32.27 and 32.45 MiB. All three exceeded the proposed 30 MiB ceiling. Final CPU was 0.51%, 0.35% and 0.36% of one core respectively. The leader and monitors peaked at 39.58 MiB PSS.

The [leader memory maps](../bench/results/2026-12-26-spec16-arm64/leader-maps.json) show an additional 4.35 MiB of executable code pages and 9.23 MiB of anonymous PSS between startup and final idle. PSS for the executable's data segments was unchanged. Logical store history stayed between 1.57 and 1.60 MiB at the end of each burst. This does not identify the live allocations or rule out a slow leak. A multi-hour trial is still needed.

The first attempt was rejected when the service identity check failed during burst eight. This run used 100 Hz process ticks for the server and the monitor cgroup counter. Median CPU per write was 1,409 µs across the three voters including read and readiness checks. The server counter excludes child CPU, so it cannot be compared directly to the three-burst figures. Process identity checks remain mandatory.

## Retained control-plane memory

The watch history keeps the same limits of 4,096 entries and 16 MiB of serialized data. It now evicts old entries before appending a change that would exceed either limit. Repeated updates share a key when the previous revision and key match. The in-memory Raft index groups up to 256 consecutive entries with the same leader and log segment. Each entry still has its own offset, length and compatibility generation. The disk format, snapshot interval and purge policy are unchanged.

Three clusters ran concurrently on the same Apple M4 Max. Each build completed six bursts of 4,800 writes. The baseline used the server from the twelve-burst trial. All builds used the same level 3 ARM64 PGO profile and identical monitors. LLVM reported partial profile matches. This is a comparison of these builds on one host.

| Build | Initial PSS | Final PSS | Final anonymous PSS | Final CPU | Cluster µs/write |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline | 23.73 | 37.71 | 13.07 | 0.40% | 1075 |
| Watch history | 23.80 | 35.70 | 11.88 | 0.41% | 1036 |
| Watch history and Raft index | 23.36 | 34.05 | 10.36 | 0.39% | 1024 |

PSS values are leader medians in MiB. Final CPU is the leader's share of one core over 90 seconds after cleanup. CPU per write divides total server and monitor CPU time across all three voters in the six loaded windows by 28,800. It includes the concurrent probes. Third-party processes are excluded.

The combined leader retained **3.65 MiB less** than the baseline after cleanup. Anonymous PSS accounted for 2.71 MiB of the difference and file-backed PSS for 0.94 MiB. Growth from each leader's own starting point fell from 13.98 to 10.70 MiB. The followers finished at 30.07 and 30.21 MiB. All three still exceeded the proposed 30 MiB ceiling.

Each build retained all 4,096 history entries at the end of every burst. During final idle, each voter's `raft/log/purged.json` showed index 18,000. There were no restarts, leadership changes, failed read probes or controller relists during the bursts. The combined build used 4.7% less CPU per write overall. It used more CPU than the baseline in two of six bursts, so the size of any CPU benefit remains uncertain.

The [summary](../bench/results/2026-12-26-control-plane-arm64/summary.json) records build identities and each idle window. Replay the [baseline](../bench/results/2026-12-26-control-plane-arm64/control.json.gz), [watch](../bench/results/2026-12-26-control-plane-arm64/watch-only.json.gz) and [combined](../bench/results/2026-12-26-control-plane-arm64/combined-index.json.gz) samples with `python3 bench/spec16-churn.py --paced --bursts 6 FILE.json.gz`.

## Rollout decisions and upgrades

- **Application health.** Two Ready Deployments in separate namespaces used four-second samples and eight-second windows to accelerate the trial. The default stays at 30 seconds per application. Each deployment first established a healthy window. The new versions failed about half of their HTTP requests, returning 78 errors in total. They stayed within the absolute 90% limit and breached the optional five percentage point increase over the healthy revision. Both reverted. The controller confirmed `RolledBack` with 75 new requests in one namespace and reported `RecoveryFailed` with `InsufficientTraffic` in the other. No application samples are scheduled without an active policy.
- **Cost.** The server and observed monitors used 28.72 MiB median PSS and 0.47% CPU over 8.50 seconds in the healthy phase. Fault injection, Pod turnover and rollback verification together used 30.00 MiB and 0.78% over 16.60 seconds. This comparison includes the whole rollout. It cannot isolate the cost of scraping.
- **Live replacement.** Four Pod UIDs, container IDs and monitor processes survived upgrade, rollback and a second upgrade. HTTP succeeded within 0.22 seconds of each switch. The last two 20-second idle windows measured 24.41 and 24.74 MiB with 0.05% and 0.10% CPU.
- **Pressure.** Private memory and PID signals and a limited filesystem held the node under pressure for 120 seconds. Eviction, blocked placement, API progress, Lease renewal and stabilized recovery passed. The embedded server used 31.37 MiB and 0.08% over 118.19 seconds of samples. Physical exhaustion remains untested here.

## Recovery and service boundaries

**Site loss.** The fixture transferred a verified logical etcd export, server state, a Secret and local PVC data, with keys sent separately. It fenced the source VM before restoring on the second host. The restore rejected a wrong key and a missing encryption policy. A fresh reader served the acknowledged bytes in 0.75 seconds from restore start. A second Pod durably extended them within 4.49 seconds of starting the fence. Transfer time is excluded. Server plus monitor PSS was 29.93 MiB for the original writer, 28.79 MiB for the reader and 29.30 MiB after writes resumed. This covers one quiesced local volume and one acknowledged payload.

**Agent traffic.** A trusted OCI Job reached synthetic API, MCP and chat endpoints through Agentgateway 1.8.1. Direct access and new connections after route withdrawal were denied. The server and monitors used 34.63 MiB and 1.21% over 4.97 seconds. Established sessions and upstream cancellation require separate checks.

The next figures use final PSS and CPU seconds accumulated between two samples of the same process. They are short functional trials. Monitor memory is listed separately where available.

| Trial | Process | Final PSS (MiB) | CPU seconds |
| --- | --- | ---: | ---: |
| Registry and OpenBao | Server | 26.48 | 0.02 |
| Cached image grants | Server | 25.89 | 0.05 |
| Cold TLS pull | Server | 24.95 | 0.02 |
| Cold TLS pull | Worker | 23.51 | 0.04 |
| Private ingress | Server | 28.42 | 0.10 |
| Worker transfers | Cluster A server | 33.26 | 0.10 |
| Worker transfers | Cluster B server | 25.66 | 0.04 |
| WireGuard | Server and relay | 33.47 | 0.08 |
| WireGuard | First worker and monitor | 18.79 | 0.05 |
| WireGuard | Second worker and monitor | 18.60 | 0.05 |
| WireGuard | Other relay | 17.06 | 0.02 |

- **Services.** Two authenticated registries exchanged verified OCI manifests in both directions. OpenBao restored its snapshot and exercised Kubernetes login, rotation and revocation. The cached-image trial denied a different namespace, revoked access and reuse of a recreated namespace. The running authorized container survived. Its monitor used 0.57 MiB.
- **Cold pull.** Distribution 3.1.5 denied the anonymous pull. With the private CA and a Pod pull Secret the worker fetched the same digest and the Pod became Ready in 0.26 seconds. The initially empty runtime cache held only that manifest. The worker started at 17.15 MiB and its monitor ended at 0.56 MiB.
- **Private ingress.** Both origins served HTTP with 81 successes and zero failed probes. DNS, an open stream, stale grant rejection and another controller's Service status were checked. This used a private route and local Service endpoints.
- **Fleet.** An independent manager moved a standalone worker into A, then B, back to A and out. It honored the disruption budget, required a healthy replacement, inspected a dispatched enrollment after interruption and verified rejection of old credentials. Worker PSS at the three enrollments ranged from 15.83 to 15.89 MiB. A separate client read the shared journal after lost replies. The manager rejected 15 delayed commands before invoking the adapter. Each enrollment has its own process lifetime.
- **Manager handoff.** The [second four-guest trial](../bench/results/2026-12-26-spec16-arm64/handoff.json) used two keys and one site journal. After each lost enrollment reply, the site switched owners and denied the former manager's queued command. The new owner inspected the enrollment without repeating it. The site verified 15 signed commands, rejected three from former owners and rejected 15 stale revisions. Final server PSS was 33.30 MiB on A and 25.22 MiB on B. The servers consumed 0.11 and 0.03 CPU seconds during the trial. Worker PSS at enrollment ranged from 15.77 to 15.84 MiB. Key handling, signing and journaling all ran outside the measured processes.
- **Mesh.** Firewall drops forced traffic from a direct route through two successive relays and back to direct. Both directions preserved the source IP. Each delivered 111 of 289 probes including the deliberate outages. The longest HTTP gap was **43.23 seconds** with a 40-second receive window. Applications must tolerate a visible interruption.

## Reproduce and interpret

See the [runner and prerequisites](spec16-qualification.md#repeating-a-trial). The [summary](../bench/results/2026-12-26-spec16-arm64/summary.json) includes each node, the main process and monitor split, cgroup usage and guest headroom for the ramps. Run the [evidence checks](../bench/spec16-report.py) from the checkout root.

Save the two `churn` outputs as `control.json.gz` and `candidate.json.gz`, and the two `paced` outputs as `paced-control.json.gz` and `paced-candidate.json.gz`. For the candidate use `pressure.txt` and each remaining group name with a `.json` extension. The analyzer also accepts gzip-compressed JSON. Include the candidate release receipt and supporting verification files under `qualification/`.

```sh
python3 bench/spec16-report.py bench/results/2026-12-26-spec16-arm64
```

PSS apportions shared physical pages. CPU in the two ramps comes from cumulative service and monitor cgroup counters over the actual sampling interval. Other trials use 100 Hz process counters. Short windows are coarse and processes that exit between samples can be missed. Cgroup memory includes other charges and must stay separate from PSS.

The [release record](../bench/results/2026-12-26-spec16-arm64/qualification/receipt.json) identifies a local source snapshot and a native Rust 1.100.1, LLVM 23.1.5 replay. The server grew by 9,152 bytes to 47,112,696 bytes. The build reused the qualified level 3 profile and function ordering. LLVM accepted positive counts in both probes and reported profile mismatches, so coverage is partial. The replay reproduced the server. Its automatic monitor comparison pointed to an earlier scratch build. A separate byte comparison matched the rebuilt monitor to the release monitor used for both builds. Earlier mismatched trials are excluded. This is ARM64 evidence only.
