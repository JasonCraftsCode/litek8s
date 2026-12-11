# Public v0.2.26 with profile-guided optimization

This comparison uses the upstream Public v0.2.26 source at `d4c8481a9f5dd483adb37564b5638974f0b67d79`. The baseline is the published Linux ARM64 executable, SHA-256 `c03da0f38c9e3b6c35e39c85f3e278480851568f11d69117beb895c9a586fa8d`. The PGO row is a native ARM64 musl release reconstruction of the same source, trained on benchmark workloads. The upstream workflow used the mutable `rust:1.90-alpine` tag, so historical package and container digest differences may also affect this comparison. [Shipped build provenance](raw/build/public/provenance.json) · [Original release workflow](raw/build/public/release.yml)

The original verified study supplies the five single-node and five six-node baseline trials through relative links. The PGO executable gets five fresh trials per topology after qualification. Every timed guest uses 1 vCPU, 512 MiB RAM, 8 GiB OS and data disks, and the same preseeded workload image. A single-node trial runs the local WAL server and crun. A six-node trial runs three voting servers and three workers. Each trial records sixteen idle samples and twenty-five load samples per node and verifies the running executable on every guest. The live table reports medians and ranges. [Fixture](raw/fixture.json) · [Measurements](measurements.md) · [All samples](raw/trials/) · [Viewer](../2026-12-04-matched-resource/viewer/index.html)

## Measured server and worker PSS

All five single-node and five six-node PGO trials passed. The ten new trials yielded 1,435 one-second samples across the nodes and completed 4,200 HTTP requests. No accepted guest recorded a service restart or OOM kill. Idle and peak are shown as medians in MiB. Deltas use the unrounded measurements. [Full ranges, sample counts and shim results](measurements.md) · [SHA-linked values](../2026-12-04-matched-resource/viewer/data.js)

| Process | Shipped idle / peak | Public PGO idle / peak | PGO minus shipped idle / peak |
|---|---:|---:|---:|
| Single-node server | 22.46 / 22.59 | 13.24 / 13.42 | -9.21 / -9.16 |
| Cluster raft leader | 26.66 / 28.05 | 18.00 / 19.54 | -8.66 / -8.51 |
| Cluster raft follower | 24.97 / 25.37 | 15.83 / 16.32 | -9.14 / -9.05 |
| Cluster worker | 18.80 / 18.80 | 11.77 / 11.78 | -7.02 / -7.02 |

## Build and training

The instrumented optimized build used the Public source plus a training-only shutdown hook so LLVM could flush the long-lived API server and agent counters. Fresh shim, worker, follower, standalone server and Raft leader workloads supplied the five inputs. Their relative merge priorities were 5, 4, 3, 2 and 1. The measured binary uses the original Public source with the merged profile applied, native ARM64 musl Rust 1.90.0 and LLVM 20.1.8, optimization level 3 and stripped symbols. [Training patch](raw/build/training-only.patch) · [Training receipts](raw/training/) · [Merge record](raw/build/public-pgo/merge.log)

The measured executable is **35,407,208 bytes (33.77 MiB)**. Its SHA-256 is `908e07772d6bb4314f0f3462eaf460303af3a95cdc8f35f6871b8d240da14709`. Adding LLVM lookup diagnostics reproduced the identical executable. The library accepted nonzero counts in 697 product functions, with zero missing product names and zero mismatched product records. The binary crate accepted 155 product functions, with 251 missing names and four mismatches. [Build receipt](raw/build/public-pgo/provenance.json) · [Library evidence](raw/build/public-pgo/diagnostics-lib.json) · [Binary evidence](raw/build/public-pgo/diagnostics-bin.json)

The first six-node attempt stopped before sampling when guest `lk3` encountered an EDK2 ARM CPU exception during VM boot. Its replacement used six fresh guests and passed the workload and identity checks. The failed boot contributes zero observations. [Firmware console](raw/trials/six/public-pgo/round-01/20261205T190010.879628Z/lk3-serial.log) · [Accepted retry](raw/trials/six/public-pgo/round-01/20261205T190315.435186Z/attempt.json)
