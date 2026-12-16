# Linux PGO function ordering

**With the freshly trained ARM64 profile, ordering reduced median one-Pod
PSS by 2.29 MiB (11.9%).** All three pairs improved, by 2.21, 1.65
and 2.45 MiB respectively.

**With the checked-in ARM64 profile, the one-Pod memory result was inconclusive.**
The difference between medians was +36 KiB. Changes within the three pairs
were +192, +92 and −296 KiB. Idle service CPU also moved in both directions.
The earlier [2.44 MiB saving](../2026-12-15-spec16-pgo/README.md) used a
different compiler and a profile trained on that revision. These results
cannot separate the effect of compiler version from profile freshness.

| Server link | Empty PSS | One Ready Pod PSS | Peak PSS | Idle service CPU |
| --- | ---: | ---: | ---: | ---: |
| Rust 1.90 · PGO | 30.38 MiB | 32.65 MiB | 33.38 MiB | 0.157% |
| Rust 1.90 · PGO with function ordering | 30.16 MiB | 32.69 MiB | 33.39 MiB | 0.157% |
| Rust 1.99 · PGO | 17.79 MiB | 19.27 MiB | 19.72 MiB | 0.177% |
| Rust 1.99 · PGO with function ordering | 16.07 MiB | 16.98 MiB | 17.47 MiB | 0.183% |

Each value is the median across three fresh guests. PSS covers the server
with its in-process node agent. CPU covers the service as a percentage of
one vCPU. The measurements also record monitor PSS separately.
All twelve guests completed the 120-request workload and teardown. No sampled
service cgroup recorded an OOM kill.

## Fresh profile replay

A second comparison used Rust 1.99.0 and the candidate's
[single-node profile](../2026-12-15-spec16-pgo/refreshed/profile-info.json).
The unordered control reproduced the previous control's SHA-256. The linker
wrapper placed 6,511 surviving function sections. The earlier experiment
passed all 10,099 profile names to LLD, so its ordered executable differed.
The new ordered binary was measured directly in three more pairs using the
same sampling procedure. The single-node profile has limited role coverage.
The checked-in multi-role profiles remain in place.

[Fresh build identities](fresh/builds.json) · [Measurements](fresh/measurements.csv) · [Samples](fresh/samples.tar.gz)

## Release profile builds and verification

The application sources were at `49bb9608` with the build changes in
`8f8b7133`. Rust 1.90.0, LLVM 20.1.8 and Zig 0.15.2 cross-compiled the
static musl binaries on an Apple M4 Max. Both variants used the default
features, release optimization, symbol stripping, `LITEK8S_RELEASE=1`,
the checksum-verified server profiles and the same Rust LLD. The independent
monitor was byte-identical in each architecture's pair.

| Linux target | Nonzero profile names | Exact section matches | Functions placed and verified |
| --- | ---: | ---: | ---: |
| ARM64 | 15,850 | 533 | 3,239 |
| AMD64 | 16,802 | 560 | 3,586 |

Unused and inlined functions may have no separate section. The
[ordering procedure](../../PGO.md#function-ordering) can also match
a legacy Rust path with a changed hash when only one implementation
survives. The final linker maps showed every requested function in order.
Replaying each LLD reproduction archive with and without the order file
reproduced the respective binaries byte for byte.

In an emulated AMD64 Ubuntu guest, the ordered server started, accepted
25 Secret writes and returned every UID and value after restart. AMD64
emulation was used only for functional checks.

The [ARM64 sampling procedure](../2026-12-15-spec16-pgo/method.md#sampling)
used the same [pinned inputs](../2026-12-15-spec16-pgo/fixture.sha256)
and copied harness as the previous experiment. Each QEMU/HVF guest had
one vCPU, 512 MiB RAM, no swap and two 8 GiB disks. Pairs started five
seconds apart, reversing launch order for pair two. The installed and
running executable hashes and the monitor hash were checked in every
guest. The native Alpine release jobs and multi-role performance
qualification remain separate.

[Build identities](builds.json) · [Trial measurements](measurements.csv) · [Samples and identities](samples.tar.gz)
