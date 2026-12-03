# Spec 13 ARM64 PGO comparison

Apple M4 Max with QEMU/HVF. Each Ubuntu 24.04 ARM64 guest had two vCPUs and
2 GiB RAM. The five-role benchmark used the same guests, cached BusyBox image,
crun runtime, and sampling window on both builds. Each role ran three paired
trials with alternating build order. The raw trial files retain the range
within each build and preserve the intentional leader-failover observations.
[Full report](comparison.md) · [Host](host.txt) · [Guest versions](guests.txt)

Both builds used Rust 1.90.0, LLVM 20.1.8, and static musl release linking.
Fresh profiles weighted the crun shim, worker, follower, single node, and
leader 5:4:3:2:1. The Spec 13 training run also exercised stable admission
and in-place resize. Both release benchmarks ran the common workload.
[Training and measurement method](../../../PGO.md)

| Build | Revision | Binary SHA-256 | Profile SHA-256 |
| --- | --- | --- | --- |
| Pre-Spec 13 PGO | `5e3332fc440edd86df1f4e0ffa89d8fee2098add` | `c3de2d47807e1e8d521c33eddfdcd24655cf98d24de46a8542a5622ff6e70120` | `87b889bd743be94efc3c1a073e8b4aecad795cfbb2a32c6b1cb1a78c20cc5798` |
| Spec 13 PGO | `1e80735971d5f102289ea84c32c147424a2802bb` | `84bf2055478d0ead2fef55dd1f4778ca2ec6caebf9ad48e8d624add712fd8d53` | `a631f48a34be9627166681148f5d601fde021190a0d8cd1094129d79fcdafcd8` |

[Memory](figures/pgo-memory.png) · [Workload](figures/pgo-workload.png) · [Pod LIST latency](figures/pgo-list-latency.png) · [Readiness](figures/pgo-api-ready.png) · [Shim memory](figures/pgo-shim.png) · [Executable sizes](figures/pgo-size.png)

The symbol measurements use the same linker inputs as each released build.
Both stripped outputs matched the measured SHA-256. [Baseline size evidence](base-sizes.txt) · [Spec 13 size evidence](head-sizes.txt)
