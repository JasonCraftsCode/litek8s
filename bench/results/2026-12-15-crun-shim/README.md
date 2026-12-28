# Standalone Rust monitor on Linux amd64

At 100 live containers, the standalone monitor used **8.45 MiB** of aggregate proportional set size (PSS). This was 94.8% below the previous litek8s monitor, 75.8% below conmon and 78.7% below conmon-rs with one server per container. Between 25 and 100 containers, the standalone monitor added about 82 KiB per container.

## Direct OCI comparison

Each PSS column shows the median aggregate monitor PSS in KiB across four rounds. Startup is the median of the four within-round median launch times for all 100 containers.

| Monitor | 1 | 5 | 25 | 100 | Startup (ms) |
|---|---:|---:|---:|---:|---:|
| Standalone Rust (`new`) | 488 | 866 | 2,514 | 8,650.5 | 12.88 |
| Previous litek8s (`old`) | 3,208 | 9,830 | 43,008 | 167,079.5 | 14.51 |
| conmon 2.2.1 | 666.5 | 2,428 | 9,854.5 | 35,798 | 16.33 |
| conmon-rs 1.2.3 (`conmonrs`) | 2,768 | 4,299 | 11,925 | 40,522 | 19.57 |

At 100 containers, median anonymous PSS fell from 165,552 KiB to 8,214 KiB. Both litek8s executables were static PIE. Startup relocations touched 385 pages in the full executable and five in the standalone monitor. Relocating a page makes it private to that process. Keeping the small executable separate reduces this cost while retaining address randomization.

The direct test launched the 537,136-byte standalone monitor from disk, built with Rust 1.90.0 on Alpine musl without PGO. The old arm invoked the Spec 15 release binary with PGO. The comparison includes build differences. The first integrated build loaded the monitor into a sealed memory file. Current releases install the monitor beside the agent and launch it directly from disk.

## Procedure and limits

- One Ubuntu 24.04.5 KVM guest on Fedora 43 with kernel 6.8.0-147-generic in the guest, one vCPU, 512 MiB RAM, two 8 GiB disks and no swap. Only the root disk was used.
- Use crun 1.28 and identical static BusyBox 1.36.1 sleepers. Start with new, old, conmon, conmon-rs and move the first arm to last each round. Launch 100 containers serially per arm without warming up or dropping caches.
- Start the clock after preparing each OCI bundle. Stop when both stdout and stderr markers appear in the CRI log, polling every millisecond. This includes crun create/start and the transient Go client for conmon-rs. These timings measure the whole launch path on this fixture.
- Settle for one second at each checkpoint. Sum integer KiB from monitor `smaps_rollup` only. Workloads, clients, Kubernetes and sandbox processes are excluded. Guest MemAvailable is a separate whole-node measurement. Rounding and independent medians mean component columns need not sum to total PSS.
- Kill each sleeper with SIGKILL and verify exit 137. Check for leftover processes, crun state and OOM kills between arms. An initial attempt exposed stopped conmon state. After adding explicit cleanup the entire comparison restarted. All 1,600 measured launches passed both stream checks and exit verification.

The test used a separate conmon-rs server per bundle. Its ability to share a server across a multi-container Pod requires a separate comparison. This test does not measure Kubernetes readiness, sustained log throughput or high fan-out attach sessions.

[Launch timings](launches.csv) · [Checkpoint samples](rounds.csv) · [Medians and ranges](summary.csv) · [Measured executable hashes](SHA256SUMS)

## Embedded release check

Five Ready nginx Pods shared the same sealed executable inode on a fresh Linux KVM node. The running monitor hash matched the embedded artifact. Exec, logs, adoption after agent restart and deletion passed. The earlier measurement was retained from the original static PIE run, so this is a single comparison across separate runs.

| PSS (KiB) | Original | Embedded | Change |
|---|---:|---:|---:|
| Five monitors | 9,689 | 922 | −8,767 |
| Agent | 40,281 | 40,568 | +287 |
| Combined | 49,970 | 41,490 | −8,480 |

The release executable was 60,826,816 bytes including a 520,752-byte static PIE monitor. This build reused the checked-in PGO profile. LLVM reported control-flow hash mismatches, so some profile data was discarded. The measurements describe the tested build and do not establish the effect of retraining.

## Follow-up with six monitor features

[Four alternating rounds](features.csv) compare the first standalone build (`old`, SHA-256 `fee17526caa032efcff70f88a60405e3fd08afc7784cc9da84a3ba72a84cbf61`) with the updated standalone build (`new`, SHA-256 `4ce2ecdffb4f290128ef5f3c8d60f62db726b597bbec0f9f3daf676ee3e49b49`). Both used the direct OCI procedure above with explicit per-container cgroup paths and matching `--cgroup` arguments. Every new monitor held its container's `memory.events` descriptor. Both builds passed all stream and exit checks across 800 launches.

| Live containers | Previous PSS (KiB) | Updated PSS (KiB) | Previous startup (ms) | Updated startup (ms) |
|---:|---:|---:|---:|---:|
| 1 | 486 | 594 | 14.2700 | 13.4455 |
| 5 | 863.5 | 997 | 12.8230 | 13.1945 |
| 25 | 2,491 | 2,729 | 12.7535 | 12.8825 |
| 100 | 8,642.5 | 9,178.5 | 12.7340 | 12.8845 |

At 100 live containers, median aggregate PSS increased 536 KiB (6.2%). The observed range was 8,619–8,670 KiB before and 9,171–9,199 KiB after. Each additional monitor between 25 and 100 added about 86 KiB. The static PIE grew from 537,136 to 631,456 bytes. The cumulative median startup increased 0.1505 ms (1.18%). Four rounds provide limited timing precision. This comparison measures the features together with default settings on quiet sleepers. It excludes agent overhead, exit sync latency and sustained logging.
