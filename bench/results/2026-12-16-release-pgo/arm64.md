# ARM64 release measurements

All three builds use source revision `9ebdf6568cf34ffb8278af53d316d5a6f89ed405`,
the release flags and profile-guided function ordering. Each column is the
median of three runs. Memory is proportional set size (PSS) in MiB, which
apportions shared pages across the processes mapping them.

| Process | 1.90.0 previous profile | 1.90.0 retrained | 1.100.1 retrained |
|---|---:|---:|---:|
| One monitor | 0.625 | 0.629 | 0.566 |
| Eight monitors combined | 1.148 | 1.152 | 0.953 |
| Worker idle / peak | 23.65 / 28.65 | 16.71 / 18.07 | 15.64 / 17.16 |
| Raft follower idle / peak | 35.06 / 40.14 | 23.86 / 27.39 | 22.13 / 25.71 |
| Single node idle / peak | 35.88 / 42.55 | 26.50 / 30.88 | 25.29 / 29.18 |
| Raft leader idle / peak | 40.77 / 46.60 | 30.35 / 34.96 | 28.51 / 32.74 |
| Stripped server on disk | 52.02 | 45.79 | 44.44 |

The largest reduction came from refreshing the stale profile on Rust
1.90.0. Using Rust 1.100.1 with its own training reduced peak server
PSS by a further 5.0–6.3%. The change includes LLVM, Alpine dependencies,
the stock shim and a separate training run. The comparison measures
these release configurations together.

[Per-trial measurements](roles.csv) · [Fresh compiler comparison with ranges](compiler.md) ·
[Server and monitor hashes](executables.sha256)

## Reliability and CPU

| Build | Normal probe errors | Failover probe errors | Median time to write after leader loss |
|---|---:|---:|---:|
| 1.90.0 previous | 1 / 1,849 | 5 / 380 | 4.90 s |
| 1.90.0 retrained | 0 / 1,854 | 4 / 368 | 5.46 s |
| 1.100.1 retrained | 0 / 1,862 | 5 / 367 | 5.19 s |

All nine forced leader crashes preserved the acknowledged ConfigMap,
allowed a write through another voter, resumed the watch and recovered
the restarted node. The probes show brief interruptions during crash
recovery on every build. This test kills the leader outright. It does
not measure a planned handoff.

The leader's 15-second idle CPU medians were 0.246%, 0.326% and 0.485%
of one core. Individual results for the new build ranged from 0.216%
to 0.501%. The new build's peak leader cgroup median was 33.62 MiB,
up from 32.59 MiB on the retrained 1.90.0 build and down from 47.07 MiB
on the previous profile. Cgroup totals can change with page-cache
ownership. Guest available memory was within 1 MiB across all three
leader medians.

A [longer CPU check](leader-idle.json) measured three 90-second idle
intervals per build, rotating all builds across three HA clusters. It
checked leadership at both ends of each interval. Median CPU use was
0.498% (0.358–0.518%) on the previous profile, 0.419% (0.415–0.465%)
on retrained Rust 1.90.0 and 0.436% (0.426–0.439%) on Rust 1.100.1.
The longer intervals show a smaller difference of 0.017 percentage
points between the retrained builds, with overlapping ranges.

## Fresh single-node guests

A separate `bench/run.sh kube-crun` resource trial started nine fresh
guests. A local harness checked the expected build and shim hashes
directly on the guests, including the live process, and used the cached
[fixture](fixture.sha256). It measured empty and one-Pod idle periods
for 15 seconds each, then sampled the peak over 24 seconds. All nine
trials completed with stable process identities and zero service OOM kills.

| Metric | 1.90.0 previous | 1.90.0 retrained | 1.100.1 retrained |
|---|---:|---:|---:|
| Empty PSS (MiB) | 30.68 | 21.18 | 19.79 |
| One-Pod idle PSS (MiB) | 33.32 | 22.78 | 20.66 |
| Peak PSS (MiB) | 33.96 | 23.31 | 21.22 |
| Peak service cgroup (MiB) | 10.78 | 9.30 | 7.53 |
| Median available guest memory during peak (MiB) | 302.96 | 303.34 | 303.20 |
| One-Pod idle CPU (% of one core) | 0.191 | 0.200 | 0.189 |

The reduction in charged memory is smaller than the drop in process PSS.
Available guest memory barely moved. Do not treat the PSS difference as
additional capacity for Pods.

[Trial measurements](small-host.csv) · [Medians and ranges](summary.json).
The files label the three columns `stock`, `base` and `head`, respectively.

## Method

The host was an Apple M4 Max running QEMU 11.1.1 with HVF. Each measured
Ubuntu 24.04 ARM64 guest used kernel 6.8.0-147-generic, crun 1.14.1,
one vCPU, 512 MiB RAM, two 8 GiB disks and no swap. Each role ran in
a separate warmed VM group, with groups running concurrently. The
[runner](../../pgo-run.sh) used separate ports, cached runtime packages
and kubectl, recorded guest MemAvailable and checked the running
executable hash against each staged binary. All builds used the same
readiness polling interval. Per-role order rotated from stock/base/head
to head/stock/base to base/head/stock. Compilation stopped before sampling.
Three trials show the range on this host and cannot establish small
changes in latency or CPU reliably.

The server and shim were built natively at `/work` on Alpine. The previous
control used the original ARM64 profile with SHA-256
`6a5cff9bbe91f3cc20c6a3e745af60537051c222dbc30457e778a4eb4c86d937`.
The new Rust 1.90.0 control used
`6885f9994a8956ec04d8f88c0966a0cf3a480baf51451aeb72e7f3271c187c6d`.
Both used LLVM 20.1.8 and the image
`rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26`.

Each fresh training run used three guests with two vCPUs and 1,536 MiB
RAM each. The measured process alone was instrumented. Both runs used
the same uninstrumented Rust 1.90.0 peers and supporting executables.
Each server workload verified admission policy mutation, in-place resize
and HPA scale-up. [Training evidence](training.json) includes the four
server roles and the separate eight-monitor exercise. Monitor counters
were excluded from the server profiles. See the [training procedure](../../PGO.md).

## LLVM verification

The ordered binary and its diagnostic replay had the same SHA-256.
The [build record](qualification/provenance.txt) identifies the exact
compiler, profile and merge weights. The [verification receipt](qualification/receipt.json)
uses a [nonzero block count](qualification/diagnostic-lib.txt) from
`crun::logs::Filter::render`. The [binary probe](qualification/diagnostic-bin.txt)
covers `node_agent_with_integrations`.

The replay passed the following LLVM options through `-Cllvm-args`
only for the two litek8s product crates using the release profile.

```text
-pgo-warn-missing-function
-no-pgo-warn-mismatch=false
-no-pgo-warn-mismatch-comdat-weak=false
-pgo-view-counts=text
```

For a single function, add `-view-bfi-func-name=<mangled symbol>` using
the first line of the corresponding probe. The binary probe used that
filter to avoid interleaved output from concurrent code generation.
The [library](qualification/diagnostic-lib.json) and
[binary](qualification/diagnostic-bin.json) counts include lookups
for generic code generated in each crate. A missing lookup means no
profile record had that name. A mismatch means LLVM discarded a record
because the function's control flow differed. The discarded-count upper
bounds cannot be interpreted as memory costs or lost requests.
