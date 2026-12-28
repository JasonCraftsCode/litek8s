# Fedora x86_64 · Concurrent worker Jobs

[Español](README.es.md) · [All measurements](../../README.md) · [Build evidence](../builds/builds-proof.json) · [Detailed results](summary.json) · [Pilot](pilot2.tar.xz) · [Trial 1](trial1.tar.xz) · [Trial 2](trial2.tar.xz) · [Trial 3](trial3.tar.xz)

**The extension used 141.88 MiB at idle. Seven of 78 launches succeeded.** This workload measures memory and cleanup during overlapping attempts. It cannot qualify 20 successful operations at once.

## Capacity

The 1-vCPU, 512 MiB pilot had 429,465,600 bytes of allocatable memory. Three of five Jobs were initially unschedulable for insufficient memory. The 20-way pilot hit five HTTP 429 responses before reviews were committed. No pilot timing enters the results. An earlier setup failure due to an owner-only echo executable was also excluded.

Each measured run had four vCPUs, 2 GiB RAM, no swap, an 8 GiB OS disk and an 8 GiB encrypted data disk. The Fedora 45 guests ran under KVM with QEMU 11.1.3 and kernel 7.3.9-300.fc45.x86_64. They had no external NIC. Each hosted two independent echo Pods and its own gateway. Each worker requested 128 MiB and 250m CPU. Twenty simultaneous requests alone would need 2,560 MiB and five CPU cores. The maximum observed was 14 concurrent workers in every 20-way wave, with six memory scheduling warnings per trial.

## Resident measurements

| Role or group | Idle PSS, MiB | Drained PSS, MiB |
| --- | ---: | ---: |
| Agentgateway 1.8.1 | 79.95 | 80.36 |
| Signing bridge | 26.91 | 28.41 |
| Site verifier | 11.72 | 12.47 |
| Coordinator | 9.93 | 11.53 |
| Runner | 6.74 | 8.29 |
| Connector | 6.63 | 7.34 |
| Inventory | 6.10 | 6.86 |
| Coordinator and runner | 16.66 | 19.99 |
| Four services | 103.24 | 107.68 |
| Extension with bridge and verifier | 141.88 | 148.59 |
| Seven processes with inventory | 147.97 | 155.45 |

Agentgateway alone exceeded the 64 MiB budget on this fixture. Idle CPU was 0.627% of one core for the extension and 0.630% with inventory. Median time to readiness was 49.71 s from boot or 40.37 s from installation after image assembly. Median idle PSS was 35.81 MiB for the server and 1.10 MiB for the shims. Total guest memory used was 304.14 MiB idle and 340.12 MiB after draining. The guest totals include instrumentation and unrelated workloads.

The [258-file manifest](../builds/manifest.sha256) matches the actor sources at `0abdafee`. Rust 1.99.0 built x86_64 musl release artifacts, using optimization level 3 for actors. The unmodified core and shim came from `3ca9ac32`. The core used the verified PGO profile with LLVM link ordering disabled because the optional offline tools were unavailable. The shim used its release-derived size profile. The [installation records](../builds/verified.json) include executable sizes, optimization settings and hashes.

## Outcomes

| Approved launches per wave | Total approved | Succeeded | Failed | Fenced |
| --- | ---: | ---: | ---: | ---: |
| 1 | 3 | 3 | 0 | 0 |
| 5 | 15 | 3 | 12 | 0 |
| 20 | 60 | 1 | 35 | 24 |

All 78 launches had unique request keys. Each required a distinct reviewer identity over mTLS. The requester could not self-approve. Each wave used a reviewed image with one fixed lookup input. Other attempts reusing that input can conflict. There was one authorized stock read per wave, with no reservation or settlement receipt. Nine workers exited zero and seven attempts recorded a signed success. The data do not attribute every failure or fence to one cause.

Workers, Jobs and evidence were cleared before removal. Renewing the reviewer after the idle interval required a coordinator restart. Between waves the operator rotated the worker image and reprovisioned the services except inventory, with no active assignments. No resident process changed within either 300-second measurement window. The difference between idle and drained PSS cannot establish a memory leak.

The archives contain the seven-process measurements, host and cgroup observations, timeline, scheduling events, launch outcomes, raw wave samples and checksums. Start ticks and release digests were verified around each complete window. Dynamic samples from the waves are best-effort observations at one-second intervals. The observed peaks may miss short-lived processes.
