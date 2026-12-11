# Single-node server memory attribution

**Build identity correction.** The Spec 14 measurements below describe the diagnostic rebuild used by the matched-resource study. Its machine-code and allocator deltas apply to that executable. The actual retail binary measured lower total PSS than Public v0.2.26 on the same workload. [Release comparison and binary identities](../../2026-12-04-feature-ablation/README.md)

Four paired trials compared the original Public v0.2.26 ARM64 executable with the stripped Spec 14 diagnostic executable from the [matched resource benchmark](../README.md). Each trial used a fresh Linux guest with one vCPU, 512 MiB RAM, an 8 GiB OS disk and an 8 GiB data disk. Both builds used the same preseeded BusyBox image and crun. All eight trials reached the additional Ready replica and completed 120 HTTP requests.

| Resident server memory (MiB) | Public idle | Spec 14 idle | Idle increase | Increase after workload |
|---|---:|---:|---:|---:|
| ELF machine code (.text) | 18.99 | 25.64 | +6.64 | +6.83 |
| Other file-backed pages | 2.13 | 2.64 | +0.50 | +0.36 |
| Live allocation payload | 0.73 | 1.05 | +0.32 | +0.40 |
| Empty allocator slots | 0.18 | 0.24 | +0.05 | −0.05 |
| Allocator slack, headers, padding and metadata | 0.21 | 0.25 | +0.04 | +0.05 |
| Remaining resident memory | 0.33 | 0.70 | +0.37 | +0.37 |
| **Total process PSS** | **22.57** | **30.50** | **+7.93** | **+7.96** |

Values are means of four snapshots per build per phase. Deltas use unrounded values. Idle snapshots follow the 15-second idle sampling window with one resident Pod. After-workload snapshots follow the 24-second traffic window with a second Ready Pod. Round four also captured the server while requests were in flight, after the second Pod was Ready. That pair had a 7.78 MiB total increase, including 6.71 MiB of machine code and 0.40 MiB of resident live allocation payload. The after-workload and under-load observations are point samples. The main benchmark separately records the highest per-second PSS sample during each workload.

## Measurement

The [guest collector](capture.py) suspends the disposable fixture's API server briefly, waits for its threads to stop and resumes it in a finally block. It takes the process PSS and page-table snapshot before reading allocator metadata. The published hashes are checked against every trial. The added pauses make these diagnostic runs unsuitable for latency comparisons.

* File-backed attribution uses the mapped ELF section addresses, the kernel's present/file bits and the physical page's map count. Each shared page contributes its proportional share. If two sections share a boundary page, its bytes are split by address. A resident code page can contain functions that remained idle. Per-snapshot ELF file totals were checked against the kernel's file PSS within two 4 KiB pages. [Linux pagemap](https://docs.kernel.org/admin-guide/mm/pagemap.html)
* For these ARM64 musl mallocng binaries, the collector walks linked allocator metadata areas. It validates each group's back-pointer, masks and live-slot headers, accounts for nested groups once and intersects the live payload ranges and empty slots with resident pages. It reads allocator bookkeeping inside the guest and exports aggregate byte counts. Unrounded logical live requests grew by 0.32 MiB at idle. Allocator slots count a buffer's requested capacity as live even if the application has filled only part of it. [musl allocator layout](https://git.musl-libc.org/cgit/musl/tree/src/malloc/mallocng/meta.h?h=v1.2.4)
* Empty slots measure retained capacity. The separate slack/overhead row includes alignment, size-class rounding and bookkeeping. Some of that overhead is intrinsic to the allocator. The remaining-memory row balances to kernel PSS and can include stacks and direct mappings. This fixture does not measure fragmentation after long-running workload churn.
* A standalone [calibration](calibration.json) held 8,192 touched allocations of 1,024 bytes and freed every other allocation. The collector recovered the exact 8 MiB and 4 MiB of live requests above baseline. Resident empty slots rose by about 4.5 MiB on the frees while the allocator's total resident footprint stayed constant.

[Per-build means, paired deltas and ranges](summary-mib.json) · [Raw memory snapshots and binary hashes](snapshots.json)
