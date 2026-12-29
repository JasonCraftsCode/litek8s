# Spec 17 · Local coordinator calls and actor PGO

[Español](README.es.md) · [Summary](summary.json) · [Evidence](signing.tar.xz) · [AMD64 profile](../../../pgo/litek8s-actors-x86_64-unknown-linux-musl.profdata.gz) · [ARM64 profile](../../../pgo/litek8s-actors-aarch64-unknown-linux-musl.profdata.gz)

## Training by architecture

The actor workspace uses separate profiles for AMD64 and ARM64 Linux musl releases. Each training run exercised 1, 5 and 20 concurrent proposals and one independently approved Job. Each merged the coordinator, inventory and worker counters from that architecture. Both profiles have nonzero counts in the same ten checked production functions, including request binding, local dispatch and worker completion.

The [ARM64 record](arm64.json) covers the follow-up trial on an Apple Silicon host. Rust 1.99.0 cross-compiled the Linux binary on macOS. The instrumented binary ran on ARM64 Ubuntu 24.04.5 under QEMU with HVF. The guest used the small-host configuration and the three [nftables packages](../2026-12-28-spec17-release/linux-arm64/environment.json) from the earlier ARM64 trial. The training source used the same temporary flush hook in `signing/build/instrument.py` as AMD64. The fixture selected ARM64 images and the pinned ARM64 Agentgateway release. LLVM 23.1.1 retained 6,250 functions after the sparse merge.

A second fresh ARM64 guest ran the same functional workload with an uninstrumented release built from the verified profile. The server, shim, Agentgateway and echo binaries matched across both runs. The ARM64 checks cover functionality and profile selection only. All performance figures below are from the original AMD64 comparison.

## AMD64 comparison

On 28 December 2026, the combined coordinator ran with three optimized release builds on Fedora x86_64. The first signed its internal requests. The second passed a private Rust value through the same authorization and journal checks. Both used the server profile. The third changed only the actor profile, using counters from a short deployment trial. All six measured Jobs and the independent training Job succeeded.

Removing internal signing eliminated two key files and reduced the median time for repeated pending requests by 6 ms in this sample. The additional 0.5 ms difference with actor PGO is small against integer-millisecond observations. Actor PGO lowered idle coordinator PSS by 0.80 MiB compared with the local control, raised it by 0.68 MiB after cleanup and added 1.13 MiB to the executable. We saw no consistent improvement in end-to-end latency.

## Memory and CPU

Each pair shows idle / after cleanup. Memory is median MiB unless marked peak. Each window has 301 observations over 300 seconds. PSS totals use simultaneous sums before taking medians. Site PSS includes the two extension processes, native server, inventory and five runtime shims. The two echo applications are excluded. CPU includes reaped children and uses one core as 100%.

| Measurement | Signed + server PGO | Local + server PGO | Local + actor PGO |
| --- | ---: | ---: | ---: |
| Coordinator | 13.41 / 14.13 | 13.21 / 14.18 | 12.40 / 14.85 |
| Agentgateway | 39.52 / 41.96 | 39.88 / 42.13 | 39.05 / 41.25 |
| **Both extension Pods** | 52.93 / 56.11 | 53.09 / 56.33 | 51.45 / 56.11 |
| Peak for both Pods | 53.15 / 56.44 | 53.30 / 56.62 | 51.53 / 56.40 |
| Native server | 38.79 / 39.46 | 38.89 / 40.31 | 38.76 / 39.80 |
| Inventory | 7.16 / 8.92 | 7.18 / 8.90 | 7.35 / 8.13 |
| Runtime shims | 1.01 / 1.01 | 1.01 / 1.01 | 1.01 / 1.02 |
| **Site PSS** | 99.88 / 105.50 | 100.17 / 106.56 | 98.57 / 105.07 |
| Site cgroup charge | 151.70 / 147.80 | 168.19 / 205.69 | 168.75 / 209.04 |
| File pages | 121.53 / 114.20 | 137.39 / 170.43 | 137.97 / 173.73 |
| Anonymous pages | 22.06 / 25.25 | 22.10 / 25.36 | 21.95 / 25.18 |
| Guest used | 129.11 / 132.35 | 129.16 / 132.50 | 128.89 / 133.01 |
| Both Pods, % CPU | 0.330 / 0.307 | 0.327 / 0.317 | 0.293 / 0.267 |
| Site, % CPU | 0.863 / 0.820 | 0.867 / 0.853 | 0.817 / 0.730 |

The extension stayed under 64 MiB of PSS in both sampled windows. The whole site exceeded it. Removing signing with the server profile increased the post-cleanup cgroup charge by 57.89 MiB. The file component rose by 56.23 MiB and anonymous memory by 0.11 MiB. File includes cache and shared memory. These counters overlap other categories and are already charged in `memory.current`. Guest use is `MemTotal - MemAvailable`. All three trials ran in containers with identical placement. The [earlier separate-process comparison](../2026-12-28-spec17-combined/README.md) lacked `memory.stat`, so this breakdown cannot establish a container overhead.

## What was timed

| Measurement | Signed + server PGO | Local + server PGO | Local + actor PGO |
| --- | ---: | ---: | ---: |
| Boot to readiness, s | 50.91 | 53.65 | 49.98 |
| Proposal and read at 1 / 5 / 20 clients, ms | 33.58 / 67.77 / 287.25 | 33.55 / 75.50 / 299.10 | 32.74 / 77.40 / 274.78 |
| HTTP 429 retries at 20 clients | 8 | 11 | 9 |
| Primary Job through cleanup, s | 18.58 | 16.46 | 20.23 |
| Peak worker PSS, MiB | 12.14 | 12.44 | 11.81 |
| Peak site PSS with worker, MiB | 117.50 | 119.32 | 117.53 |
| Repeated HTTP 202 calls | 14 | 14 | 15 |
| Median repeat, ms | 19.5 | 13.5 | 13.0 |
| Coordinator cgroup CPU during wait, % | 1.984 | 1.437 | 1.289 |
| Single final dispatch, ms | 97 | 107 | 112 |
| Actor executable, bytes | 34289248 | 34286160 | 35473296 |

Each primary guest accepted and cancelled 26 management proposals, then ran one Job with independent launch and reservation approvals. Each worker exited 0 with a single three-unit receipt and verified cleanup. The proposal waves measure management requests. They do not test concurrent Job launches.

Each supplemental guest delayed reservation approval for at least 15 seconds. Agentgateway recorded elapsed time for the unmodified worker. The first HTTP 202 creates the pending operation. Only subsequent 202s contribute to the repeat median. The final dispatch is a single observation in each guest. The worker polls roughly once per second. This experiment cannot establish throughput or a repeatable speedup.

## Build, training and replay

Each fresh Fedora 45 QEMU/KVM guest had one vCPU, 512 MiB configured, no swap, an 8 GiB OS disk, an 8 GiB encrypted data disk, crun and no external NIC. The dedicated-profile guest reported 4 KiB less usable memory. Low-priority compilation on the host overlapped parts of the first two runs. The guests ran sequentially with one primary and one supplemental trial per variant.

The signed release reused the [previous combined artifacts](../2026-12-28-spec17-combined/README.md). The local builds applied the runtime and renderer changes from `4a2224f8` to that snapshot. The archive records the measured source and executable digests. All used Rust 1.99.0, `x86_64-unknown-linux-musl`, `dev/cargo build --release --locked --offline`, `opt-level = "s"`, `codegen-units = 1`, Cargo release defaults for LTO and stripping, and `LITEK8S_PGO_ORDER=off`. The site server, shim and Agentgateway 1.8.1 matched byte for byte. The site retained mTLS, projected token verification and independent signed host evidence. The local HTTP deployments had neither gateway signing file. This trial did not exercise MCP.

The training-only actor build used `-Cprofile-generate=/workspace` and a temporary counter flush hook. Two five-second holds bracketed the proposal waves, reservation and cleanup. LLVM 23.1.1 merged coordinator, inventory and worker counters with `llvm-profdata merge --sparse --failure-mode=any`. The [verified profile](../../../pgo/litek8s-actors-x86_64-unknown-linux-musl.profdata.sha256) contains 6,310 functions. Only the clean release rebuild used that profile for measurement. See the [actor build instructions](../../../extensions/actors/deploy/README.md#actor-pgo) to apply it.

Run the following here with Python 3.10 or later to verify the archive, shared binaries and profile, and regenerate the summary. The archive's `signing/REPLAY.md` also describes offline recomputation from raw samples, the isolated guest setup and training. Its `actors` aggregate includes inventory. Use `extension` in this summary for the two Pods.

```sh
python3 -IB summarize.py | cmp summary.json -
```
