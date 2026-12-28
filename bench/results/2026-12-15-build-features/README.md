# Linux build features and node memory

Compiling out the TUI saved 1.91 MiB of server process memory on an empty node and 1.99 MiB with one Ready pod. Removing MCP and the Docker API together saved another 1.30 MiB and 1.44 MiB, respectively. These are median within-round differences.

Measurements cover the Kubernetes API server and its in-process crun node agent on Linux arm64. All four conditions used the same frozen checkout, Rust 1.99.0, static musl, release optimization level 3, stripped symbols and no profile-guided optimization.

Values are MiB. Brackets give the smallest and largest trial result. Idle PSS is the median of 16 observations over 15 seconds within each trial. Peak PSS is the largest of 25 observations during the 24-second workload. The table gives the median of three trials.

| Build and runtime | Executable | Empty-node PSS | One Ready pod PSS | Workload peak server PSS |
| --- | ---: | ---: | ---: | ---: |
| Default | 50.20 | 31.34 [31.30, 31.37] | 33.93 [33.91, 33.98] | 34.60 [34.54, 34.64] |
| Without TUI | 46.62 | 29.45 [28.64, 29.55] | 31.99 [31.36, 32.12] | 32.75 [32.09, 32.86] |
| Without TUI, MCP or Docker API | 42.64 | 28.15 [28.14, 28.22] | 30.57 [30.55, 30.60] | 31.21 [31.14, 31.22] |
| Without TUI, Docker socket active | 46.62 | 29.93 [29.57, 30.07] | 32.43 [32.07, 32.50] | 33.11 [32.76, 33.20] |

## Within-round differences

Negative values indicate a reduction. Each cell gives the median paired difference followed by its range. Binary sizes are deterministic for the three artifacts used here.

| Change | File size | Empty-node PSS | One Ready pod PSS | Workload peak server PSS |
| --- | ---: | ---: | ---: | ---: |
| Remove embedded TUI | -3.57 | -1.91 [-2.70, -1.75] | -1.99 [-2.57, -1.79] | -1.89 [-2.51, -1.68] |
| Additionally remove MCP and Docker API | -3.99 | -1.30 [-1.41, -0.42] | -1.44 [-1.55, -0.75] | -1.61 [-1.64, -0.88] |
| Remove all three | -7.56 | -3.16 [-3.22, -3.12] | -3.34 [-3.43, -3.33] | -3.39 [-3.50, -3.32] |
| Start Docker engine on the same no-TUI binary | +0.00 | +0.52 [+0.48, +0.93] | +0.44 [+0.38, +0.71] | +0.37 [+0.34, +0.67] |

## Empty-node memory accounting

Each value is the median of three per-trial medians. Service CPU is the median percentage of one vCPU during the empty-node idle window.

| Condition | Anonymous PSS | File-backed PSS | Service cgroup memory | Guest MemAvailable | Service CPU |
| --- | ---: | ---: | ---: | ---: | ---: |
| Default | 1.90 | 29.43 | 5.16 | 316.91 | 0.06% |
| Without TUI | 1.85 | 27.60 | 6.09 | 317.04 | 0.07% |
| Without TUI, MCP or Docker API | 1.90 | 26.25 | 3.70 | 317.62 | 0.07% |
| Without TUI, Docker socket active | 1.96 | 28.00 | 5.66 | 316.23 | 0.06% |

## Fixture and scope

- Each of three rounds used four fresh, hardware-accelerated Ubuntu 24.04 guests on an Apple M4 Max host with 16 physical cores and 128 GiB RAM. The four conditions ran concurrently in each round, with distinct VM scratch directories and ports. Each guest received one vCPU, 512 MiB RAM, an 8 GiB OS disk, a separate 8 GiB ext4 data disk, and no swap. The kernel was 6.8.0-147-generic and crun was 1.14.1-1.
- The three build comparisons used identical API-server settings. Neither the TUI nor MCP ran, and the bundled Docker engine was inactive. The fourth condition used exactly the no-TUI executable, started the engine with an explicit private Unix socket, and checked its Docker ping. No Docker workloads ran.
- The empty sample followed a Ready node and zero pods. The next sample followed a Ready pod running the pinned BusyBox HTTP server. The load phase added a deployment and issued 120 HTTP requests. The fixture checked pod readiness, image identity, restart counts and executable SHA-256. Process PSS excludes the separately measured shim and the workload processes.
- PSS, service cgroup memory and guest MemAvailable describe different scopes. Results apply to this build and workload. Three repetitions support comparing the observed effect against the measured run-to-run spread.
- An isolated copy of the repository’s kube-crun resource fixture accepted the three locally built SHA-256 values, recorded anonymous and file-backed PSS, and sampled the additional empty-node and Docker-socket conditions. These are local build comparisons. The pilot is excluded.

The accompanying measurements CSV contains all 36 per-trial phase summaries. The [raw evidence archive](samples.tar.gz) includes one-second samples, executable identities, readiness snapshots, workload results, toolchain and image hashes, and the measurement scripts. The measured snapshot includes concurrent runtime changes. Its base revision and source hashes are recorded in the archive.
