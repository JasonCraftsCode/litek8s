# Spec 13 release PGO comparison on Linux ARM64

Three matched trials compared the pre-Spec 13 revision `5e3332fc` with
the Spec 13 release candidate `ba5fb2c5`. Both used static musl, a
five-role ARM64 PGO profile, and the same workload within each pair.
The comparison isolates the conformance changes before Spec 14.

Single-node idle PSS went from 23.17 to 24.16 MiB and sampled peak PSS
from 26.26 to 27.46 MiB. Idle CPU went from 0.038% to 0.050% of one
core, with overlapping ranges. Pod LIST p99 went from 1.413 to 0.510
ms, also with overlapping ranges. All steady Service probes passed.
[Real-Pod comparison](single/comparison.md) · [Resource figure](single-node.png)

The in-process API benchmark passed its paired performance gate.
Median GET throughput rose from 29,694 to 31,463 operations per second,
and its p99 fell from 2.005 to 1.797 ms. The full report records each
scenario, its observed range, and three paired deltas. [API comparison](api/comparison.md)

The candidate executable measured 44,852,016 bytes stripped and
66,028,608 bytes with symbols. The size record includes both binary
checksums and the merged profile checksum.
[Executable sizes](release-sizes.txt) · [Raw trial checksums](SHA256SUMS)
