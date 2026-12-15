# Linux AMD64 PGO with a standalone crun monitor

The server used less proportional memory both idle and with five Pods.
Available memory on the entire five-Pod node ended 724 KiB lower.
Treat this as one paired observation on a shared host.

[Dragonball KVM benchmark](vmm.md) · [Monitor experiment](shim.md) · [Procedure](../../PGO.md)

## Server and five nginx Pods

Both runs used the same frozen server source with the terminal UI still
compiled in, a separate Rust monitor, and no microVMs in the measured
workload. The previous arm used the existing server profile and a stock
monitor. The refreshed arm used independently trained server and monitor
profiles. The later change making the terminal UI a separate executable
was outside this comparison. The release choice keeps the shim unprofiled.
No second run with that combination was requested.

Each fresh Ubuntu 24.04.5 guest used crun 1.14.1-1, one vCPU, 512 MiB
RAM, two 8 GiB disks and no swap. The kube-crun benchmark settled for
60 seconds before each 300-second measurement. The five monitors matched
the installed sibling. Server PSS excludes the monitors and workloads.

| Memory (KiB) | Previous start | Previous end | Fresh start | Fresh end |
|---|---:|---:|---:|---:|
| Idle server PSS | 37,680 | 37,996 | 31,480 | 31,680 |
| Idle service cgroup | 8,520 | 8,708 | 8,516 | 8,716 |
| Idle MemAvailable | 296,660 | 297,472 | 293,740 | 297,828 |
| Five-Pod server PSS | 46,096 | 46,196 | 42,824 | 42,984 |
| Five monitors PSS | 994 | 994 | 1,053 | 1,053 |
| Server and monitors PSS | 47,090 | 47,190 | 43,877 | 44,037 |
| Five-Pod service cgroup | 92,960 | 93,292 | 91,896 | 92,220 |
| Workload PSS | 15,614 | 15,614 | 15,591 | 15,591 |
| Five-Pod MemAvailable | 289,204 | 294,392 | 287,748 | 293,668 |

| Metric | Previous | Fresh |
|---|---:|---:|
| Idle server CPU | 0.085% | 0.104% |
| Idle whole node CPU | 0.157% | 0.240% |
| Five-Pod server CPU | 0.404% | 0.225% |
| Five-Pod whole node CPU | 0.491% | 0.250% |
| Median readiness (ms) | 327 | 222 |
| Server executable (bytes) | 66,942,112 | 60,306,592 |
| Installed disk delta (KiB) | 76,596 | 70,156 |

Readiness samples were 259, 318, 340, 327 and 334 ms before training,
then 231, 228, 215, 222 and 220 ms after training.

## Training

Native Alpine musl Rust 1.90.0 and LLVM 20.1.8 produced stripped static
PIEs. The five server profiles and eight shim profiles passed validation.
The first seven guest attempts missed the profile receipt and were excluded.
The successful training run used a 3 GiB two-vCPU outer node. After the
workload completed, the fixture raised the VMM CPU quota from 250m to
1,000m for profile collection during teardown. Guest identity, KVM ownership,
receipt and clean shutdown were verified. No host counters entered the
guest profile. These adjustments were confined to training.

| Role | Total counts | Merge weight |
|---|---:|---:|
| MicroVM guest service | 343,651 | 21,894 |
| Worker | 3,217,307 | 2,079 |
| Follower | 89,227,605 | 56 |
| Single | 98,109,592 | 34 |
| Leader | 167,200,859 | 10 |
| Monitor | 17,184 | Independent |

Cargo fingerprints confirm profile selection. LLVM reported 3,500
control-flow hash mismatches for the refreshed server, including 682 with
nonzero discarded-count upper bounds. Some training data was lost.
The previous build and refreshed monitor reported zero hash mismatches.

| SHA-256 | Digest |
|---|---|
| Server inputs | `94f514c491fb8020c36acd9e342133738e0ce1b24c473fcf8d0df8fea296afff` |
| Previous profile | `817936fa7b2d9eb9acbc82d1e9d6c13f55c31462f7bec37c232638ad13c69dd5` |
| Refreshed profile | `fae6d944877985458a4e05f473035e0faddd22056d1e18c558ca14649d3302e5` |
| Previous server | `4375e6821b5e43a0e8bf7bcf5bc18a5b09d7715cb632a602b4791eacfc6dae77` |
| Refreshed server | `0b5da2ac07c892d83c9617a730513290ae3529aa0ff589964087b93a4787d176` |
