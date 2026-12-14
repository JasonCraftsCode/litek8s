# Spec 16a · Capacity and scaling benchmarks

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — No other Spec 16 prerequisite.

## What to measure

Use **30 MiB idle proportional set size (PSS) per node for the core** as a proposed ceiling, with 20 MiB as a goal. Count the server and local agent together, or the worker alone. Also publish the sum of all orchestration processes on the node, including monitors and optional services. Report total host memory pressure with workloads and guests. A user sizing a machine needs all three numbers.

The [paired Linux ARM64 study](../../bench/results/2026-12-04-spec14-leader-pgo/measurements.md) measured a refreshed profile-guided build with one resident Pod per node. The [CPU and memory data](../../bench/results/2026-12-04-spec14-leader-pgo/summary.csv) give us a starting point for testing two proposed idle limits for the core, 30 MiB and under 1% of one CPU core.

| Process | Median idle PSS | Median idle CPU (% of one core) |
| --- | ---: | ---: |
| Standalone server | 18.45 MiB | 0.07% |
| Raft leader | 26.57 MiB | 0.67% |
| Raft follower | 22.27 MiB | 0.33% |
| Worker | 15.98 MiB | 0.13% |
| Standalone crun monitor | 0.93 MiB | 0.00% |

The monitor’s median CPU was below the sampling resolution. The original leader build reached 31.10 MiB idle. These historical results depend on the build and workload. They do not establish today's footprint or the cost of a VM or gateway.

Before merging, compare matched release builds with each feature disabled and enabled. Repeat idle, 1/5/20 Pods, restart, churn and rollout on small amd64 and arm64 hosts. Record PSS, cgroup memory, host available memory, idle CPU per core, CPU per request, p95 time to Ready, API p99 and failures. Avoid summing guest processes with the host VMM's charge for the same pages. Recheck disabled defaults against a paired baseline and investigate changes outside run-to-run noise. For an always-on add-on publish idle and loaded costs per replica, including dependencies. Allow a remote endpoint on small hosts.

**Scaling test.** Vary nodes, namespaces, Pods, active series, log volume and enabled features independently, then together. Report fixed startup cost, incremental memory and CPU per unit, and the point where latency or quotas limit throughput. Double one input at a time and flag sustained superlinear growth at comparable load per unit. Check that idle namespaces add no dedicated process and deleting workloads releases resources after the documented retention window.

## Implementation and release check

For each release, record hardware, build hash, profile, node roles and workload seed. Run paired cold and warm trials against the previous release and the candidate with the feature disabled. Include a small single node and a three-voter cluster with workers. Publish a capacity table per topology with the largest tested workload meeting the declared latency and memory limits.

The store retains compact objects in memory and the controller loop consumes a shared change feed. Measure queue age, relists, retained bytes and reconciliation time under churn. Introduce indexes only for measured hot lookups. Bound pending work by coalescing keys, resync after overflow and keep reconciliation incremental. Measure mesh peer traffic separately from Pod costs.

**Exit test.** Saturate one namespace, then stop producing events. Another namespace must progress and both must converge to the desired state. Compare the final object set with a fresh full list. Revert optimizations that lose updates or regress the idle baseline beyond measured noise.

## Code and tests

[`bench/perf-compare.sh`](../../bench/perf-compare.sh) · [`bench/soak.sh`](../../bench/soak.sh) · [`src/kube/store.rs`](../../src/kube/store.rs) · [`src/kube/controllers/mod.rs`](../../src/kube/controllers/mod.rs)

## Running the release fixture

[The capacity runner](../../bench/capacity.py) uses fresh Ubuntu guests on Apple silicon with HVF or Linux amd64 with KVM. Run on each architecture with matching optimized Linux release binaries, QEMU, the image tools from [vm.sh](../../bench/vm.sh), Internet access for crun, iptables and the pinned BusyBox digest, and a new output directory. Set `BENCH_IMAGE_SHA256` to the verified SHA-256 of the Ubuntu 24.04 cloud image for that architecture. The numbers below are example limits.

```bash
python3 bench/test-capacity.py
python3 bench/capacity.py run target/capacity PREVIOUS CANDIDATE \
  --feature=--pod-security-baseline --seed 16 \
  --ready-ms 10000 --api-ms 100 --floor-mib 64
python3 bench/capacity.py report target/capacity
```

Run once per opt-in server flag, then repeat `--feature` in one run for the combination. Use flags without secrets. The runner keeps RBAC, TLS and observability enabled. Three rounds rotate previous, candidate at defaults and candidate with flags. Each uses a single node, then three voters plus 1, 2 or 4 workers. Each VM has one vCPU, 512 MiB and two 8 GiB disks. The full matrix takes hours and reserves SSH ports 22550–22556 and the private benchmark LAN. It never reads a host kubeconfig.

Each cold ramp creates a Deployment and rolls it through 1, 2, 4, 5 and 20 Pods. The warm ramp follows a service restart with cached images. Readiness measures the interval from submission to each observed Ready Pod. The churn probe overwrites 32 ConfigMaps while another namespace must get a Ready Pod, then compares final writes against a fresh list. Additional steps double empty namespaces (8), zero-replica Deployments (8, each producing eight deployment series), log bytes per second per Pod (512), and then all three together with Pod count. These series include the cost of the source objects. The log test sets 30 s retention and allows the 10 min sweep interval. The final check covers deleted objects, processes and archived logs. TSDB history and the image cache retain their own lifetimes.

`report.md` shows the largest tested size within all declared limits in every cold and warm round. `summary.json` includes paired differences, marginal costs per step, controller queue and reconcile times, relists, retained bytes, CPU per completed workload request, mesh transmit rate and the raw trial summaries. The oldest release may lack the controller counters. The candidate must supply them. The per-phase files keep individual latencies, service cgroup memory and CPU, core and total orchestration PSS including crun monitors, guest MemAvailable and host memory snapshots separately. Never add the VM and guest figures. Optional external services and their dependencies require separate per-replica measurements.

Missing evidence, failed convergence and incomplete windows fail the run. Review a nonzero report for idle budget misses, disabled increases exceeding the previous range in all rounds or two consecutive doublings with over 2.1× growth. Results qualify only the tested flags, builds, hardware and workload. No new release measurements are implied by this procedure.
