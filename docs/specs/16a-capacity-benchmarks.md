# Spec 16a · Capacity and scaling benchmarks

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — No other Spec 16 prerequisite.

## What to measure

Report idle and loaded CPU and proportional set size (PSS) per node. Keep these measurements separate.

- **Core.** Count the server with its in-process agent once, or the standalone worker. Aim for 20 MiB idle PSS, a proposed ceiling of 30 MiB and less than 1% of one core at idle.
- **All litek8s processes.** Add the active litek8s helpers and monitors, listing each role. Break out file-backed and anonymous PSS. Report guest litek8s processes separately when host VMM figures include guest memory. Never add the same pages twice.
- **Machine sizing.** Show workloads, third-party processes and whole-host pressure separately. Exclude Agentgateway, registries, secret stores, external routers, collectors and fleet managers from litek8s totals, even when installed by a bundled recipe. Include the work their requests cause inside litek8s. Check process identity before attributing a mixed cgroup's CPU or memory.

The [paired Linux ARM64 study](../../bench/results/2026-12-04-spec14-leader-pgo/measurements.md) measured a refreshed profile-guided build with one resident Pod per node. The [CPU and memory data](../../bench/results/2026-12-04-spec14-leader-pgo/summary.csv) give us a starting point for testing two proposed idle limits for the core, 30 MiB and under 1% of one CPU core.

| Process | Median idle PSS | Median idle CPU (% of one core) |
| --- | ---: | ---: |
| Standalone server | 18.45 MiB | 0.07% |
| Raft leader | 26.57 MiB | 0.67% |
| Raft follower | 22.27 MiB | 0.33% |
| Worker | 15.98 MiB | 0.13% |
| Standalone crun monitor | 0.93 MiB | 0.00% |

The monitor’s median CPU was below the sampling resolution. The original leader build reached 31.10 MiB idle.

The December 16 release trials measured median idle leader PSS of 28.51 MiB on [ARM64](../../bench/results/2026-12-16-release-pgo/arm64.md) and 35.53 MiB on [AMD64](../../bench/results/2026-12-16-release-pgo/amd64/paired.md). The AMD64 single node also exceeded the proposed ceiling at 31.41 MiB. Both leaders used under 0.5% of one core in the median 15-second idle sample. Each result describes its own fixture and build. Use matched trials to estimate the cost of new features.

The [December 26 native trials](../../bench/results/2026-12-26-native-pgo/README.md) compare profiles on the same source. ARM64 measurements include CPU per LIST, growth from 1 to 5 to 20 Pods and the combined six-node footprint including monitors. The 30 MiB ceiling applies to the idle core.

After the HA shutdown fix, median idle leader PSS was 28.74 MiB on ARM64 and 35.77 MiB on [Fedora x86_64](../../bench/results/2026-12-26-native-pgo/amd64/README.md). The earlier x86_64 single-node result with fresh level 3 training was 31.45 MiB. Both x86_64 roles exceeded the proposed ceiling. Only the leader was retested on x86_64 after the fix.

Before merging, test each feature disabled and enabled on small amd64 and arm64 hosts. Measure idle operation, 1, 5 and 20 Pods, restart, churn and rollout. Record PSS, cgroup memory, host available memory, idle CPU per core, CPU per request, p95 time to Ready, API p99 and failures. Publish idle and loaded costs for each always-on add-on and its dependencies separately, per replica. Allow a remote endpoint on small hosts.

Compare matched release builds with freshly trained profiles and verified function ordering where supported. Check the disabled default against the previous release and the active feature against that default. After teardown, check that added tasks, timers and watches stop and caches return to their documented bounds. Investigate changes outside run-to-run noise.

**Scaling test.** Vary nodes, namespaces, Pods, active series, log volume and enabled features independently, then together. Report fixed startup cost, incremental memory and CPU per unit, and the point where latency or quotas limit throughput. Double one input at a time and flag sustained superlinear growth at comparable load per unit. Check that idle namespaces add no dedicated process and deleting workloads releases resources after the documented retention window.

The [ARM64 write trials](../spec16-arm64.md) cover saturation and repeated bursts with equal write counts. Both leaders exceed the proposed 30 MiB idle ceiling after saturation. After three bursts of 4,800 writes, the candidate leader settled at 35.32 MiB on ARM64 and 42.36 MiB on [Fedora x86_64](../spec16-amd64.md). The additional ARM64 trial measured 37.05 MiB after twelve bursts.

In a [six-burst ARM64 comparison](../spec16-arm64.md#retained-control-plane-memory), sharing watch keys and compacting the Raft index reduced final idle leader PSS from 37.71 to 34.05 MiB. In [two Fedora x86_64 rounds](../spec16-amd64.md#retained-control-plane-memory), the changes saved about 7 MiB of anonymous PSS across three voters each time. File-backed PSS varied enough to reverse the total memory comparison. CPU per write fell by 6.09% and 0.71%. The combined leader exceeded 30 MiB on both architectures.

The [executable page study](../spec16-core.md) keeps both changes. It compares the original and workload-informed linker order on identical ARM64 object files. Report executable and anonymous PSS separately, together with major faults, CPU per successful write and tail latency.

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

`report.md` shows the largest tested size within all declared limits in every cold and warm round. `summary.json` includes paired differences, marginal costs per step, controller queue and reconcile times, relists, retained bytes, CPU per completed workload request, mesh transmit rate and the raw trial summaries. The oldest release may lack the controller counters. The candidate must supply them. The per-phase files keep individual latencies, service cgroup memory and CPU, core and total orchestration PSS including crun monitors, guest MemAvailable and host memory snapshots separately. Never add the VM and guest figures. The fixture reports service cgroup CPU and a process group total for memory. For profiles that add helpers outside those groups or mix in third-party processes, supplement the fixture with per-process CPU and PSS measurements. Record missing measurements as untested.

Missing evidence, failed convergence and incomplete windows fail the run. Review a nonzero report for idle budget misses, disabled increases exceeding the previous range in all rounds or two consecutive doublings with over 2.1× growth. Results qualify only the tested flags, builds, hardware and workload. No new release measurements are implied by this procedure.
