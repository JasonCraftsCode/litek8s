# Linux build features and node memory with PGO

Compiling out the TUI changed server process memory by -0.50 MiB on an empty node and -0.70 MiB with one Ready pod. Additionally removing MCP and the Docker API changed it by +0.57 MiB and +0.28 MiB, respectively. These are median within-round differences.

Measurements cover the Kubernetes API server and its in-process crun node agent on Linux arm64. All four conditions used the same frozen checkout, Rust 1.99.0, static musl, release optimization level 3, stripped symbols and LLVM instrumentation PGO.

Values are MiB. Brackets give the smallest and largest trial result. Idle PSS is the median of 16 observations over 15 seconds within each trial. Peak PSS is the largest of 25 observations during the 24-second workload. The table gives the median of three trials.

| Build and runtime | Executable | Empty-node PSS | One Ready pod PSS | Workload peak server PSS |
| --- | ---: | ---: | ---: | ---: |
| Default | 44.73 | 16.97 [16.79, 17.03] | 18.81 [18.67, 18.87] | 19.32 [19.15, 19.34] |
| Without TUI | 41.40 | 16.47 [14.57, 16.60] | 18.11 [16.48, 18.23] | 18.85 [17.30, 19.00] |
| Without TUI, MCP or Docker API | 38.26 | 17.05 [17.04, 17.24] | 18.50 [18.39, 18.71] | 19.12 [18.94, 19.30] |
| Without TUI, Docker socket active | 41.40 | 20.23 [20.12, 20.26] | 21.66 [21.58, 21.67] | 22.24 [22.12, 22.28] |

The default build’s empty-node file-backed PSS fell from 29.43 MiB without PGO to 15.04 MiB with PGO. Anonymous PSS was 1.90 and 1.93 MiB, respectively. Median guest MemAvailable moved from 316.91 to 317.52 MiB. One no-TUI trial ran about 1.6 MiB below the other two with a Ready pod. All three passed the same checks and are included.

## Within-round differences

Negative values indicate a reduction. Each cell gives the median paired difference followed by its range. Binary sizes are deterministic for the three artifacts used here.

| Change | File size | Empty-node PSS | One Ready pod PSS | Workload peak server PSS |
| --- | ---: | ---: | ---: | ---: |
| Remove embedded TUI | -3.34 | -0.50 [-2.46, -0.19] | -0.70 [-2.39, -0.44] | -0.47 [-2.05, -0.16] |
| Additionally remove MCP and Docker API | -3.13 | +0.57 [+0.46, +2.67] | +0.28 [+0.27, +2.23] | +0.13 [+0.09, +2.00] |
| Remove all three | -6.47 | +0.21 [+0.07, +0.27] | -0.17 [-0.42, -0.16] | -0.05 [-0.38, -0.03] |
| Start Docker engine on the same no-TUI binary | +0.00 | +3.79 [+3.53, +5.66] | +3.56 [+3.35, +5.18] | +3.43 [+3.13, +4.94] |

## Empty-node memory accounting

Each value is the median of three per-trial medians. Service CPU is the median percentage of one vCPU during the empty-node idle window.

| Condition | Anonymous PSS | File-backed PSS | Service cgroup memory | Guest MemAvailable | Service CPU |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default | 1.93 | 15.04 | 6.41 | 317.52 | 0.05% |
| Without TUI | 1.88 | 14.59 | 3.76 | 316.80 | 0.07% |
| Without TUI, MCP or Docker API | 1.92 | 15.13 | 4.23 | 316.72 | 0.05% |
| Without TUI, Docker socket active | 2.00 | 18.25 | 6.39 | 317.47 | 0.06% |

## Fixture and scope

- One instrumented build per feature combination exercised the same single-node workload. The three main server process profiles were merged with equal input weights. All optimized builds used that same merged profile. LLVM emitted positive block counts for a named litek8s function in each build. The build-specific symbols, accepted counts, instrumented and optimized executable hashes, merged profile hash, and three input profiles are archived. LLVM reported some control-flow mismatches and discarded the corresponding counters. The archive includes those diagnostics. This profile targets the benchmark workload and differs from the multi-role release profile.
- Each of three rounds used four fresh, hardware-accelerated Ubuntu 24.04 guests on an Apple M4 Max host with 16 physical cores and 128 GiB RAM. The four conditions ran concurrently in each round, with distinct VM scratch directories and ports. Each guest received one vCPU, 512 MiB RAM, an 8 GiB OS disk, a separate 8 GiB ext4 data disk, and no swap. The kernel was 6.8.0-147-generic and crun was 1.14.1-1.
- The three build comparisons used identical API-server settings. Neither the TUI nor MCP ran, and the bundled Docker engine was inactive. The fourth condition used exactly the no-TUI executable, started the engine with an explicit private Unix socket, and checked its Docker ping. No Docker workloads ran.
- The empty sample followed a Ready node and zero pods. The next sample followed a Ready pod running the pinned BusyBox HTTP server. The load phase added a deployment and issued 120 HTTP requests. The fixture checked pod readiness, image identity, restart counts and executable SHA-256. Process PSS excludes the separately measured shim and the workload processes.
- PSS, service cgroup memory and guest MemAvailable describe different scopes. Results apply to this build and workload. Three repetitions support comparing the observed effect against the measured run-to-run spread.
- An isolated copy of the repository’s kube-crun resource fixture accepted the three locally built SHA-256 values, recorded anonymous and file-backed PSS, and sampled the additional empty-node and Docker-socket conditions. These are local build comparisons. Training observations are excluded.

The accompanying measurements CSV contains all 36 per-trial phase summaries. The [raw evidence archive](samples.tar.gz) includes one-second samples, executable identities, readiness snapshots, workload results, toolchain and image hashes, and the measurement scripts. The measured snapshot includes concurrent runtime changes. Its base revision and source hashes are recorded in the archive.

## Compared with the earlier build without PGO

Each change is the difference between medians from two separate series of three trials. Both used the same frozen source and resource fixture. Values are MiB.

| Build | Empty-node PSS, no PGO → PGO | One Ready pod PSS, no PGO → PGO | Workload peak PSS, no PGO → PGO |
|---|---:|---:|---:|
| Default | 31.34 → 16.97 (-14.36) | 33.93 → 18.81 (-15.12) | 34.60 → 19.32 (-15.29) |
| Without TUI | 29.45 → 16.47 (-12.98) | 31.99 → 18.11 (-13.88) | 32.75 → 18.85 (-13.90) |
| Without TUI, MCP or Docker API | 28.15 → 17.05 (-11.09) | 30.57 → 18.50 (-12.07) | 31.21 → 19.12 (-12.09) |
| Without TUI, Docker socket active | 29.93 → 20.23 (-9.70) | 32.43 → 21.66 (-10.76) | 33.11 → 22.24 (-10.88) |

[Earlier measurements without PGO](../2026-12-15-build-features/README.md)
