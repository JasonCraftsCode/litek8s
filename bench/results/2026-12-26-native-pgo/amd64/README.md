# Native x86_64 qualification on Fedora

[Release decision and input hashes](../README.md) · [Initial measurements](initial/summary.csv) · [Final measurements](final/overview.json)

Run `python3 verify.py` in this directory to check the tables against the individual trials and compare [all 153 staged binary pairs](staged.json.gz) to their build records. The [release check](../../../PGO.md#verify-a-benchmark-binary) separately verifies the executable itself.

## Corrected release

The [final receipt](final/receipt.json) identifies the ordered 57,358,904-byte server and the 647,976-byte standalone monitor. The Fedora builder applied the lease shutdown change to the verified training snapshot. The source identity `43941cf7` comes from the originating checkout. Both compiles reused the level 3 profile trained on `992f4ff9`. The [diagnostic replay](final/replay.sha256) reproduced the release bytes. LLD [verified 9,920 ordered functions](final/order-summary.txt), including 7,744 litek8s names. Both the [library](final/lib-server.txt) and [executable](final/bin-server.txt) had positive counts despite [missing and mismatched lookups](final/lookups.txt).

[Three new trials](final/trials.json.gz) used a fresh group of three voters. Each trial killed the confirmed leader, checked an acknowledged ConfigMap write and its UID, resumed a watch and waited for DNS and ClusterIP convergence after rejoin. All writes survived. The first successful write took 5.01, 5.57 and 5.71 s. There were zero failures in 589 ordinary requests and six in 399 during loss and rejoin. All nine node journal checks were free of panic markers and shutdown timeouts.

Median leader PSS was **35.77 MiB idle** and 41.01 MiB at peak. Idle CPU was 0.423% of one core. The 200 paced LISTs consumed 216.83 ms of server CPU. The revised release was retested only for leader loss. The other roles below describe the training snapshot.

In a separate Rust 1.90 debug build, the ten-test HA suite passed three times with the shutdown-aware test harness. All checked histories were linearizable. One test produced a 60-second warning and passed. The release build used Rust 1.100.1.

## Compiler comparison before the lease change

All [four builds](initial/builds.json) used the same sources and default features, native Alpine musl Rust 1.100.1, LLVM 23.1.5, symbol stripping, function ordering and an identical unprofiled shim. Only the refreshed level 3 release underwent the [compiler replay and release gate](initial/receipt.json). The labels below match the [84 trial records](initial/trials.json.gz).

| Build | Server level | Profile | Server bytes |
|---|---|---|---:|
| `base` | 3 | December 16, level 3 | 58,038,616 |
| `release` | 3 | Fresh level 3 | 57,355,064 |
| `size` | s | Reused fresh level 3 | 46,595,096 |
| `sizes` | s | Fresh s | 49,249,240 |

The two [level 3 profiles](initial/overlap-release-base.txt) had 65.931% edge overlap. Comparing fresh [level 3 and size profiles](initial/overlap-release-sizes.txt) yielded one common function out of 170,944 in the size profile and 0.000% edge overlap. Reusing level 3 at `s` increased idle PSS in every core role. Training at `s` reduced the file by 14.13% versus fresh level 3 but increased CPU for the deployment workload in every role.

| Role | Idle MiB, old | Fresh 3 | Reused at s | Fresh s | Rollout CPU ms, fresh 3 | Fresh s | CPU change |
|---|---:|---:|---:|---:|---:|---:|---:|
| Worker | 21.12 | 20.16 | 26.36 | 18.96 | 194.15 | 246.01 | +26.7% |
| Follower | 28.41 | 28.55 | 33.71 | 25.37 | 1,002.14 | 1,033.83 | +3.2% |
| Single | 32.01 | 31.45 | 37.11 | 29.41 | 782.95 | 854.45 | +9.1% |
| Leader | 37.05 | 35.75 | 39.37 | 32.80 | 1,419.13 | 1,533.89 | +8.1% |

The separate fixed-count workload also cost 2.0–8.1% more CPU with fresh `s` than fresh level 3. Refreshing level 3 alone reduced rollout CPU for three roles, with a 0.18% increase on the follower. The fixed-count follower and single-node CPU medians increased. The [summary](initial/summary.csv) includes ranges for all variants. The leader exceeded the proposed 30 MiB idle ceiling even with size training.

Ordinary probes passed 8,532 of 8,532 times. During 12 forced failovers, 18 of 1,511 probes failed. All watches resumed and every acknowledged write survived.

### Monitor and microVM results

Eight active log monitors together used 1,255 KiB PSS and 0.051% of one core with the level 3 release. The dedicated and shared KVM trials measured guest service and supervisor PSS separately from the node agent.

| Topology | Node agent MiB, 3 / s | Guest services MiB, 3 / s | Agent idle CPU, 3 / s |
|---|---:|---:|---:|
| Dedicated | 25.21 / 26.75 | 11.05 / 12.72 | 1.014% / 1.030% |
| Shared | 25.09 / 26.12 | 12.26 / 13.88 | 1.709% / 1.745% |

Both rows use matching training. The VMM process includes guest memory, so adding it to the in-guest measurements would double count. Dedicated checks included readiness, Service access, exec, logs and exit. The shared surge passed 642 of 642 probes. The dedicated fixture lacked capacity for two simultaneous 320 MiB reservations.

### Method

- Both training runs used two vCPUs and 3,072 MiB per node. The merge weights were 9, 8, 6, 4 and 2 for the dedicated KVM guest, worker, follower, single node and leader. The eight shim profiles were separate. Training covered admission mutation, in-place resize and HPA scale-up.
- The host was a Fedora 45 Xeon E5-2697 v3. After compilation, seven CPU-affinity groups ran disposable Ubuntu 24.04.5 KVM nodes with one vCPU, 512 MiB RAM, no swap and separate 8 GiB OS and data disks. Each group reused a warm BusyBox 1.36.1 image cache and reset data per trial. Build order followed the table, reversed it, then repeated it. Results are medians of three. Small differences can reflect scheduling.
- Each node checked the running executable and staged server and monitor digests. After an eight-second settle, the harness measured 15 seconds of idle CPU. PSS comes from the selected process's `smaps_rollup` and CPU from its systemd unit. Rollout CPU covers deployment, rolling update, scaling and Pod replacement. Application containers, other services, kubectl and the hypervisor are excluded.
- API tests used 20 warmups then 200 authenticated Pod LISTs on a reused connection with 10 ms pacing. The worker served 40 log reads. The [fixture differences](initial/harness.diff) document the staged harness. Pacing includes background work and differs from the ARM64 batch, so compare compiler variants within each platform.
- The compact [initial](initial/provenance.txt) and [final](final/provenance.txt) records combine the native build metadata, verified profile digests, merge settings and ordering details from the build logs. The evidence transfer passed all 544 file checks. Receipt references use local filenames.
