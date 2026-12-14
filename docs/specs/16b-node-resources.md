# Spec 16b · Node capacity and pressure

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md)

## Start with accurate requests

The current node reports capacity as allocatable, a fixed 100 GiB of temporary storage and three pressure conditions initially set to false. The scheduler accounts for restartable init containers and Pod overhead. The quota helper instead takes the larger of the app sum and the largest init container. Establish one calculation for effective requests, preserving differences between requests, limits and resources still held during resize.

1. Add a shared table of admission, quota and scheduling cases. A 64 MiB app with a 16 MiB restartable sidecar and 8 MiB Pod overhead requests 88 MiB. A subsequent 96 MiB init container overlapping that sidecar raises the peak to 120 MiB. Test incoming and resident Pods, preemption, quota release and direct bindings.
2. Discover host and cgroup ceilings and the filesystems backing images, logs and scratch volumes. Avoid counting a shared disk twice. Subtract explicit OS, orchestrator and eviction reserves once. Use real ephemeral storage requests in placement. Report unavailable measurements as unknown. Expose reserved and available resources in node diagnostics.
3. Sample memory, bytes, inodes and PIDs. Publish pressure transitions with recovery thresholds and a stabilization period. Reclaim unused images and expired logs first, then evict according to priority and usage relative to requests. Distinguish pressure eviction from voluntary maintenance. Qualify scratch, PID and I/O limits per runtime and refuse profiles requiring unsupported enforcement.

**Exit test.** Inject each condition on a disposable small node. Verify scheduling stops for affected workloads, API and node heartbeats remain responsive, and placement resumes without flapping. Restore prior reservations through a drained node if a change leaves insufficient headroom.

## Code and tests

[`src/kube/agent/mod.rs`](../../src/kube/agent/mod.rs) · [`src/kube/controllers/scheduler.rs`](../../src/kube/controllers/scheduler.rs) · [`src/kube/quota.rs`](../../src/kube/quota.rs) · [`src/kube/resize.rs`](../../src/kube/resize.rs)
