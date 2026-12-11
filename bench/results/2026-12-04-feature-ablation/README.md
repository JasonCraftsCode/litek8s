# Release memory on a single node

**The fork’s qualified release used 3.39 MiB less idle server PSS and 3.41 MiB less peak PSS than Public v0.2.26.** Both binary checksums match their release records. All features were compiled into the fork binary. The WAL and crun fixture used default feature settings. The release already meets the requested 1–2 MiB footprint target. The broad feature-removal sweep is paused.

## Release results

| Binary | Trials | Idle median, MiB | Idle range | Peak median, MiB | Peak range |
|---|---:|---:|---:|---:|---:|
| Public v0.2.26 release | 3 | 22.35 | 22.31–22.43 | 22.67 | 22.48–22.68 |
| Fork release, all features compiled in | 3 | 18.95 | 18.72–19.05 | 19.26 | 19.13–19.35 |
| Same fork source built without PGO | 3 | 30.11 | 29.86–30.27 | 30.43 | 29.96–30.57 |

Idle is the median of 16 one-second samples after settling. Peak is the largest PSS sample over the 24-second workload. Each trial starts in a fresh ARM64 guest with 1 vCPU, 512 MiB RAM and two 8 GiB disks, creates another Ready Deployment and completes 120 HTTP requests. These results cover the bundled single-node workload. [Raw trials](raw/) · [Per-trial CSV](trials.csv) · [Public release provenance](../2026-12-04-matched-resource/raw/build/public/provenance.json) · [Fork release provenance](../2026-12-04-hpa-pgo-arm64/release-provenance.txt)

## Why resident memory differs

With the fork source and native musl release configuration held fixed, using the retained PGO profile saved **11.15 MiB idle** and **11.17 MiB peak** (3 no-PGO trials). Public’s release workflow used an ordinary optimized Rust build. [Public build recipe](https://github.com/jairoFernandez/litek8s/blob/d4c8481a9f5dd483adb37564b5638974f0b67d79/.github/workflows/release.yml#L84-L100) · [Profile verification](pgo.md)

The following separate trials ran the original executables and read Linux memory-accounting counters. Peak file and anonymous PSS come from the same tick as peak total PSS. The machine-code column is a page-map snapshot just after idle. [Memory trial CSV with allocator details](memory/trials.csv) · [Raw memory samples](memory/) · [Page and allocation collector](../2026-12-04-matched-resource/memory-attribution/capture.py)

| Binary | Trials | Idle file PSS | Idle anonymous PSS | Peak file PSS | Peak anonymous PSS | Resident machine code after idle |
|---|---:|---:|---:|---:|---:|---:|
| Public v0.2.26 release | 3 | 20.84 MiB | 1.44 MiB | 20.57 MiB | 1.86 MiB | 18.72 MiB |
| Fork release, all features compiled in | 3 | 17.00 MiB | 2.21 MiB | 16.79 MiB | 2.63 MiB | 14.38 MiB |
| Same fork source built without PGO | 3 | 27.74 MiB | 2.21 MiB | 27.66 MiB | 2.64 MiB | 25.25 MiB |
| Earlier diagnostic build, all features | 3 | 28.65 MiB | 2.22 MiB | 28.63 MiB | 2.64 MiB | 26.15 MiB |

The fork release had **4.34 MiB less resident machine code** and **0.32 MiB more live allocation payload** after idle than Public. The lower total comes from a smaller resident code footprint. Total executable size on disk was 44.46 MiB for the fork and 36.45 MiB for Public.

On the same fork source, disabling PGO increased resident machine code after idle by 10.87 MiB. The corresponding change in resident live allocation payload was -0.00 MiB. [No-PGO build record](build/retail-no-pgo.txt) · [Effective compiler flags](build/retail-no-pgo-compiler.json)

## Earlier diagnostic measurements

The earlier comparison used a stripped diagnostic rebuild of the fork. Both rebuild and release target static ARM64 musl. The rebuild used a GNU-hosted cross-compiler, generated full DWARF and was stripped after linking. Its function identifiers differed from the training profile. The 30.86 MiB idle and 31.31 MiB peak figures are valid for that rebuild. The qualified fork release has a different SHA. [Verified checksums and LLVM diagnostics](pgo.md)

These savings compare diagnostic variants to the full diagnostic build only. Differences can include changes in linker layout. No retail feature savings have been established.

| Diagnostic implementation | Trials | Idle PSS | Idle saving | Peak PSS | Peak saving |
|---|---:|---:|---:|---:|---:|
| Earlier diagnostic build, all features | 3 | 30.86 | +0.00 | 31.31 | +0.00 |
| Diagnostic build without CRI | 3 | 30.17 | +0.69 | 30.54 | +0.76 |
| Diagnostic build without HPA reconciliation | 3 | 30.72 | +0.14 | 30.99 | +0.31 |
| Diagnostic build without RolloutPolicy | 3 | 30.57 | +0.29 | 30.83 | +0.48 |
| Diagnostic build without external etcd | 3 | 30.66 | +0.20 | 31.04 | +0.27 |

## Feature inventory and compatibility

The inventory covers 57 capabilities across storage, scheduling, networking and security, with source churn and an assessment of extension options. Prepared patches are experiments for disposable guests. The release comparison used the original executables. [Capability inventory](inventory.md) · [Source ranges and counts](source-churn.csv) · [Experimental patches](patches/) · [Networking and security scope](broader.md)

Public and the full fork release each passed 58 baseline checks covering the Public L0/L1 corpus, local PVC persistence and focused API operations. Focused upgrade checks found that a pre-existing Pod using an image volume sees image content after upgrading where Public had supplied writable scratch. [Public checks](compat/public.json) · [Fork release checks](compat/retail.json) · [Focused API and upgrade evidence](compat/focused/README.md)
