# Three dedicated Raft servers and two worker-only nodes

Three runs per build using the same native ARM64 host, guest image, five-node fixture and Pod workload. The public artifact was measured in later batches. The six PGO trials were reused from the completed two-build comparison. Each guest had two vCPUs and 2 GiB of memory. Three servers ran with `--no-node`. The two workers ran `litek8s agent` with crun and hosted all workload Pods. Each run verified the same elected leader and voter set and started with fresh cluster state.

The public v0.2.26 binary is the checksum-verified, stripped, statically linked musl release artifact for ARM64. The two local binaries use GNU linking and PGO on ARM64 Linux. The pre-Spec 12 binary comes from the archived Dec 1 role-weighted PGO benchmark. The Spec 12 binary uses the refreshed profile at `5e3332f`. The public comparison includes linking and build differences.

The idle samples were taken after all servers and workers were ready, after eight seconds of settling and a 15-second CPU window. Peak is sampled every 0.5 seconds through workload completion and cleanup. Follower and worker readings pool both nodes over all three trials. The workload deploys two BusyBox HTTP Pods, rolls the Deployment, scales to three, and verifies replacement after Pod deletion. Kubernetes Pod readiness verifies each step.

Each cell is median [min, max]. PSS is for litek8s itself. The service cgroup rows capture a separate measure of kernel memory charges.

## Leader

| Metric | Public v0.2.26 | Pre-Spec 12 PGO | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Idle process PSS (MiB) | 24.26 [24.25, 24.36] | 24.97 [24.94, 25.03] | 29.78 [29.49, 29.95] |
| Idle file-backed PSS (MiB) | 22.06 [22.06, 22.06] | 20.38 [20.32, 20.44] | 23.26 [23.07, 23.32] |
| Idle anonymous PSS (MiB) | 2.20 [2.19, 2.29] | 4.56 [4.52, 4.71] | 6.52 [6.42, 6.63] |
| Peak process PSS (MiB) | 31.68 [31.64, 31.77] | 32.04 [31.97, 32.32] | 37.55 [37.39, 38.21] |
| Idle service cgroup memory (MiB) | 19.39 [19.21, 19.49] | 21.84 [21.81, 22.00] | 23.83 [23.50, 23.92] |
| Peak service cgroup memory (MiB) | 25.29 [25.27, 25.38] | 28.20 [28.12, 28.54] | 30.79 [30.75, 30.90] |
| Idle service CPU (% of one core) | 0.682 [0.612, 0.691] | 0.577 [0.520, 0.597] | 0.553 [0.536, 0.625] |

## Raft follower

| Metric | Public v0.2.26 | Pre-Spec 12 PGO | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Idle process PSS (MiB) | 22.95 [22.88, 22.98] | 22.98 [22.91, 23.13] | 26.22 [26.07, 26.42] |
| Idle file-backed PSS (MiB) | 21.62 [21.56, 21.62] | 19.88 [19.76, 19.94] | 22.32 [22.19, 22.38] |
| Idle anonymous PSS (MiB) | 1.33 [1.32, 1.35] | 3.13 [3.06, 3.25] | 3.88 [3.83, 4.04] |
| Peak process PSS (MiB) | 23.81 [23.71, 23.86] | 23.78 [23.64, 23.95] | 27.28 [27.07, 27.69] |
| Idle service cgroup memory (MiB) | 18.43 [18.26, 18.52] | 20.31 [20.21, 20.37] | 21.07 [20.83, 21.16] |
| Peak service cgroup memory (MiB) | 19.26 [19.22, 19.33] | 21.05 [21.02, 21.14] | 21.91 [21.86, 22.17] |
| Idle service CPU (% of one core) | 0.305 [0.288, 0.325] | 0.295 [0.272, 0.309] | 0.293 [0.271, 0.315] |

## Worker only

| Metric | Public v0.2.26 | Pre-Spec 12 PGO | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Idle process PSS (MiB) | 17.53 [17.40, 17.54] | 14.83 [14.68, 14.83] | 17.13 [17.12, 17.25] |
| Idle file-backed PSS (MiB) | 16.94 [16.82, 16.94] | 12.60 [12.47, 12.60] | 14.73 [14.72, 14.85] |
| Idle anonymous PSS (MiB) | 0.58 [0.58, 0.59] | 2.23 [2.21, 2.23] | 2.40 [2.39, 2.41] |
| Peak process PSS (MiB) | 20.04 [19.98, 20.14] | 16.02 [14.87, 16.20] | 19.21 [18.37, 19.36] |
| Idle service cgroup memory (MiB) | 1.01 [0.94, 1.20] | 2.62 [2.59, 2.86] | 2.99 [2.80, 3.04] |
| Peak service cgroup memory (MiB) | 2.95 [2.11, 3.52] | 8.87 [6.86, 10.95] | 9.43 [7.32, 11.84] |
| Idle service CPU (% of one core) | 0.116 [0.111, 0.132] | 0.122 [0.097, 0.212] | 0.112 [0.099, 0.136] |

## Total idle footprint

Sum of the five litek8s processes per run. The median is computed from the three totals for each build.

| Build | Total idle PSS (MiB) |
| --- | ---: |
| Public v0.2.26 | 105.22 |
| Pre-Spec 12 PGO | 100.55 |
| Spec 12 PGO | 116.41 |

[Public release](https://github.com/jairoFernandez/litek8s/releases/tag/v0.2.26) · [Input binaries](input-binaries.sha256) · [Observation checksums](observations.sha256) · [Run order](order.csv) · [Trial provenance](provenance.json) · [HA resource chart](resources.svg) · [Single-node comparison](../single-node/comparison.md) · [Original PGO benchmark](../historical-pgo/historical-comparison.md)
