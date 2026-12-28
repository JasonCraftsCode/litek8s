# Native ARM64 qualification

[Decision](../README.md) · [Paired level 3 results](standard.md) · [Paired size results](size.md) · [All samples](samples.json.gz) · [Summary](summary.json)

## Corrected release build

The [final receipt](final/receipt.json) identifies the corrected source and executable. Training used the same release settings on the immediately preceding source. Adding lease renewal to the HA shutdown group changed the executable digest without changing its length. Each product crate gained one missing lookup, while the mismatch totals stayed the same. The final replay reproduced both the ordered executable and the unprofiled monitor byte for byte. Both receipts use the filtered executable probe for `node_agent_with_integrations`. It reported an accepted count of 43,762 both times. Library output can interleave across parallel compiler units and is supplemental.

The [shutdown evidence](ha-checks.json) includes the original worker panic, five post-fix repeats and the full HA check. On the [corrected server](final/upgrade.txt), the compatibility and storage drills passed again with seven of seven acknowledged writes recovered in each mode. An additional six-node trial on the corrected server used 135.60 MiB at idle and 138.81 MiB during traffic. A two-Pod run reported 23.43 MiB before observation, 28.31 MiB during observation and 28.36 MiB after. Both trials ran during compiler replay.

A separate [30-case comparison](final/paired.md) measured the shutdown change after compilation stopped. Both arms used the fresh level 3 profile in ABBAAB order per role. See the [raw records](final/samples.json.gz) and [summary](final/summary.json).

| Role | Before idle MiB | Corrected idle MiB | Corrected peak MiB | Corrected idle CPU | Before / corrected CPU per LIST, µs |
|---|---:|---:|---:|---:|---:|
| Worker | 16.10 | 16.07 | 17.62 | 0.023% | — |
| Follower | 22.30 | 22.43 | 26.73 | 0.252% | 185.39 / 167.77 |
| Single | 25.46 | 25.32 | 29.53 | 0.062% | 43.65 / 42.18 |
| Leader | 28.69 | 28.74 | 33.66 | 0.257% | 150.77 / 154.60 |

Each idle delta was under 0.15 MiB. Normal Service probes recorded 0/2,169 failures before and 0/2,125 after the fix. During leader loss and rejoin, 6/374 failed before and 2/298 after. Every acknowledged write survived and watches resumed. Median failover was 5.20 and 5.41 seconds respectively. Follower p99 rose from 2.45 to 4.63 ms. The three-run ranges were 2.05–3.33 and 3.40–5.85 ms. This merits more latency testing even though measured follower CPU fell. The earlier run of the same pre-fix executable had a 4.87 ms median p99.

### Longer follower check

The [follow-up](final/follower.json.gz) used a fresh three-voter group with no other benchmark clusters running. A staged harness increased the paced sample count and saved the timings. To repeat with the current runner, use `PGO_LIST_SAMPLES=1500 PGO_LIST_BATCH=6000` for four follower trials in the order below. Each used 20 warmups, 1,500 authenticated LISTs with a 10 ms pause and a separate batch of 6,000 unpaced requests. The CPU column counts the local follower during the unpaced batch.

| Build in run order | LIST p50 ms | LIST p99 ms | CPU µs/LIST | Successful Service probes |
|---|---:|---:|---:|---:|
| Corrected | 2.92 | 5.41 | 162.47 | 680 / 680 |
| Before | 2.96 | 5.59 | 164.91 | 682 / 682 |
| Before | 2.59 | 5.26 | 191.78 | 668 / 668 |
| Corrected | 2.21 | 5.10 | 231.75 | 658 / 658 |

The p99 ranges overlapped. The larger sample did not reproduce the earlier increase. CPU varied considerably, especially in the last run. Two trials per build cannot establish a sustained CPU difference. In this directory, run `python3 summarize.py follower` to check all 6,000 paced timings, binary identities, CPU batches and probe totals. Run `python3 summarize.py corrected | cmp - final/summary.json` to check the earlier 30 trials and the application and cluster samples.

## What was compared

The following optimization experiments predate the lease fix. All four servers use the same application source and the same 594,192-byte standalone monitor. The rows separate the effect of profile freshness from the effect of changing compiler optimization. Names in parentheses identify the data in `samples.json.gz`.

| Server | Training level | Final level | Server bytes | LLVM missing lookups | Hash mismatches |
|---|---:|---:|---:|---:|---:|
| December 16 profile (`base`) | 3 | 3 | 47,788,656 | — | — |
| [Fresh release](qualification/provenance.txt) (`head`) | 3 | 3 | 47,103,544 | 21,366 | 3,020 |
| [Reused fresh profile](reused-replay/provenance.txt) (`reuse`) | 3 | s | 39,528,144 | 130,153 | 0 |
| [Fresh size build](size-replay/provenance.txt) (`size`) | s | s | 41,748,736 | 10,013 | 904 |

The control uses the December 16 [ARM64 profile](../../2026-12-16-release-pgo/qualification/provenance.txt) on the new code. It is a different executable from the December 16 release. Only `head` goes through the [level 3 qualification gate](qualification/receipt.json).

### What the compiler used

[Changing the optimization level](overlap.txt) left just one common function out of 166,476 in the size profile. LLVM reported 0.000% edge overlap. The [older level 3 profile](overlap-existing.txt) had 124,414 common functions and 74.669% edge overlap with the fresh level 3 profile. The same profile compared with itself had 100%.

Both application crates had nonzero accepted counts in both matched replays. The mismatched replay produced no positive count in either probe. A function LLVM cannot find does not contribute a hash mismatch. That explains why the row with zero mismatches performed so poorly on coverage. This comparison uses the recorded lookups, the hot code probes and the replay checksums together. The lookup totals cover both product crates. They do not count unique source-level functions or estimate the fraction of runtime optimized.

The compiler records for [level 3](standard.flags), [reuse](reused.flags) and [size](size.flags) show the effective optimization flags and profile paths. The metadata and Rust symbol disambiguators changed between the levels. All three diagnostic builds reproduced their respective server and monitor bytes, including the build with ineffective profile reuse. A byte comparison alone cannot establish useful PGO coverage.

## Six nodes with one Pod per node

Three independent installs per build used one leader, two followers, three workers and six crun monitors. The guest clocks agreed within 250 ms at every sample. Each node served 120 HTTP requests during the traffic window. Each memory entry is the median of three time-series medians. CPU is the sum across the twelve litek8s processes expressed as a percentage of one core. The intervals in parentheses span all three observations.

| Workload | Previous profile | Fresh level 3 | Fresh size |
|---|---:|---:|---:|
| 15 s idle, MiB | 143.91 | 135.31 | 120.59 |
| 24 s traffic, MiB | 147.94 | 138.59 | 124.08 |
| Idle CPU | 0.53% (0.53–0.60) | 0.60% (0.53–0.73) | 0.67% (0.53–0.80) |
| Traffic CPU | 1.54% (1.54–1.71) | 1.71% (1.46–1.83) | 1.71% (1.62–2.33) |

Some compiler replays ran on the same host during these and the application tests. CPU uses 10 ms process ticks. This light workload shows a memory reduction. The CPU ranges overlap. Use the separate batch tests below to assess sustained API work.

## CPU tradeoff by role

All values are medians of three runs on the same build inputs. Idle and peak memory are PSS of the measured process. Each CPU batch follows 20 warmups and 200 paced samples and counts 3,000 authenticated LISTs over an established TLS connection. Each median of p99 values uses the paced samples only. Independent guest groups ran concurrently. The last runs overlapped a separate storage fixture on the same host. Short windows and three observations cannot resolve small CPU changes.

| Role and metric | Previous profile | Fresh level 3 | Reused at s | Fresh size |
|---|---:|---:|---:|---:|
| Worker idle / peak MiB | 16.54 / 18.55 | 16.02 / 17.45 | 22.04 / 24.55 | 13.64 / 15.79 |
| Follower idle / peak MiB | 23.93 / 28.65 | 22.19 / 26.16 | 27.91 / 32.38 | 19.65 / 23.81 |
| Single idle / peak MiB | 26.67 / 32.27 | 24.41 / 28.86 | 31.84 / 36.09 | 23.11 / 26.88 |
| Leader idle / peak MiB | 30.22 / 35.59 | 28.39 / 33.33 | 34.53 / 38.48 | 26.00 / 30.32 |
| Follower CPU per LIST, µs | 184.41 | 166.84 | 205.98 | 187.61 |
| Single CPU per LIST, µs | 41.00 | 43.62 | 52.94 | 41.63 |
| Leader CPU per LIST, µs | 159.70 | 162.97 | 202.28 | 161.74 |
| Follower p99, ms | 3.06 | 4.87 | 4.75 | 4.20 |
| Single p99, ms | 1.29 | 1.26 | 1.27 | 1.45 |
| Leader p99, ms | 4.30 | 3.81 | 3.39 | 2.99 |
| Service errors in normal operation | 0/2,124 | 0/2,166 | 0/2,152 | 0/2,195 |
| Service errors on forced leader loss and rejoin | 6/379 | 4/329 | 4/325 | 6/382 |
| First confirmed write after leader loss, s | 5.27 | 4.79 | 5.02 | 5.48 |

All twelve forced leader failures preserved the acknowledged ConfigMap and its UID, resumed the watch from the original revision and reconnected the original leader. The HTTP errors during this process matter for clients that require uninterrupted availability.

The refreshed level 3 profile reduces idle and peak PSS in every role against the existing profile. Median idle CPU stayed below 0.25% of one core across those four roles. The follower used 9.5% less CPU per LIST, while single and leader medians rose 6.4% and 2.1%. Single and leader CPU ranges overlap across those builds. Follower tail latency was higher on the refreshed release.

At `s` the freshly trained server saved 5.11 MiB on disk versus the refreshed level 3 build. Follower CPU per LIST rose 12.5%, median leader rollout took 213 ms versus 187 ms, and failover took 0.69 s longer. Single and leader LIST CPU medians were lower. Size optimization has a workload-dependent cost. These data support keeping level 3 as the general default.

### One, five and twenty idle Pods

The [capacity runs](capacity.json.gz) used `bench/pgo-run.sh run` with topology `capacity`. Each single-node case grew from 1 to 5 to 20 sleeping Pods. The order was level 3, size, size, level 3, level 3, size. Run `python3 capacity.py` for the [calculation](capacity.py). These medians include the matching standalone monitors for memory and idle CPU. Each busy API measurement uses 1,000 LISTs for the server alone and checks the number of Pods returned each time.

| Pods | Level 3 MiB | Size MiB | Level 3 idle CPU | Size idle CPU | Level 3 µs/LIST | Size µs/LIST |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 27.16 | 24.96 | 0.048% | 0.082% | 28.08 | 36.45 |
| 5 | 28.38 | 26.25 | 0.044% | 0.046% | 57.87 | 58.60 |
| 20 | 32.89 | 30.75 | 0.205% | 0.178% | 147.93 | 146.44 |

One-Pod CPU medians differed by 29.8%, with overlapping ranges of 27.92–29.48 and 29.22–39.38 µs. At 20 Pods the difference narrowed to 1%. The 20 monitors together used about 1.60 MiB. The regular server alone reached 31.28 MiB, above the proposed 30 MiB idle ceiling at this density. The size server used 29.16 MiB. Fifteen seconds after deletion, all Pods and monitors were gone and the servers retained 29.06 and 27.02 MiB respectively. The trials establish that this workload fits. Neither a saturation limit nor long-term retention was measured.

## External storage

- **CSI.** The [Linux ARM64 run](csi.txt) used the refreshed level 3 binary in a fresh cluster with `--enable-csi`. Run [driver setup](../../../csi-integration-e2e.sh) with `KUBECONFIG --setup-only --snapshots` and then the [snapshot drill](../../../csi-snapshot-restore-e2e.sh) with the same kubeconfig. The only consumer-image substitution was the cached BusyBox digest from the fixture patch. The hostpath driver, sidecars and controller were real. An 8 KiB random payload matched after deleting the original claim and restoring a new volume. A pending claim prevented premature deletion. Controller restart and Retain and Delete policy checks passed. The [process samples](csi.jsonl) were taken by [executable identity](csi-sample.py) from the fixture directory. Combined PSS was 21.81 MiB before setup, 27.46 MiB with five driver monitors, 32.52 MiB during the drill and 32.93 MiB with the driver still running after cleanup. Only four observations were taken. Server CPU including image pulls was 2.65 seconds over 193.46 seconds. The test covers one host and one driver.
- **Encrypted etcd.** The [encrypted fixture](../../../etcd-encryption-e2e.sh) ran separately on macOS ARM64 with a development binary and etcd 3.6.5. The [record](etcd.txt) includes expected negative cases, restore with new revisions, four 200-write watch phases, 79 imported objects, three interrupted-rewrite and fencing tests, key rotation and writer failover. This is functional evidence only. It is excluded from Linux PGO measurements.

## Functional groups

Each cell below comes from a single live trial. The [qualification notes](../../../../docs/spec16-qualification.md) explain how to run the fixtures and which guarantees remain open.

| litek8s measurement | Previous profile | Fresh level 3 | Fresh size |
|---|---:|---:|---:|
| Two Pods and monitors before observation, MiB | 24.98 | 24.43 | 21.14 |
| While observing, MiB | 29.12 | 28.82 | 25.93 |
| After verdict, MiB | 29.16 | 28.89 | 26.05 |
| CPU during observation, seconds | 0.02 | 0.02 | 0.02 |
| Gateway Job with its monitor, maximum observed MiB | 33.96 | 32.74 | — |
| Server before Kubernetes auth, MiB | 19.04 | 17.57 | — |
| Server after auth, rotation and revocation, MiB | 26.29 | 23.97 | — |
| Worker after enrollment, maximum observed MiB | 16.34 | 16.09 | — |
| Individual cluster server across moves, maximum observed MiB | 26.88 | 26.19 | — |
| WAL recovery CPU, seconds | 0.181 | 0.174 | 0.175 |
| Three-voter recovery CPU, seconds | 0.419 | 0.408 | 0.453 |

- **Rollout and fleet preview.** Each of the four builds detected the failing revision at the 30-second default and confirmed the healthy revision with a 45-second override. Both took two observations. The leader accepted 100 current previews and refused 100 stale ones. The reused size build measured 28.29, 28.51 and 28.56 MiB. Post-verdict memory remained above the pre-observation value in the matched builds. The short follow-up cannot separate retained pages from a leak.
- **External services.** Only litek8s and its own monitors count. The gateway case observed 0.05 CPU seconds through its last samples with both server profiles. The auth interval used 0.02 CPU seconds in each case. The two cluster servers together used 0.06 CPU seconds during each worker move sequence. The fixture starts and stops the worker between memberships. These are separate observations. Do not sum unrelated phases or count the gateway, registry, OpenBao, application, OS or test manager.
- **Recovery.** The [previous client and server](previous.sha256) used debug builds from `c6e4b89d06515fb1d97d0f2a10d95854c2fca552`. The [control](upgrade-base.txt), [fresh release](upgrade-head.txt) and [size](upgrade-size.txt) passed WAL upgrade, rollback, mixed-version reads, voter replacement with writes and catch-up, and independent restore drills. Each recovered all seven acknowledged writes under each storage mode. On a separate local-volume test, switching from the control to the refreshed binary retained the live container and monitor. A new Pod on the restored claim served the checked payload 0.45 seconds after restore started. Both binaries in this volume test are from the current source.
- **OS maintenance.** A [disposable standalone guest](standalone.json) booted the new Ubuntu kernel. There was no litek8s process on this host.

## Reproduction

Use the [PGO guide](../../../PGO.md), a native Linux ARM64 guest on Apple silicon with HVF, and the [pinned image](../../../../dev/release/rust-musl-image) mounted with the checkout at `/work`. The target was `aarch64-unknown-linux-musl`. Use `LITEK8S_RELEASE=1`, `CARGO_PROFILE_RELEASE_STRIP=symbols` and `CARGO_TARGET_DIR=/work/target/musl`. The [fixture patch](fixture.patch) records preloaded kubectl, crun packages, BusyBox digest and separate LAN groups. The Ubuntu 24.04 ARM64 image SHA-256 was `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e`.

1. Train each level separately with `bench/pgo-build.sh train` and `bench/pgo-run.sh`. Instrumented guests used two vCPUs and 1,536 MiB solely for collecting counters. Check [training results](training.json.gz) including admission mutation, resize, HPA on Pod memory and eight independent monitor profiles. Merge with `bench/pgo-build.sh merge` using worker, follower, single and leader priorities 4, 3, 2 and 1. Keep the monitor unprofiled for measurements.
2. Set `CARGO_PROFILE_RELEASE_OPT_LEVEL=s` for both size phases only. Build the release with `dev/cargo build --release --locked --bin litek8s`, selecting each merged profile explicitly. For the deliberate mismatch, supply the fresh level 3 profile to the size build. Record the ordered linker and executable identities.
3. Rerun with [the diagnostic wrapper](observe.py) as `RUSTC_WRAPPER`, writing to `/results` after touching `src/lib.rs` and `src/main.rs` in the isolated build tree. For the size builds replace the two symbol prefixes `CshmfdrxFz1jn_` and `CsgwjEpf8UW1B_` with `Cs4kK0bwzrJ71_` and `Csd9kH3L6mN3v_`. Compare both output files byte for byte. Keep the original builds for measurements.
4. Measure on one-vCPU, 512 MiB guests with 8 GiB OS and 8 GiB data disks. For each role, use a separate prewarmed group. Run `base head reuse size size reuse head base reuse base size head`. Each pair receives three runs per build in ABBAAB order. Use `PGO_LIST_BATCH=3000`. The server cgroup contains only the measured process at both boundaries. For the follower this excludes CPU consumed by the leader. Application and six-node fixtures used the [local comparison patch](../../2026-12-26-spec16/harness.patch) and [six-node patch](six.patch) respectively, with independently checked hashes. Neither experimental size build is a release receipt.
5. Recompute the tables with `python3 summarize.py | cmp - summary.json` in this directory. Inspect CPU ranges, failure counts, anonymous and file-backed PSS in the detailed paired reports and the raw samples. The six-node order was `base head size size head base head base size`.
