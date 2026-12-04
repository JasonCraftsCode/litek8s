# Matched ARM64 PGO release measurements

Three matched pairs compare the accepted pre-Spec 13 build at `5e3332fc`
with the source used for the Spec 13 and Spec 14 release at `0489493b`.
Both are static musl PGO builds with the five-role profile and the same
warmed application workload. The comparison ran while other release
fixtures were active. Host load was recorded before and after the trials.

Median idle PSS went from 23.27 to 25.57 MiB and sampled peak PSS went
from 25.97 to 28.02 MiB. Idle CPU was 0.041% and 0.040% of one core.
Median Pod LIST p99 was 0.759 and 0.758 ms. All 924 steady Service probes
passed. The release executable measured 46,359,488 bytes stripped and
67,906,472 bytes with symbols.

The earlier isolated Spec 13 comparison separates its resource changes
from the later Spec 14 integration. It includes in-process API
throughput as well as the matched real-Pod trials.

[Paired results](comparison.md) · [Resource figure](single-node.png) ·
[Trial checksums](SHA256SUMS) · [Spec 13 only](../pgo-spec13-release/README.md)
