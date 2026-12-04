# Spec 14 paired performance on ARM64

The baseline is `48377ee33c58d59c224f1d99e50f3f8b2242072d` and the
candidate code is `8d986f010f2ec3814fbc333770cf3de9f1f9f098`.

- The [repeat API report](api/clean/report.md) and six JSON results come
  from `bench/perf-compare.sh --pairs 3` on the macOS host using Rust 1.99.
  The [clean checkout](api/clean/metadata.txt) was `fe1b0305`, which uses
  the same application code. No scenario exceeded the 20% regression
  threshold in every pair. Median write-to-watch p99 decreased from 0.169
  to 0.158 ms. The [first API report](api/report.md) is also retained.
  Both runs recorded host load warnings, with [lower load on the
  repeat](api/clean/host-load.txt).
- The [Linux workload report](pgo/report.md) and six JSON results come from
  `bench/pgo-run.sh pair` on one Ubuntu 24.04 ARM64 guest with 2 GiB of RAM,
  two vCPUs and crun 1.14.1. Both [binaries](pgo/binaries.sha256) were
  stripped static musl releases built with Rust 1.99. There were zero
  Service request failures across 960 probes. The workload's median Pod
  LIST p99 increased from 0.653 to 1.425 ms.

See the [Spec 14 status](../../../docs/specs/14-security-status.md) for
the functional runs and the targeted authorization, TLS and audit timings.
