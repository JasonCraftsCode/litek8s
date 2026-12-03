# Published litek8s v0.2.26 and Spec 12 resource comparison

Three trials per build in the same Ubuntu 24.04 ARM64 guest, with 2 vCPUs, 2 GiB RAM, crun, embedded node, WAL and warm images. Cluster DNS used its default bind on all builds. Each build occupied each position in the test order once. Each trial started with fresh cluster state.

The public binary is the checksum-verified Linux aarch64 GitHub artifact for v0.2.26 (d4c8481), statically linked with musl and stripped. The Spec 12 binaries are the plain and PGO GNU builds of 5e3332fc440edd86df1f4e0ffa89d8fee2098add. The measured differences include both revision and build differences.

The measured process runs the control plane and embedded node agent. The cgroup readings describe the service's kernel memory charge. The workload deploys two BusyBox HTTP Pods, rolls out an update, scales to three, and verifies replacement and Service convergence after a Pod deletion. Idle CPU is averaged over 15 seconds before the workload. Values are medians with observed ranges.

| Metric | Public v0.2.26 | Spec 12 plain | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Idle process PSS (MiB) | 27.86 [27.85, 27.90] | 37.99 [37.97, 38.31] | 25.96 [25.46, 26.15] |
| Idle file-backed PSS (MiB) | 22.25 [22.25, 22.25] | 28.80 [28.74, 28.82] | 16.37 [16.30, 16.68] |
| Idle anonymous PSS (MiB) | 5.61 [5.59, 5.65] | 9.18 [9.17, 9.57] | 9.47 [9.16, 9.59] |
| Sampled peak process PSS (MiB) | 29.36 [29.33, 29.38] | 41.32 [41.29, 41.97] | 29.78 [29.39, 30.03] |
| Idle service cgroup memory (MiB) | 6.14 [6.13, 6.18] | 9.78 [9.77, 10.18] | 10.07 [9.76, 10.19] |
| Peak service cgroup memory (MiB) | 12.20 [11.98, 12.21] | 26.91 [26.87, 28.07] | 26.31 [25.97, 26.69] |
| Idle service CPU (% of one core) | 0.150 [0.112, 0.166] | 0.109 [0.100, 0.123] | 0.101 [0.101, 0.130] |
| Startup to API Ready (ms) | 53.4 [48.8, 248.8] | 247.5 [244.6, 249.6] | 248.6 [245.8, 248.7] |
| Startup to Node Ready (ms) | 82.0 [77.1, 283.6] | 281.0 [275.4, 281.2] | 279.4 [277.5, 280.0] |
| Pod LIST p99 (ms) | 1.812 [1.252, 1.859] | 1.254 [1.215, 1.818] | 1.690 [1.601, 1.694] |
| Deploy (ms) | 95.3 [90.9, 114.8] | 93.1 [85.5, 95.3] | 114.9 [93.9, 123.7] |
| Rollout (ms) | 97.8 [92.0, 117.1] | 115.1 [109.2, 126.5] | 168.9 [124.4, 172.0] |
| Scale and verify Service traffic (s) | 0.697 [0.684, 0.717] | 0.708 [0.698, 0.708] | 0.718 [0.696, 1.320] |
| Pod delete and Service recovery (s) | 1.180 [1.180, 1.203] | 2.185 [2.177, 2.227] | 2.194 [2.194, 2.210] |

| Build | Service request errors | Executable size |
| --- | ---: | ---: |
| Public v0.2.26 | 2/209 | 36.45 MiB |
| Spec 12 plain | 3/237 | 62.37 MiB |
| Spec 12 PGO | 1/243 | 59.25 MiB |

[Run order](order.csv) · [Guest versions](guest.txt) · [Binary checksums](binaries.sha256) · [Raw observation checksums](observations.sha256) · [Resource chart](resources.svg)
