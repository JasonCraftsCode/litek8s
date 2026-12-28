# Linux server PGO with default node integrations

Both builds use source `3ca9ac3262e73af30bbed2a4c04b6adb9530850c`,
the [pinned musl image](../../../dev/release/rust-musl-image), Rust 1.100.1,
LLVM 23.1.5, size optimization (`s`) and one codegen unit. The controls
use the [previous profiles](../2026-12-27-cgu-pgo/README.md) and their
matching role maps on that same source. The refreshed builds use the
[new training procedure](../../PGO.md#what-runs). Each case gets its own
kubelet and node directories. Only the image cache carries over.

The workload verifies the effective CSI, DRA and device plugin capabilities
on every node before training. No external drivers are needed to exercise
discovery and registration at startup. These measurements cover the cost
of enabling the integrations without drivers. They do not estimate the
cost of installed plugins. The shim remains unprofiled. The separately
qualified Dragonball launcher is unchanged.

## ARM64

All [training cases](arm64/training.json) passed, including 2,332 Service
requests without errors. The [role map counts](arm64/integrations.json)
include the shared registry watcher and device registration listener in all
four server roles. The [native release](arm64/receipt.json) and the
[compiler replay](arm64/replay.sha256) matched byte for byte. LLVM
accepted nonzero counts in the [library](arm64/diagnostic-lib.json)
and [executable](arm64/diagnostic-bin.json). Control-flow mismatch warnings
fell from 121 with the previous profile to [one](arm64/mismatch.txt)
in the training-only [shutdown path](../../../src/main.rs#L50).

### Paired comparison

The [individual runs](arm64/comparison.json) used Apple Silicon HVF and
the bundled VM shape with one CPU, 512 MiB of memory and separate 8 GiB
OS and data disks per node. Each row shows the median of three runs per
build in control, refreshed, refreshed, control, control, refreshed order.
The follower repeat reversed that order on fresh guests. The idle sample
lasted 15 seconds after 8 seconds of settling. Each API trial included
1,000 paced Pod LISTs for latency and a separate 5,000-request batch.

| Role | Idle PSS, KiB, old → new | LIST/s, old → new | CPU µs/LIST, old → new | p99 ms, old → new |
| --- | ---: | ---: | ---: | ---: |
| Worker | 14,144 → 8,960 | — | — | — |
| Follower | 20,108 → 13,236 | 938 → 881 | 171.6 → 189.9 | 4.26 → 2.62 |
| Follower repeat | 20,072 → 13,496 | 1,006 → 1,007 | 157.6 → 161.9 | 4.86 → 3.59 |
| Single node | 24,408 → 18,624 | 8,038 → 8,028 | 39.2 → 41.6 | 0.98 → 0.99 |
| Leader | 27,120 → 20,720 | 1,632 → 1,638 | 158.1 → 158.4 | 1.89 → 1.76 |

Idle memory decreased on every role. Single-node CPU per LIST increased
6.1%. A compiler and unrelated guests were active during part of the
first follower series. The repeat had other VM activity but no compiler
in the five-second host samples. The throughput drop did not repeat.
Treat the short CPU and latency measurements as descriptive.

The runs completed 11,475 ordinary Service requests with zero errors.
The first leader attempt stopped because the probe log was shorter after
restart and the reader skipped the entire replacement log. That attempt
is excluded. All six reruns verified new timestamped replies from every
backend on both routes. The probe restarted in all six. Its replacement
logs contained three errors in 189 requests across the recovery windows.
Those logs cannot measure traffic lost while the probe was down.

### Idle cost of defaults

The [ARM64 diagnostic](arm64/defaults.json) used the verified binary in
16 fresh single-node guests. Each settled for 15 seconds before a 30-second
idle sample. Three default/default pairs established a maximum observed
difference of 98 KiB. Across five alternating pairs the median difference
for defaults minus all-off was −248 KiB of core PSS. The separate medians
were −320 KiB of file-backed PSS and +54 KiB of anonymous PSS.

The median CPU difference was +0.027 percentage points of one core, inside
the 0.037-point control variation. This is too noisy to judge the
0.02-point CPU target. A separate pair used a 60-second settling period
and a 300-second measurement with 11 samples per guest. All-off used
14,376 KiB and 0.0705% of one core. Defaults used 13,876 KiB and 0.0424%.
The memory result repeated. The CPU difference changed sign.

## AMD64

The [six training cases](amd64/training.json) verified 11 node observations
and 2,472 successful Service requests. The first nested guest did not export
its profile. The successful run started with new guests and allowed the
helper one CPU during counter export after the workload. The verified
guest service contributed to the five-role merge. See the
[training method](amd64/method.txt), [release receipt](amd64/receipt.json)
and [compiler replay](amd64/replay.sha256). The compiler reported
[eight mismatches](amd64/mismatches.txt), down from 127, with no missing
function diagnostics. It accepted nonzero [counts](amd64/counts.json)
for the CSI registry scan, DRA and device registration listener.

The [idle comparison](amd64/idle.json) used a fresh Fedora KVM guest per
configuration with no Pods, drivers or client watches. Each guest settled
for 10 seconds before a 60-second measurement.

| Profile | All off, KiB | Defaults, KiB | Defaults minus off, KiB |
| --- | ---: | ---: | ---: |
| Previous | 20,292 | 23,280 | +2,988 |
| Retrained | 18,808 | 18,572 | −236 |

With defaults enabled, 4,700 KiB of the 4,708 KiB reduction was file-backed.
The [busy comparison](amd64/busy.json) measured idle PSS again after
namespace creation with cluster DNS enabled. The three-run medians were
28,928 KiB and 23,180 KiB. The runs completed 3,027 Service requests
without errors. Across three alternating pairs, median paired LIST throughput
rose 1.9%, CPU per LIST fell 2.2% and p99 latency fell 11.1%. Scaling was
variable. The median paired increase was 40 ms, including one pair with a
1.62 s increase. Other guests were active during these measurements.

## Interpretation

Both architectures exercised the startup paths missed by the old profiles.
The small negative deltas for enabling the integrations are specific to
these binary layouts. They do not imply that plugins generally save memory.
The short samples show that the earlier multi-MiB penalty did not recur.
Formal [Spec 18](../../../docs/specs/18-event-driven-reconciliation.md#pairing-and-evidence)
qualification requires repeated longer windows and adequate CPU precision.
