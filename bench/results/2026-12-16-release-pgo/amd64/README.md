# Linux AMD64 and KVM

The new ordered server is 56,764,728 bytes, down 13.3% from 65,450,224.
Median process memory dropped across all four core roles. These comparisons
combine a fresh server profile, a newer toolchain and the corresponding
unprofiled monitor. Each measurement is a median of three runs.

| Role | Previous idle / peak PSS (MiB) | New idle / peak PSS (MiB) |
|---|---:|---:|
| Worker | 28.35 / 32.52 | 20.80 / 22.60 |
| Raft follower | 42.04 / 47.05 | 28.33 / 32.47 |
| Single node | 39.88 / 45.80 | 31.41 / 35.93 |
| Raft leader | 48.03 / 53.84 | 35.53 / 40.25 |

[Core roles and monitors](paired.md) · [Dedicated KVM](kvm.md) ·
[Shared KVM](kvm-shared.md) · [Trial records and per-node hashes](results.json.gz)

## Operational limits

- Ordinary Service probes had zero errors in both arms. During forced
  leader loss and rejoin, the new build recorded **6 errors in 411 probes**,
  two per trial. The previous build recorded **0 in 301**. All acknowledged
  writes survived, watches resumed and all servers rejoined. The median
  time to a new write changed from 4.89 to 4.84 seconds. The cause of the
  probe difference is unresolved.
- The single-node idle CPU median rose from 0.091% to 0.100% of one core.
  Follower peak cgroup memory rose by 0.93 MiB. The three-run ranges
  overlap for both measures.
- The dedicated guest service and supervisor used 10.65 MiB idle, down
  from 14.93 MiB. A second dedicated VM [could not be scheduled](preflight.txt)
  on the 512 MiB baseline node. The dedicated samples cover one 128 MiB
  Pod, readiness, steady operation, exec, logs, Service traffic and clean
  shutdown. They cannot establish rollout capacity.
- Shared guest idle PSS fell from 15.14 to 11.68 MiB. The idle host agent
  grew by 1.11 MiB and the median peak host working set above the empty
  baseline during rollout increased from 193.69 to 206.87 MiB. The
  observed ranges overlap. All six shared rollouts kept a Ready Pod
  and recorded successful requests during surge. Each used a 192 MiB
  pool with 500m CPU and 96 MiB Pod limits. All twelve KVM cases
  recorded clean helper exits.

## Reproduction and evidence

The Fedora 43 host ran nested KVM on an Intel Xeon E5-2697 v3.
Each Ubuntu 24.04.5 measurement guest had one vCPU, 512 MiB RAM,
no swap and separate 8 GiB OS and data disks. Roles ran concurrently on
separate CPU sets and private networks. Each role used fresh data and a
warm image cache in base/head, head/base, base/head order. The KVM
guests used an explicit Service CIDR route through the QEMU gateway.
The KVM report allowed the two separately verified unprofiled shims
because this comparison changes both toolchain and profile. It does
not isolate guest training alone.

The source archive came from `b5bc20ba` with the [target-only linker
fix](../../../../dev/cargo) from `a95089c7`. These compiled inputs and
the image match the release recipe at `9ebdf656`. Both builds ran in
native Alpine containers at `/work` with the release flags. Base used
Rust 1.90.0, LLVM 20.1.8 and the previous profile
`fae6d944877985458a4e05f473035e0faddd22056d1e18c558ca14649d3302e5`.
Head used Rust 1.100.1 and LLVM 23.1.5. Both reused the qualified
Dragonball executable and its independent profile.

Training guests had two vCPUs and 3,072 MiB. The dedicated training
Pod had a 512 MiB memory limit. After the workload, the fixture raised
the VMM CPU quota from 0.25 to one core to export the instrumented guest
profile before teardown. The receipt matched its boot UUID and digest.
This adjustment was confined to training. The server merge used only
the guest service, worker, follower, single node and leader with
priorities 9:8:6:4:2. The eight shim profiles were merged separately.

[Training records](training.json.gz) · [Training binaries](binaries.sha256) ·
[Fixture hashes](fixtures.sha256) · [Raw profile hashes](raw.sha256) ·
[Merge counts](merge.txt) · [Measured executable checks](checks.txt)

The [diagnostic replay](audit.txt) reproduced the [release executable](binaries.txt).
The linker verified [9,955 ordered functions](order-summary.txt). The
[LLVM lookup counts](lookups.txt) include discarded records. Positive
block counts were observed for [agent code in the library](lib-agent.txt),
[agent code in the binary](bin-agent.txt) and [microVM code](lib-microvm.txt).
