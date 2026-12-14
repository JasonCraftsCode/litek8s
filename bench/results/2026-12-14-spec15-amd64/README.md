# Spec 15 Linux amd64 measurements

## Default crun path

This comparison isolates the cost of including the microVM code in the node
binary with the feature disabled. Both builds used Rust 1.90.0, the same
x86_64 Linux musl cross-toolchain, release flags and stripping, without PGO.
The candidate predates the 192 MiB guest minimum and dedicated placement
changes. These numbers describe that snapshot only.

| Input | SHA-256 |
| --- | --- |
| Main at `b5e937825748b876a72840dc6d8d3d56b3f7fd48` | `8488cc61a74aa86b88b355f9e34f74d48a3cc75443a55fa3e2e31b96f96b47b0` |
| Candidate source manifest | `df99a1e70cd1fed1d0484514e268fd4feedd78f8fccdb86b55c0c4379470f649` |
| Candidate binary | `df450a149a73171bc67f21f29437ef1660473b86212485f9574c2eb9bce8991e` |

The KVM node ran Ubuntu 24.04.5 with kernel `6.8.0-147-generic` and crun
1.14.1 on an Intel Xeon E5-2697 v3 host. It had one vCPU, 512 MiB RAM
(469,204 KiB MemTotal), separate 8 GiB system and data disks, and no swap.
The [workload](../../node/microvm_pgo.py) used a warm image cache, a 128 MiB
container limit, one replica, and a rolling update with one surge replica.
An initial setup attempt failed because the node lacked a Service route.
All measured runs used the same temporary route on the disposable node.
Network isolation prevented cold pulls. No VMM started in any measured run.

Three runs per executable alternated between builds. Times to Ready were
514, 483, 408 ms on main and 562, 385, 393 ms on the candidate. With three
observations the empirical p95 is the maximum. The samples do not establish
a consistent change in startup time.

| Metric | Main | Candidate | Change |
| --- | ---: | ---: | ---: |
| Stripped executable, bytes | 60,421,776 | 62,799,104 | +2,377,328 |
| Idle PSS, KiB | 43,286 | 44,796 | +1,510 |
| Idle file-backed PSS, KiB | 34,958 | 36,510 | +1,552 |
| Idle anonymous PSS, KiB | 8,316 | 8,304 | −12 |
| Loaded PSS, KiB | 44,214 | 45,724 | +1,510 |
| Loaded file-backed PSS, KiB | 35,878 | 37,434 | +1,556 |
| Loaded anonymous PSS, KiB | 8,324 | 8,308 | −16 |
| Idle agent working set, KiB | 57,716 | 58,592 | +876 |
| Loaded agent working set, KiB | 58,776 | 59,612 | +836 |
| Idle agent CPU, % of one core | 0.167 | 0.158 | −0.009 pp |
| Ready p50, ms | 483 | 393 | −90 |
| Ready p95, ms | 514 | 562 | +48 |
| Median rollout, ms | 9,812 | 9,798 | −14 |
| Service errors / requests | 0 / 145 | 0 / 144 | 0 errors |

One exploratory three-replica pair produced idle PSS of 43,373 and
44,935 KiB, loaded PSS of 44,297 and 45,799 KiB, and rollout durations of
18,134 and 18,123 ms respectively. Both arms served 89 requests without
errors. All eight measured trials maintained the required Ready count
and surge bounds.

## Dedicated placement and cross-node networking

The next stock build added a minimum of 192 MiB of guest RAM and 64 MiB
for the host helper. Its source manifest SHA-256 was
`e416457ee0d21de8f0546a03ee84c02f9b4260c139a935fc18072668efc776de`
and the release archive SHA-256 was
`edf584c2d0c689c59f81a1a9db19e57b4ff36f137c1dda467383c78003979bcc`.
This run predates shared workload cgroup enforcement and the final Pod
update checks.

On the one-vCPU, 512 MiB nested KVM node, all five checks in the
[capacity run](../../spec15-dedicated.sh) passed in 61.065 s. The first
guest reached Ready in 14 s. The second Pod stayed unscheduled with
`Insufficient memory` until deletion of the first. It reached Ready
14.47 s after scheduling. Available memory bottomed out at 72,276 KiB.
No OOM kill occurred. These are single observations. A rollout requiring
a second dedicated VM needs a larger node or another eligible worker.

On two separate workers of the same size, the
[overlay run](../../spec15-overlay.sh) passed all seven checks, including
WireGuard traffic, Service DNS, policy enforcement, stable guest identities
and teardown. All four Pods stayed Ready without restarts.

## Six-role profile training

For the first candidate in the default crun comparison, the instrumented
build had SHA-256
`ef1f703c32d33b56c898ef3bfce389a4d0c71caf06bbe594a5b4c82d653ec358`.
The guest workload ran on nested KVM with a 512 MiB workload limit,
a warm image cache and zero pulls. The helper exited cleanly. The five core
roles used three 512 MiB nodes and completed 2,589 Service requests without
errors. LLVM 20.1.8 validated 13 profiles with matching layouts. The
[merge procedure](../../PGO.md) used the same five core inputs in both
arms and added the guest with normalized weight 9 in the six-role arm.

| Artifact | SHA-256 |
| --- | --- |
| Five-role profile | `1d5983aa4cc72f2f2caec38b4c00845507334f3598aa4285f902ec985d4efeb8` |
| Six-role profile | `73b862abb83803a2f3bbdb8a318d925ed461749d9af53bb8314c72278973a79e` |
| Unstripped six-role optimized binary | `ace3826061f96ae65789a176dd9dbdc853c9e810704a7cc675a625a177a4a328` |

Rust 1.90.0 reapplied the six-role profile without profile mismatch warnings.
This records training and compilation only. The 76,609,288-byte unstripped
executable is unsuitable for a size comparison with the stripped stock builds.

## Shared workload limit build

The stock package with aggregate guest cgroup limits uses source manifest
`af5d5c1bb1a2183bdb5a49e6df8e2d7fdce2a00d8a553861bf0b425360172c01`
and release archive
`fd63a7697504b87ef9670417c8cb7431a03049b672b584dbc788166a3b1939fb`.
The archive occupies 73,154,558 bytes. The stripped host executable occupies
62,678,496 bytes, the helper 15,647,376 bytes and the five guest files
107,221,863 bytes. The guest files include the same executable in the
read-only root image. These are logical file sizes before installation.

## Repository benchmark on the default runtime

The unmodified `bench/run.sh kube-crun` ran once on main and once on the
first candidate above, in that order, on separate one-vCPU, 512 MiB
Ubuntu guests. Each had separate 8 GiB system and data disks and crun
1.14.1-1. Other VMs were active on the Fedora host. Both runs passed.
Settled samples at the beginning of the 300-second idle windows were as
follows. The disk figures describe the default installation tested by
the benchmark. They exclude the optional guest assets and VMM.

| Metric | Main | Candidate | Difference |
| --- | ---: | ---: | ---: |
| Idle orchestrator PSS, MiB | 35.43 | 36.23 | +0.80 |
| Five-workload orchestrator PSS, MiB | 42.74 | 44.34 | +1.60 |
| Idle Service cgroup, KiB | 6,984 | 7,012 | +28 |
| Five-workload Service cgroup, KiB | 91,592 | 91,628 | +36 |
| Idle orchestrator CPU | 0.091% | 0.106% | +0.015 pp |
| Five-workload orchestrator CPU | 0.337% | 0.336% | −0.001 pp |
| Installed disk footprint, KiB | 69,408 | 71,748 | +2,340 |
| State, bytes | 1,464,427 | 1,470,791 | +6,364 |
| Median time to Ready, ms | 283 | 231 | −52 |

Ready samples in milliseconds were 285, 283, 237, 329 and 278 on main
and 249, 225, 273, 222 and 231 on the candidate. At the end of the
five-workload window, PSS was 1,643 KiB higher on the candidate and
available guest memory was 64 KiB higher. This single pair cannot
distinguish timing changes from host variation.

## Matched guest training experiment

This experiment used source manifest
`8d13198fa419ce2bd840d3eb48890c7e3fdbe9059cc8c7b9c8603aa8f6836b28`
based on `b5e937825748b876a72840dc6d8d3d56b3f7fd48`, Rust 1.90.0 and
LLVM 20.1.8. It predates the final shared cgroup, cancellation and
lifecycle changes. The six-role arm includes a clean guest shutdown and
the same five core workloads as the baseline. All 13 raw profiles were
validated. The two builds used the same VMM, kernel and initrd.

| Build | Five roles | Six roles |
| --- | --- | --- |
| Profile SHA-256 | `70a372907ac38517a9a4f2440d4d6ecb6f29e352b778ccc5a2ffa71dea7b3ed7` | `adf3ebbded1f5d5ba56b72d92564bb7e4ffb24e586a3d6a5f14e3c920e27db22` |
| Executable SHA-256 | `3aa7801c66d6cdb658c4e63af3ad6d930fde6b65fd5ec8bccab0b70d3242f19a` | `920c2f2bbd70230b0bfe33decb41c0d39c174224b6cf10a62a1b6108e5116b50` |
| Executable bytes | 80,331,176 | 76,300,432 |
| Executable, helper and boot asset bytes | 220,853,151 | 212,790,919 |

Three pairs per scenario yielded 72 accepted trials, 120 clean guest
exits and 15,324 successful Service requests with zero errors. Eight
trials with different guest memory totals were retained separately and
rerun. Times below are medians in seconds. Ready uses each trial's p50.
Concurrent work on the Fedora KVM host affected timing.

| Runtime | Cache | Pods | Ready 5 | Ready 6 | Rollout 5 | Rollout 6 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| crun | Warm | 1 | 0.43 | 0.41 | 9.82 | 9.79 |
| crun | Cold | 1 | 0.66 | 0.83 | 9.81 | 9.94 |
| crun | Warm | 3 | 0.97 | 0.82 | 18.35 | 18.22 |
| crun | Cold | 3 | 1.07 | 0.88 | 18.36 | 18.31 |
| Dedicated | Warm | 1 | 39.85 | 36.27 | 60.51 | 48.97 |
| Dedicated | Cold | 1 | 50.53 | 36.31 | 68.16 | 49.29 |
| Dedicated | Warm | 3 | 121.59 | 91.47 | 225.66 | 169.28 |
| Dedicated | Cold | 3 | 126.52 | 93.80 | 211.07 | 176.85 |
| Shared | Warm | 1 | 13.53 | 12.71 | 12.22 | 11.78 |
| Shared | Cold | 1 | 14.83 | 12.98 | 11.76 | 11.55 |
| Shared | Warm | 3 | 16.56 | 14.66 | 33.62 | 33.58 |
| Shared | Cold | 3 | 16.37 | 14.89 | 34.43 | 33.83 |

Three-Pod measurements below use the six-role build. Memory is the sum
of agent and runtime cgroup working sets in MiB. Idle and loaded peaks
are medians. Surge is the worst sampled rollout with four active Pods.
CPU is combined idle consumption as a percentage of one core.

| Runtime | Cache | Ready p95, s | Idle CPU | Idle | Loaded | Surge |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| crun | Warm | 0.817 | 0.55% | 18.31 | 18.36 | 27.07 |
| crun | Cold | 0.884 | 0.56% | 18.32 | 18.37 | 26.67 |
| Dedicated | Warm | 95.156 | 10.98% | 595.47 | 595.52 | 792.16 |
| Dedicated | Cold | 96.719 | 11.55% | 595.02 | 595.07 | 791.71 |
| Shared | Warm | 15.281 | 12.21% | 255.82 | 256.93 | 265.91 |
| Shared | Cold | 15.717 | 12.41% | 255.57 | 256.61 | 264.27 |

Warm three-Pod PSS in KiB is shown as total / anonymous / file-backed.
Guest totals cover both litek8s processes in each distinct VM. Medians
are calculated independently. Guest pages are already charged to the host
runtime cgroup.

| Runtime | Host idle | Host loaded | Guest idle | Guest loaded |
| --- | --- | --- | --- | --- |
| crun | 49230 / 10496 / 38734 | 50462 / 10512 / 39950 | — | — |
| Dedicated | 52224 / 10808 / 41472 | 53484 / 10796 / 42688 | 43873 / 5336 / 38537 | 45821 / 5396 / 40429 |
| Shared | 52284 / 10620 / 41664 | 53712 / 10640 / 43072 | 13939 / 1816 / 12123 | 14619 / 1828 / 12791 |

Shared used 56.9% less loaded memory than dedicated at three Pods.
At one Pod, shared used more steady memory. The four-Pod rollout used
all 512 MiB of the group's configured memory limits.

These are experimental comparisons. The warm cache used an imported
archive and the cold cache used a registry with a different manifest.
The cold runner verified three registry transfers per trial because
the agent emitted no Pulling event. Each paired comparison passed its
report checks. The cross-cache release gate requires one manifest across
the matrix and direct proof of an empty cold store before deployment.

## Small-host recovery

A later stock build with source manifest
`eff508c087e6280541738eed7c7c16e9d67ccb3f37b141fade2a76a1c6e00551`
passed six capacity and interrupted-boot checks and ten shared checks
on separate one-vCPU, 512 MiB nodes without auxiliary watches. The
frozen guest was removed in two seconds against a 60-second budget.
Minimum sampled available memory was 96,696 KiB during capacity testing
and 81,808 KiB in shared mode. Neither run recorded an OOM kill.
All 34 surge probes succeeded. Both the original and replacement shared
guests reported an effective 350m CPU and 96 MiB workload-pool limit.
An earlier shared run with additional watches had two global OOM kills.
The cause of those kills remains unconfirmed.

## Dedicated lifecycle and installation

The [expanded workflow](../../spec15-dedicated.sh) passed 29 of 29 checks
in 271.5 seconds on a disposable one-vCPU, 1,536 MiB Ubuntu 24.04.5 node
with nested KVM. Release archive SHA-256 was
`b3b2c8efe1cf763ff506e52ff3447933a55e935c31106537ad41ecd2310e3ac3`.
Both Pods reached Ready in 24 seconds. The in-place image update retained
the sandbox, replaced the container and logged start, stop and start in
order. The guest workload exceeded its own memory limit, exited with
code 137 and recovered in the same VM. No node or VMM OOM kills were
observed. Two volume unmounts reported EBUSY during cleanup. The teardown
checks passed. Interrupted boot cleanup took 2.084 seconds.

The run covered dropped launch replies, agent restart, guest loss,
projections, read-only host mount flags, authenticated registry access,
offline cache reuse, API and LoadBalancer traffic, logs, exec, attach,
port forwarding, and four workload controllers. The bundled guest passed
the memory subPath and loopback cases that failed on the
[Kata reference](../../SPEC15-KATA.md).

A separate SSH installation on a 512 MiB node verified that an upgrade
with unchanged flags replaced the running executable. Reinstalling the
same package preserved the service PID and all seven installed inodes.
The local PV marker and PV and PVC UIDs survived replacement, drain and
disable. The fixture retried its first log read and terminated its owned
outer QEMU process when shutdown exceeded 50 seconds.

The bundled RuntimeClass diagnostic passed all five selected conformance
cases. Across ten diagnostic cases, seven passed, two skipped and one
timed out waiting for the upstream fixture's `test-handler`. The bundled
runtime does not provide that handler. A separate workload verified a
real KVM descriptor and an independent guest boot ID.

## Configuration after these measurements

The current minimum is 256 MiB of guest RAM and 320 MiB of total host
reservation. The guest size is fixed at boot. New microVM fixtures use
at least 2 GiB per node. The capacity test now reserves memory with a
process Pod to leave 480 MiB schedulable. The historical measurements
above retain their original node sizes and guest settings. They do not
measure the effect of increasing the minimum.

## Default bundled profile

The pinned Kubernetes v1.37.3 suite ran with the bundled crun runtime
on three disposable one-vCPU, 512 MiB nodes. All 433 parallel and 29
serial cases passed in 5,202 seconds. Both JUnit inventories matched the
selection with zero missing and zero skipped. No microVMs ran. This
result applies to source manifest
`3847392e87de79f19960ea9e53f430da3c9a1424b971e0949fbdd23b6f4622d2`
and executable
`a5f6962bbe94b972964ff3bb9950b895435b142623cbdb2c910aaf4be6248f8c`.

On the same node geometry, the separate compatibility corpus passed
102 of 133 cases. The kernel killed the control plane under memory
pressure during the Helm tier. A separate retry of the 27 cases that
lost their connection passed 23. HAProxy, Redis Operator and Jellyfin
timed out. The control plane ran out of memory again during Argo CD.
The two runs are reported separately.

On fresh single-node Ubuntu amd64 fixtures with four CPUs, 8 GiB RAM,
64 GiB disk and a schedulable control plane running crun, all eight
focused cases passed in 4m47s. A separate uninterrupted run of the
unmodified corpus passed **133/133** in 26m16s with the same candidate.
Neither run recorded an OOM kill or API restart. These runs used a
verified mirror with upstream fallback. They establish single-node
functional compatibility. The smaller multi-node corpus remains
unqualified. Missing Pod events prevent attributing every earlier
readiness timeout to memory pressure.

## Applying a profile trained on an earlier snapshot

The first native AMD64 release build used Rust 1.90.0 and LLVM 20.1.8,
the pinned Alpine image, and a six-role profile from 13 raw profiles.
The training source differed from the release source. LLVM emitted 5,488
hash-mismatch warnings, including 1,094 with a positive upper bound on
discarded counts. An archive check found 16 differences in extracted
symlink modes on Linux. All 3,429 entries matched after accounting for
the platform's symlink mode.

| Input | SHA-256 |
| --- | --- |
| Training snapshot | `af5d5c1bb1a2183bdb5a49e6df8e2d7fdce2a00d8a553861bf0b425360172c01` |
| Release snapshot | `6024132d79c5c737597d1fb4ae81f77170701a639b7c8fccd090b077a4576d7a` |
| Six-role profile | `6680097483ecc8bb20a4ac4c9e8eba251745726226d8a5f64b8fa1e995227896` |
| Stripped static binary | `ab1c219df11e2af854ce059292afa1b172e95fa12e9e20e2b9d5a018f10baf18` |

The repository kube-crun benchmark used a one-vCPU, 512 MiB Ubuntu
guest with two 8 GiB disks and no swap. The main samples are from the
earlier stock comparison. Host load and build toolchains differed. One
run per binary cannot isolate the effect of PGO.

| Metric | Main | Earlier profile applied | Change |
| --- | ---: | ---: | ---: |
| Idle PSS (KiB) | 36,280 | 33,100 | −3,180 |
| Five-Pod PSS (KiB) | 43,766 | 50,796 | +7,030 |
| Five-Pod available memory (KiB) | 291,040 | 282,360 | −8,680 |
| Idle orchestrator CPU | 0.091% | 0.129% | +0.038 pp |
| Five-Pod orchestrator CPU | 0.337% | 0.465% | +0.128 pp |
| Median Ready (ms) | 283 | 317 | +34 |
| Binary (KiB) | 59,005 | 59,745 | +740 |
| Installed disk (KiB) | 69,408 | 70,340 | +932 |

At the start of the five-workload window the server used 40,951 KiB
on main and 40,788 KiB on the candidate. The five shims used 2,815 KiB
and 10,008 KiB respectively. Both shim totals stayed unchanged across
the 300-second sample. Per-mapping data was unavailable. The warnings
included the shim entry point and log rendering. The discarded-count
upper bound was 2,485,029,103 of 32,906,784,527 weighted counts (7.55%).
That fraction describes profile coverage and cannot quantify performance
loss. This motivated fresh training on the release snapshot.

## Matched native release comparison

The [density check](../../spec15-density.py) passed on the 2 GiB nodes.
At three Pods, shared mode used **61.7% less loaded working set** than
dedicated mode with guest PGO. At one warm Pod, dedicated used less
(203.25 versus 212.82 MiB). The largest shared rollout reached 234.23 MiB
against the 1,536 MiB agent and runtime budget. All 12 paired reports
passed. Across 72 trials there were 9,316 successful rollout requests,
zero errors and 120 clean VMM exits.

This comparison used native Alpine builds of the same snapshot before
the guest minimum increased. The base was `b5e93782`. Both profiles used
the same core training data. The six-role build added the guest workload.
LLVM reported 4,439 control-flow mismatches per build, including 595 and
646 respectively with potentially discarded nonzero counts.

Fresh Ubuntu 24.04 nodes ran kernel 6.8.0-147-generic on nested KVM with
one vCPU, 2 GiB, two 8 GiB disks and no swap. The shared group had 1000m
CPU and 512 MiB capacity. Each Pod requested 25m and 24 MiB and had a
128 MiB memory limit. Warm runs pre-pulled from the local registry.
Cold runs started with an empty store and verified the downloaded image.
The cache modes used the same manifest. Four boots with different
available RAM were replaced before measurement. The Fedora host ran
up to eight trials concurrently.

### Time to Ready and rollout

Seconds, five roles → six roles. Each value is the median of three
independent boots per arm, ordered 5, 6, 6, 5, 5, 6. Rollout runs from
template update to steady availability, with one surge and zero unavailable.
Single-Pod dedicated readiness improved by 28.8% warm and 21.4% cold.
All four three-Pod VM rollouts slowed, by up to 23.7%. Host contention
and the small sample limit timing conclusions.

| Runtime | Cache | Pods | Ready p50 | Ready p95 | Rollout |
| --- | --- | ---: | ---: | ---: | ---: |
| crun | Warm | 1 | 0.63 → 0.65 | 0.63 → 0.65 | 9.70 → 9.73 |
| crun | Cold | 1 | 0.63 → 0.63 | 0.63 → 0.63 | 9.69 → 9.67 |
| crun | Warm | 3 | 0.81 → 0.83 | 0.81 → 0.83 | 18.24 → 18.16 |
| crun | Cold | 3 | 0.84 → 0.80 | 0.84 → 0.80 | 18.18 → 18.13 |
| Dedicated | Warm | 1 | 18.61 → 13.25 | 18.61 → 13.25 | 29.94 → 31.13 |
| Dedicated | Cold | 1 | 17.75 → 13.96 | 17.75 → 13.96 | 29.04 → 31.39 |
| Dedicated | Warm | 3 | 32.98 → 35.94 | 34.06 → 35.94 | 77.81 → 83.64 |
| Dedicated | Cold | 3 | 33.92 → 33.85 | 34.84 → 35.02 | 79.16 → 97.93 |
| Shared | Warm | 1 | 14.27 → 13.91 | 14.27 → 13.91 | 12.81 → 11.65 |
| Shared | Cold | 1 | 15.05 → 12.65 | 15.05 → 12.65 | 12.76 → 11.58 |
| Shared | Warm | 3 | 17.49 → 17.54 | 17.49 → 17.54 | 34.61 → 37.30 |
| Shared | Cold | 3 | 16.99 → 18.20 | 17.78 → 18.23 | 34.34 → 38.06 |

### Three-Pod resources

Working set sums host agent and runtime cgroups after subtracting inactive
file pages. Loaded values are medians of per-run peaks. Idle CPU covers
15 seconds as a percentage of one core. Each cell shows five → six roles.

| Runtime | Cache | Loaded MiB | Worst rollout MiB | Idle CPU % |
| --- | --- | ---: | ---: | ---: |
| crun | Warm | 18.49 → 18.50 | 26.95 → 27.42 | 0.42 → 0.48 |
| crun | Cold | 18.44 → 18.44 | 27.36 → 27.33 | 0.45 → 0.48 |
| Dedicated | Warm | 590.82 → 587.70 | 786.57 → 779.57 | 11.64 → 15.21 |
| Dedicated | Cold | 590.76 → 587.57 | 785.64 → 782.48 | 10.94 → 13.24 |
| Shared | Warm | 227.99 → 225.08 | 235.55 → 234.02 | 15.93 → 15.44 |
| Shared | Cold | 227.66 → 225.29 | 235.55 → 234.23 | 13.59 → 15.89 |

PSS in MiB, total / file-backed / anonymous. Each component is a
separate median. Guest PSS includes supervisor and service processes
summed across distinct VMs. It is already represented in host working
set. Loaded PSS uses the sample at peak combined working set.

| Runtime and cache | Roles | Agent idle | Agent loaded | Guest idle | Guest loaded |
| --- | ---: | ---: | ---: | ---: | ---: |
| crun warm | 5 | 43.64/33.33/10.32 | 44.98/34.64/10.34 | — | — |
| crun warm | 6 | 43.89/33.56/10.32 | 45.31/34.97/10.34 | — | — |
| crun cold | 5 | 43.57/33.26/10.27 | 44.41/34.14/10.29 | — | — |
| crun cold | 6 | 44.02/33.78/10.24 | 44.84/34.59/10.25 | — | — |
| Dedicated warm | 5 | 47.36/36.88/10.48 | 48.41/37.88/10.53 | 43.51/38.15/5.36 | 44.77/39.36/5.41 |
| Dedicated warm | 6 | 47.45/36.94/10.50 | 48.74/38.19/10.53 | 37.51/32.16/5.36 | 38.63/33.18/5.45 |
| Dedicated cold | 5 | 46.96/36.44/10.52 | 47.81/37.25/10.56 | 43.82/38.46/5.36 | 45.22/39.81/5.41 |
| Dedicated cold | 6 | 47.38/36.94/10.44 | 48.49/38.00/10.49 | 37.44/32.08/5.36 | 38.78/33.34/5.44 |
| Shared warm | 5 | 47.75/37.50/10.45 | 48.70/38.44/10.46 | 14.33/12.52/1.81 | 14.70/12.87/1.82 |
| Shared warm | 6 | 47.93/37.38/10.39 | 49.11/38.56/10.39 | 12.26/10.44/1.82 | 12.70/10.87/1.84 |
| Shared cold | 5 | 47.23/36.81/10.42 | 48.09/37.62/10.46 | 14.20/12.38/1.82 | 14.61/12.79/1.83 |
| Shared cold | 6 | 47.65/37.19/10.45 | 48.73/38.25/10.47 | 12.34/10.52/1.82 | 12.67/10.83/1.84 |

### Release inputs

The executable grew from 59,798,688 to 60,150,944 bytes. Boot assets
grew from 104,339,315 to 104,691,571 bytes. The helper stayed at
15,647,376 bytes. Compressed packages grew from 71,641,784 to
71,905,059 bytes.

| Input | SHA-256 |
| --- | --- |
| Snapshot manifest | `ace8238d2ff219584e57707acd22417da16e89abd0e63e9506590dd4bc017221` |
| Release inputs | `bb84e8b0bf4fd8282bbaaef0941468bd45e05c494fef525b0fe46e41a875cded` |
| Five-role profile | `e164733a05dd0b1307c932f4887b425db515fe0def240c7fdda2a28a444339e3` |
| Six-role profile | `74156b1e56508b852bde7a0f54911699a32a7e6324a1b2b3a51415e76cb403d4` |
| Five-role binary | `e218e502693e5d89733f06f3614504fc67914a69f676135b79211b7184937ef5` |
| Six-role binary | `6e0ee555e5e4c1596d0c1c72dcd0e9799241bfb1f3ad345876ff5ecc0070b567` |
| BusyBox 1.36.1 | `c5f41519c3ef26d134dd25fc476527b35198525902a1a47c6d2e025981d1f0fd` |

## Exact-source AMD64 release

The final native build trained all six roles on snapshot
`6024132d79c5c737597d1fb4ae81f77170701a639b7c8fccd090b077a4576d7a`
with release input digest
`799d421be59f100bbc12b0bbba5f817fd07ca1a18db001ba47b59545dd7ad1b6`.
All 13 raw profiles validated, including a real KVM guest with a clean
helper exit. A diagnostic replay reproduced the stripped static binary
`4f0f7813cd98d2e47ac5c689f56f4dce7a1d0d1381682b7a9c1ad183ea6f7155`
byte for byte. LLVM reported 11,094 block counts and 25,666 missing
lookups. Hash mismatches fell from 5,488 to 3,677, of which 705 had
positive discarded-count bounds. The crun log renderer received
333,665,825 counts. Some profile data still went unused.

The default kube-crun benchmark used the small-host fixture with VMs
disabled. These PSS values are **end** samples from the 300-second
windows. The main build and host load differed from the native release
run. The observed changes include both build and source differences.

| Metric | Main | Fresh six-role release | Change |
| --- | ---: | ---: | ---: |
| Idle PSS (KiB) | 36,600 | 32,572 | −4,028 |
| Five-Pod PSS (KiB) | 43,846 | 50,254 | +6,408 |
| Five-Pod CPU | 0.337% | 0.289% | −0.048 pp |
| Median Ready (ms) | 283 | 235 | −48 |
| Binary (KiB) | 59,005 | 58,949 | −56 |
| Installed disk (KiB) | 69,408 | 69,536 | +128 |

The merged profile SHA-256 is
`817936fa7b2d9eb9acbc82d1e9d6c13f55c31462f7bec37c232638ad13c69dd5`.
The five-Pod PSS increase persisted from the start of the window
(43,766 versus 49,970 KiB). The exact-source comparison did not isolate
the contribution from individual shims.
