# Kubernetes integrations performance

The initial measurements compare spec 11 working-tree release builds from November 30, 2026 with baseline `392bf1c` (litek8s 0.2.26). Each pair used the same platform and compiler. The measurements identify the binaries below. The Linux snapshot preceded subsequent kube-router qualification changes.

## Default Linux node

Ubuntu 24.04.5 arm64, kernel 6.8.0-147-generic, on QEMU 11.1.1 with HVF, four vCPUs and 4 GiB of guest RAM. Both binaries were built with Rust 1.90.0 and `cargo build --release --locked` in the guest for `aarch64-unknown-linux-gnu`. WAL, automatic runtime selection with crun 1.14.1, built-in networking, the local node and default observability were active. The idle cluster had an empty workload set.

| Measurement | Baseline | Spec 11 snapshot |
| --- | ---: | ---: |
| Release-profile binary, bytes | 52,793,624 | 56,048,672 |
| API readiness, median ms | 65.7 | 53.2 |
| Idle CPU, % of one core | 0.04372 | 0.03819 |
| List 100 ConfigMaps, p50 ms | 0.170 | 0.169 |
| List 100 ConfigMaps, p99 ms | 0.229 | 0.236 |
| Create ConfigMap to watch event, p50 ms | 0.109 | 0.131 |
| Create ConfigMap to watch event, p99 ms | 0.152 | 0.270 |
| Node readiness, median ms | 68.0 | 55.0 |
| Idle summed PSS, MiB | 24.31 | 27.51 |
| Idle service cgroup memory, MiB | 6.09 | 4.47 |

The binary grew by 6.17%. Current end-of-window PSS was 27.51 MiB, below the 65 MiB idle-memory target. Both builds exceeded the 0.01% idle target for one CPU core in this full-node scope. Current Linux create-to-watch p99 increased by 0.118 ms in this sample.

The API server and local agent ran in one systemd service, including any short-lived helper process in that service's cgroup. PSS is summed across the service's processes. The cgroup memory column is the kernel's `memory.current` charge and reflects page-cache ownership, so the readings can be smaller than PSS when mapped pages were charged elsewhere.

## Default macOS control plane

Apple M4 Max, arm64 macOS 27.2.1, Rust 1.99.0. WAL and observability were enabled. The standalone API server used `--no-node --no-cluster-dns --in-cluster-port 0`. Process RSS, physical footprint and user + system CPU came from `proc_pid_rusage`.

| Measurement | Baseline | Spec 11 snapshot |
| --- | ---: | ---: |
| Release-profile binary, bytes | 49,255,344 | 52,406,816 |
| API readiness, median ms | 22.3 | 13.8 |
| Idle CPU, % of one core | 0.00016 | 0.00014 |
| List 100 ConfigMaps, p50 ms | 0.263 | 0.247 |
| List 100 ConfigMaps, p99 ms | 0.343 | 0.317 |
| Create ConfigMap to watch event, p50 ms | 0.121 | 0.119 |
| Create ConfigMap to watch event, p99 ms | 0.156 | 0.145 |
| Idle RSS, MiB | 19.58 | 20.41 |
| Idle physical footprint, MiB | 5.61 | 5.80 |

The binary grew by 6.40%. Both Mach-O binaries linked the same nine system libraries and frameworks. The release build includes HTTP/2 and protobuf transport code for the new integrations. The default process scope was the API server and, on Linux, the embedded node agent and its built-in runtime path.

A later macOS release build that includes kube-router support measured 52,602,688 bytes, 6.80% above baseline.

## Sampling method

Startup is the median of three starts with fresh data directories. Timing starts before process launch on macOS or the `systemd-run` invocation on Linux and ends when `/readyz` succeeds. The Linux Node column measures the first authenticated response reporting `Ready=True`. The operating-system caches warmed across the three launches. Baseline ran before current.

A separate fresh instance settled for 20 seconds before each idle window. CPU is the change in CPU time divided by the measured 60-second elapsed window, as a percentage of one core. The tables show memory at the end of the window. The Linux scope uses the service's `cpu.stat`, and the macOS scope uses the server process's user and system counters.

After the idle window, one HTTPS client using the generated kubeconfig seeded 100 ConfigMaps and made 320 sequential selector-filtered lists. One watch and one writer connection measured 220 sequential ConfigMap creates through receipt of the matching `ADDED` event. Each measurement discarded its first 20 warm-up operations. List readings include the complete response body. Watch readings include the write response and event delivery. These measurements use loopback keep-alive connections and a single paired trial per platform.

## Opt-in Linux footprint

Ubuntu 24.04.5 arm64, Linux 6.8.0-147-generic, QEMU 11.1.1 with HVF, two vCPUs and 2 GiB of guest RAM. The same current Linux binary ran with built-in HPA and rollout policy enabled, etcd 3.6.5 with a dedicated prefix and mTLS, containerd 2.1.6 and runc 1.3.4. Runtime-owned CNI used bridge, host-local and portmap from CNI plugins 1.8.0 with policy provider `none`. CSI used the hostpath driver v1.15.0, node-driver-registrar v2.13.0, external-provisioner v5.2.0 and external-attacher v4.8.0. The driver Pod and CSINode registration were Ready.

The services settled for 20 seconds after driver registration, then ran for 120 seconds with only the driver Pod. The measured cgroups were the litek8s, etcd and containerd systemd services plus the CRI Pod slice. CNI plugins are short-lived executables. The containerd memory charge includes cache populated by pulling and unpacking the fixture images.

| Scope | End PSS, MiB | End cgroup memory, MiB | CPU, % of one core |
| --- | ---: | ---: | ---: |
| litek8s server and agent | 37.490 | 11.141 | 0.089 |
| etcd | 34.457 | 13.312 | 0.290 |
| containerd and shim | 69.639 | 377.531 | 0.128 |
| CSI driver Pod and sandbox | 120.918 | 28.480 | 0.072 |
| **Total** | **262.504** | **430.465** | **0.579** |

A separate workload on the opt-in guest used kubectl v1.33.13 and the same integrations. A BusyBox Deployment bound a dynamically provisioned 64 MiB CSI claim. CPU load scaled it from one replica to two. The rollout policy recorded healthy revision 2 after an image update from BusyBox 1.36.1 to 1.37.0. The replacement Pods could read a file written by the first revision. Removing the CPU load returned the Deployment to one replica and produced the second `SuccessfulRescale` event.

## Compatibility

`compat/run.sh --tiers L0,L1` passed all 57 cases against the isolated macOS control plane with upstream kubectl v1.33.13. L0 passed 7/7 and L1 passed 50/50 on both macOS spec 11 builds.

| Repository check | Result |
| --- | --- |
| `cargo nextest run`, cargo-nextest 0.9.140 | 813 passed, 6 skipped |
| `cargo fmt --check` | Both checkouts report formatting differences in existing files. Every wholly new Rust file passes rustfmt |
| `cargo clippy --all-targets -- -D warnings`, Clippy 0.1.99 | Both checkouts fail. Baseline reported 272 library and 290 library-test diagnostics. Current reported 271 and 289, with no added diagnostics when matched by path and message |
| `git diff --check` and ShellCheck 0.11.0 | Passed |

## Kubernetes v1.33.13 conformance

The official v1.33.13 Linux arm64 conformance run uses a default crun cluster with two Ready nodes. The initial single-node attempt hit the upstream requirement for at least two nodes.

A first two-node attempt used a LAN-only DNS bind and failed the ClusterIP-to-ExternalName and NodePort cases during DNS resolution. The test Pods used `10.42.0.1` as their resolver, while the fixture had bound the DNS server to its LAN address. With the default DNS bind restored, the server listened on the Pod gateway and both targeted official cases passed.

The corrected run passed 417 of 419 conformance cases in 33 minutes 2 seconds. It used four parallel workers followed by the serial phase, within a 45-minute outer deadline.

| Phase | Passed | Failed | Conformance cases skipped |
| --- | ---: | ---: | ---: |
| Parallel | 388 | 2 | 0 |
| Serial | 29 | 0 | 0 |
| **Total** | **417** | **2** | **0** |

A separate paired check reproduced the ExternalName failure on baseline `392bf1c` with the same LAN-only DNS bind. The official ExternalName case passed on baseline and the later spec 11 build when both used the default bind.

The corrected full run's worker lost its test LAN connection between 19:39:03 and 19:40:50 UTC when a shared VM cleanup stopped the LAN switch. Both nodes returned to Ready after restoring the switch. The suite continued without a reported case failure in that window. At 19:50:44 UTC the v1.17 Sample API Server Aggregator case timed out waiting for the `wardle` APIService. At 19:51:40 UTC the HTTP preStop lifecycle case timed out waiting for the HTTP handler to log the callback.

The focused Aggregator case reproduced the timeout on baseline `392bf1c` after 93 seconds. Both containers were Ready and backend discovery returned HTTP 403. The focused HTTP preStop case passed on baseline and the later spec 11 build, each in six seconds.

## Artifact SHA-256

| Platform and revision | SHA-256 |
| --- | --- |
| macOS baseline | `3ba3dca9b3bc37fe15cd78090c2ff9715c6813332fd1ca76d332f7f308073de6` |
| macOS spec 11 snapshot | `42aea926e669c06bfdb41f242a02440f7860294dbaf9af3b1b38fd02376052a8` |
| macOS later spec 11 release | `8c37f11782d36c5e78d34ef603fd1049fa544f8f890e81b9081b078b5419a07b` |
| Linux baseline | `69ca6c4dbb73190077309cbcb18b942b281e1a42793560292d3940d2a67e9d22` |
| Linux spec 11 snapshot | `b59dbd528425c484daec25eaeb7e66b2df56279365bc587f235fbfeabd7cfaa0` |
| Linux post-review release snapshot | `7842654710a50c1977ff6addacdb21a261b82a139ba3f4a9d560804ec9ce43ed` |

## Post-review Linux measurements

The December 1 UTC rerun used Rust 1.90.0 release-profile builds on the same
Ubuntu 24.04.5 arm64 QEMU guests. The workload and sampling procedures match
the scopes above. The post-review release snapshot includes the reviewed
runtime, storage, and controller fixes. Later formatting and removal of a
redundant Rust struct initializer do not change those paths.

### Default WAL and crun

The baseline and reviewed binaries ran sequentially on the same four-vCPU,
4 GiB guest, with fresh data directories and no workloads. Each idle
sample ran for 60 seconds after a 20-second settle. The memory sampler
skipped processes that exited between reading the cgroup PID list and
opening their memory counters.

| Measurement | Baseline `392bf1c` | Post-review Spec 11 |
| --- | ---: | ---: |
| Release-profile binary, bytes | 52,793,624 | 56,248,336 |
| API readiness, median ms | 56.45 | 56.77 |
| Node readiness, median ms | 58.23 | 58.70 |
| Idle PSS, MiB | 25.04 | 27.93 |
| Idle service cgroup memory, MiB | 3.73 | 4.64 |
| Idle CPU, % of one core | 0.07167 | 0.07362 |
| List 100 ConfigMaps, p50 ms | 0.179 | 0.178 |
| List 100 ConfigMaps, p99 ms | 0.228 | 0.258 |
| Create ConfigMap to watch event, p50 ms | 0.108 | 0.109 |
| Create ConfigMap to watch event, p99 ms | 0.138 | 0.148 |

The binary grew by 6.54%, and default idle PSS rose by 2.88 MiB. The
reviewed build met the 65 MiB idle-memory target. Both binaries exceeded
the 0.01% idle-CPU target. The latency and CPU readings describe this
paired trial.

### Opt-in stack

The two-vCPU guest ran etcd 3.6.5, containerd 2.1.6 with runc 1.3.4 and CNI
plugins 1.8.0, and the same CSI hostpath driver and sidecars as the earlier
run. HPA and rollout policy were enabled. The API server and local agent
adopted the existing driver Pod after restart. The driver was the sole
workload during the 120-second idle window, which followed a 20-second
settle. The cgroup memory column includes cache charges from the test guest.

| Scope | End PSS, MiB | End cgroup memory, MiB | CPU, % of one core |
| --- | ---: | ---: | ---: |
| litek8s server and agent | 31.81 | 6.02 | 0.155 |
| etcd | 36.92 | 40.11 | 0.462 |
| containerd and shim | 66.23 | 76.14 | 0.269 |
| CSI driver Pod and sandbox | 122.44 | 146.07 | 0.123 |
| **Total** | **257.41** | **268.34** | **1.009** |

### Post-review verification

Nextest passed 819 tests and skipped six. Both WAL and real etcd passed
all 57 L0/L1 cases with kubectl v1.33.13. The built-in crun profile passed
all 28 L2/L3 cases and mounted a legacy moved volume with a pre-bound
claim. The etcd fixture exercised
revision-pinned pagination across namespaces, deletion during a backend
space alarm, and recovery when the original watch connection stayed open
and stopped delivering updates. The real CSI reference driver passed
exclusive claim handoff while the first Pod's completed object remained.
The CRI fixture confirmed a cached image could start with pull policy
`Never`, an absent image reported `ErrImageNeverPull`, and the requested
primary group and removed container's archived output were observable.

The review used the pinned Go implementation to adjudicate two HPA claims.
Kubernetes counts recent changes in both directions when computing a policy's
starting replica count. A partial metric failure blocks a proposed
downscale. litek8s preserves both calculations and emits a Warning for
partial failures while reporting valid metrics. [Kubernetes v1.33.13 HPA controller](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/horizontal.go)

Strict Clippy continued to report the same legacy diagnostics profile as
the pre-review Spec 11 tree, with 271 library and 289 library-test
diagnostics and no added diagnostics by path and message against
`392bf1c`. Repository-wide formatting still reports differences in
existing files. The upstream conformance score above describes the
earlier release snapshot.

## Spec 12 footprint and public release

Measured December 3, 2026 on Ubuntu 24.04.5 ARM64 guests with two vCPUs and 2 GiB of RAM each. The
public binary is the checksum-verified v0.2.26 Linux aarch64 artifact from the tag at
`d4c8481`. The public build uses static musl linking and is stripped. Spec 12 plain and PGO
use GNU linking at `5e3332fc440edd86df1f4e0ffa89d8fee2098add`. The archived
pre-Spec 12 PGO binary also uses GNU linking. Differences from the public artifact include
linking and build differences. [Public release](https://github.com/jairoFernandez/litek8s/releases/tag/v0.2.26)

### Single node with WAL and crun

Three runs per binary in one guest with the embedded node, default DNS bind, fresh cluster
state, and a warm image cache. The workload deploys, rolls out, scales, and replaces
BusyBox HTTP Pods. Peak memory is sampled during this workload. PSS is the litek8s process’s
proportional share of resident memory. Service cgroup memory measures a separate kernel charge.

| Median | Public v0.2.26 | Spec 12 plain | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Idle process PSS (MiB) | 27.86 | 37.99 | 25.96 |
| Idle file-backed PSS (MiB) | 22.25 | 28.80 | 16.37 |
| Idle anonymous PSS (MiB) | 5.61 | 9.18 | 9.47 |
| Sampled peak process PSS (MiB) | 29.36 | 41.32 | 29.78 |
| Idle service cgroup memory (MiB) | 6.14 | 9.78 | 10.07 |
| Peak service cgroup memory (MiB) | 12.20 | 26.91 | 26.31 |
| Idle service CPU (% of one core) | 0.150 | 0.109 | 0.101 |
| Pod LIST p99 (ms) | 1.812 | 1.254 | 1.690 |
| Pod delete and Service recovery (s) | 1.180 | 2.185 | 2.194 |

[Full single-node results](../bench/results/2026-12-03-spec12-arm64/single-node/comparison.md) · [Binary checksums](../bench/results/2026-12-03-spec12-arm64/single-node/binaries.sha256) · [Raw trial checksums](../bench/results/2026-12-03-spec12-arm64/single-node/observations.sha256)

The separate matched source comparison rebuilt the fixed pre-Spec 12 baseline `9957e58` and
the integrated plain release with the same GNU toolchain and flags. Idle PSS rose from 32.57
to 38.17 MiB. Filtered LIST throughput rose from 6,586 to 10,062 requests/s, while GET
throughput fell from 291,884 to 242,606 requests/s.

### Three dedicated Raft servers and two worker-only nodes

Three runs per build used the same host, pinned guest image, fixture, and Pod lifecycle. The
public release ran in later batches. The two PGO builds reuse the six completed trials. Voters
used `--no-node` and the workers hosted all Pods. Readiness verifies deploy, rollout, scale,
and replacement. Idle CPU is measured over 15 seconds. Follower and worker medians pool both
nodes across the three runs.

| Role and metric | Public v0.2.26 | Pre-Spec 12 PGO | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Raft leader, idle process PSS (MiB) | 24.26 | 24.97 | 29.78 |
| Raft leader, peak process PSS (MiB) | 31.68 | 32.04 | 37.55 |
| Raft leader, idle service CPU (% of one core) | 0.682 | 0.577 | 0.553 |
| Follower, idle process PSS (MiB) | 22.95 | 22.98 | 26.22 |
| Follower, peak process PSS (MiB) | 23.81 | 23.78 | 27.28 |
| Follower, idle service CPU (% of one core) | 0.305 | 0.295 | 0.293 |
| Worker-only agent, idle process PSS (MiB) | 17.53 | 14.83 | 17.13 |
| Worker-only agent, peak process PSS (MiB) | 20.04 | 16.02 | 19.21 |
| Worker-only agent, idle service CPU (% of one core) | 0.116 | 0.122 | 0.112 |
| All five litek8s processes, idle PSS (MiB) | 105.22 | 100.55 | 116.41 |

[Full five-node results](../bench/results/2026-12-03-spec12-arm64/dedicated-ha/comparison.md) · [Trial provenance](../bench/results/2026-12-03-spec12-arm64/dedicated-ha/provenance.json) · [Binary checksums](../bench/results/2026-12-03-spec12-arm64/dedicated-ha/input-binaries.sha256) · [Raw trial checksums](../bench/results/2026-12-03-spec12-arm64/dedicated-ha/observations.sha256)

### Historical PGO measurements

The December 1 and December 3 experiments used native ARM64 Linux and real workloads. The
historical Raft topology included embedded agents on its voters. Each row gives the median
PGO process memory from three trials.

| Experiment | Role | Idle PSS (MiB) | Peak PSS (MiB) |
| --- | --- | ---: | ---: |
| First PGO run | Single node | 23.28 | 25.26 |
| First PGO run | Raft leader | 28.67 | 31.57 |
| First role-weighted PGO run | Worker | 13.73 | 14.61 |
| First role-weighted PGO run | Single node | 22.32 | 25.29 |
| First role-weighted PGO run | Raft leader | 28.22 | 31.58 |
| Spec 12 PGO refresh | Worker | 16.26 | 18.17 |
| Spec 12 PGO refresh | Single node | 25.66 | 29.67 |
| Spec 12 PGO refresh | Raft leader | 33.03 | 37.20 |

[Historical comparisons and executable sizes](../bench/results/2026-12-03-spec12-arm64/historical-pgo/historical-comparison.md) · [Raw trial checksums](../bench/results/2026-12-03-spec12-arm64/historical-pgo/SHA256SUMS)

The single-node and HA memory chart pairs idle and sampled peak PSS on a shared MiB
axis for each build and role. Each phase still shows the minimum, arithmetic mean,
median, and maximum across the retained observations. The first PGO measurements
are recorded in the historical table and statistics CSV. [Chart](../bench/results/2026-12-03-spec12-arm64/memory-by-topology.html) · [Vector chart](../bench/results/2026-12-03-spec12-arm64/memory-by-topology.svg) · [Statistics CSV](../bench/results/2026-12-03-spec12-arm64/memory-by-topology.csv)

### crun shim PGO experiment

The same Spec 12 revision and Rust 1.90.0 GNU ARM64 toolchain produced both binaries.
The experimental binary adds eight shim profiles to the existing worker, single-node,
and leader profiles. The three core weights are identical in the two builds. LLVM
counters confirm that the detached shim ran its log pumping and exit handling paths
during training. [Benchmark procedure](../bench/PGO.md#separate-build-comparisons)

Each binary ran three trials in the same 2-vCPU, 2-GiB Ubuntu guest, with a warm BusyBox
image cache. The fixture sampled the detached shims after checking stdout and stderr,
first with one running Pod and then with eight. The reported PSS covers the shim
processes. Each trial also verified that the shims exited after deleting their Pods.

| Median across three runs | Core PGO | Core + shim PGO | Change |
| --- | ---: | ---: | ---: |
| One shim PSS (KiB) | 2,953 | 2,349 | −604 (−20.5%) |
| One shim file-backed PSS (KiB) | 1,336 | 729 | −607 |
| One shim anonymous PSS (KiB) | 1,620 | 1,620 | 0 |
| Eight shims, combined PSS (KiB) | 15,088 | 14,372 | −716 (−4.7%) |
| Eight shims, combined file-backed PSS (KiB) | 2,136 | 1,408 | −728 |
| Eight shims, combined anonymous PSS (KiB) | 12,952 | 12,964 | +12 |
| Eight shims, average PSS per shim (KiB) | 1,886.0 | 1,796.5 | −89.5 |
| Executable size (MiB) | 59.248 | 59.118 | −0.130 |

File-backed pages account for the measured savings. PSS apportions shared pages between
shims, so the single-shim saving does not multiply by eight. Core API and agent performance
with the new profile and the public musl release build remain unmeasured.
[Shim comparison](../bench/results/2026-12-03-spec12-arm64/shim-pgo/comparison.md) · [Chart](../bench/results/2026-12-03-spec12-arm64/shim-pgo/shim-memory.html) · [Statistics CSV](../bench/results/2026-12-03-spec12-arm64/shim-pgo/shim-memory.csv) · [Binary and trial checksums](../bench/results/2026-12-03-spec12-arm64/shim-pgo/observations.sha256)

### Five-profile VM smoke tests

The plain and optimized GNU ARM64 binaries came from Spec 12 revision `5e3332fc`
and ran the same workload on VMs on a single host. All three Raft voters also ran
Pods. The optimized binary used the five role profiles in the order and proportions
described in the [PGO guide](../bench/PGO.md#what-runs).

The smoke test ran each binary once per role. The values below are file-backed PSS
at idle, with the sum across all eight shims for the shim case. The dedicated-HA
comparison above used a different topology and three runs per build.

| Role | Plain (MiB) | Five-profile PGO (MiB) |
| --- | ---: | ---: |
| Eight crun shims | 1.93 | 1.27 |
| Standalone worker | 23.16 | 14.47 |
| Raft follower | 31.22 | 18.54 |
| Single node | 28.82 | 16.94 |
| Raft leader | 31.72 | 20.54 |

[Memory results](../bench/results/2026-12-03-spec12-arm64/five-profile-smoke/memory.csv) ·
[Binary checksums](../bench/results/2026-12-03-spec12-arm64/five-profile-smoke/binaries.sha256)

### Anonymous memory diagnostic

A separate GNU ARM64 diagnostic replayed the single-node and co-located Raft-leader
workloads once per PGO build, with the pre-Spec 12 archived binary and the Spec 12
five-profile binary. The probe read thread stack mappings and allocator statistics
from the measured process. Resident anonymous RSS and PSS matched in every sample,
with zero swap.

On the leader, idle anonymous PSS increased by 1.76 MiB, including 0.91 MiB of
resident stack pages and 0.71 MiB in allocator arenas. Most of the stack increase
came from the main Tokio workers. The two dedicated Raft threads used the
same combined total across builds. After workload cleanup, a diagnostic call to `malloc_trim(0)`
released 0.98 MiB on the Spec 12 leader and 0.82 MiB on the Spec 12 single node
while glibc reported unchanged in-use allocation bytes. The heap trace did not
capture call stacks, so specific feature attribution remains open.
[Anonymous memory samples](../bench/results/2026-12-03-spec12-arm64/anonymous-memory.csv)
