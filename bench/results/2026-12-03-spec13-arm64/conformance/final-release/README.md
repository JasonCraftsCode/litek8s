# Kubernetes v1.37.3 release qualification

All three runs used source revision `0489493bb0c95c02f4c873862f5eea6c5361286b`. Each had three
fresh Linux nodes with crun and litek8s's built-in networking, DNS,
policy, and local storage. Every required case passed, with zero
failures, runtime skips, or missing cases. The runner selected 433
parallel cases and 29 serial cases, with seed 137003 and two parallel
workers.

| Run | Build | Passing | Elapsed |
| --- | --- | ---: | ---: |
| [ARM64 first run](arm64-first/summary.md) | Static musl PGO | 462/462 | 48m 07s |
| [ARM64 repeat](arm64-repeat/summary.md) | Static musl PGO | 462/462 | 47m 54s |
| [AMD64 under TCG](amd64-tcg/summary.md) | Static musl | 462/462 | 53m 17s |

The two ARM64 clusters ran on Apple silicon with HVF acceleration. The
AMD64 guests ran under QEMU TCG for functional coverage. Native KVM is
needed to repeat the historical 1-GiB performance benchmark.

[ARM64 executable record](arm64-release-sizes.txt) ·
[Paired ARM64 PGO benchmark](../../pgo-final-release/README.md) ·
[Matched stock and unchanged results](../matched-baseline/README.md)
