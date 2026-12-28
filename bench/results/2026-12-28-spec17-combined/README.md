# Spec 17 · Combined coordinator on x86_64

[Español](README.es.md) · [Raw evidence and replay](paired.tar.xz) · [Summary](summary.json) · [Recalculate](summarize.py)

**28 December 2026.** The combined coordinator and Agentgateway used **52.45 MiB** of median idle proportional set size (PSS). This leaves 11.55 MiB under the [64 MiB extension target](../../../docs/specs/17a-actor-implementation.md#proposed-engineering-targets). Including the native server gives **91.39 MiB**. One matched pair establishes a working comparison. Qualification calls for three pairs per architecture.

## Memory and CPU

Both layouts ran one approved reservation and passed signed cleanup. Each idle and post-cleanup window lasted five minutes. We summed simultaneous PSS samples before taking each median. Each column below uses 301 frames. Memory is in MiB. CPU is a percentage of one core.

| Measurement | Separate idle | Combined idle | Separate after cleanup | Combined after cleanup |
| --- | ---: | ---: | ---: | ---: |
| Coordinator | 8.67 | 13.34 | 9.33 | 14.36 |
| Runner | 5.19 | in coordinator | 6.33 | in coordinator |
| Connector | 5.92 | in coordinator | 6.40 | in coordinator |
| Signing bridge | 13.21 | in coordinator | 15.88 | in coordinator |
| Verifier | 7.54 | in server | 7.87 | in server |
| Agentgateway | 62.96 | 39.11 | 63.44 | 41.27 |
| **Extension** | **103.49** | **52.45** | **109.26** | **55.65** |
| Native server | 34.61 | 38.95 | 35.45 | 40.27 |
| **Extension and server** | **138.11** | **91.39** | **144.69** | **95.93** |
| Synthetic inventory | 5.04 | 7.34 | 5.95 | 9.02 |
| All runtime shims | 1.10 | 1.02 | 1.10 | 1.02 |
| **Site PSS** | **144.25** | **99.75** | **151.74** | **105.97** |
| Peak site PSS in window | 144.54 | 99.85 | 152.06 | 106.58 |
| Site cgroup memory.current | 113.77 | 153.14 | 134.01 | 154.89 |
| Guest memory used | 136.93 | 128.83 | 140.37 | 133.13 |
| Extension CPU including reaped children | 0.893% | 0.307% | 0.847% | 0.277% |
| Site CPU including reaped children | 1.020% | 0.797% | 0.963% | 0.733% |
| Site cgroup CPU | 1.020% | 0.797% | 0.971% | 0.732% |

The combined installation has two extension Pods. Permissions for Job reconciliation, signing and inventory access now share the coordinator process. The native server retains independent admission and verification. Site PSS covers 14 processes before and 9 after, including the inventory application and all shims. The guest also runs two independent echo processes, observers and a private registry.

The 44.50 MiB drop in idle site PSS includes 23.86 MiB less PSS for the identical upstream Agentgateway executable moved from the host into a Pod. This trial changed both process layout and placement. It cannot isolate what consolidation alone saved. The guest gained **8.11 MiB** of available memory at idle, using `MemTotal - MemAvailable` for memory used. The sum over distinct site cgroups **increased 39.36 MiB**. The server cgroup alone went from 44.38 to 129.77 MiB. Cgroup charges include memory beyond mapped process pages. The trace lacks `memory.stat`, so the share due to file cache is unknown. Keep the three measures separate when sizing a host.

## Workload and failures

| Observation | Separate | Combined |
| --- | ---: | ---: |
| Boot to site ready, s | 47.89 | 50.74 |
| Install to site ready, s | 40.35 | 40.89 |
| Median proposal and read at 1 / 5 / 20 clients, ms | 32.89 / 76.25 / 342.60 | 33.40 / 77.05 / 296.22 |
| HTTP 429 retries at 20 clients | 14 | 13 |
| Approved Job through cleanup, s | 18.55 | 18.46 |
| Observed peak worker PSS, MiB | 12.66 | 11.85 |
| Observed peak site PSS with worker, MiB | 164.80 | 117.82 |

Each arm cancelled all 26 proposals and then ran **one** independently approved Job. These waves measure the management API. They do not retest the earlier 78-launch Job experiment. Both workers exited 0 with one receipt for three units, verified workspace removal and no scheduling warnings, swap or observed OOM kill. The combined journal recorded a temporary fence before signed confirmation of success. Both guests retained the encrypted state and passed API and echo checks after application removal.

The first combined attempt failed before reservation. Agentgateway 1.8.1 forwarded the Service hostname without its port and the bridge returned HTTP 403. Commit `32eb21d3` pins the observed hostname. The failed trace is under `failures/combined1`. Only `separate1` and the fresh corrected `combined2` contribute to this comparison. Diagnostic and pilot runs are excluded.

## Reproduction

Each isolated Fedora 45 QEMU/KVM guest used one vCPU, 512 MiB RAM, no swap, an 8 GiB OS disk, an 8 GiB encrypted data disk, crun and no external NIC. The reference was `23316d78` with only the actor release profile matched to litek8s. The candidate used the combined implementation through `b62ab9ef` plus the Host fix in `32eb21d3`. The later removal of the unused standalone verifier entry point, documentation, CI and extra unit tests were outside the measured source snapshot. Use the recorded source and binary hashes for identification.

Both arms used Rust 1.99.0, `x86_64-unknown-linux-musl`, `dev/cargo build --release --locked --offline`, `opt-level = "s"`, `codegen-units = 1` and Cargo release defaults for LTO and stripping. The same checked [PGO input](../../../pgo/x86_64-unknown-linux-musl.profdata.sha256) optimized the server and actor binaries. Both used `LITEK8S_PGO_ORDER=off` to match the fixture. The shim kept its dedicated profile. The shim and upstream Agentgateway 1.8.1 hashes matched between runs. The guest checked the staged executables and the samplers checked live identities.

From this directory, use Python 3.10 or newer to check the archive and regenerate the figures without extracting it.

```sh
python3 -IB summarize.py > /tmp/spec17-paired-summary.json &&
cmp summary.json /tmp/spec17-paired-summary.json
```

The archive includes `paired/REPLAY.md`, `METHOD.md`, `NOTES.md`, build proofs, per-second samples, workload records, `comparison.json` and the guest harness. The offline replay reconstructs both run summaries and the full comparison. Run guest setup only in a disposable VM. The [deployment guide](../../../extensions/actors/deploy/README.md) covers current builds and credentials.
