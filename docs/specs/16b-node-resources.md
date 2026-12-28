# Spec 16b · Node capacity and pressure

**Implementation and qualification** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md)

## Effective requests

For each resource, compare the app sum plus all restartable init containers with each init container plus its preceding restartable sidecars. Add Pod overhead to the peak once. An app requesting 64 MiB with a 16 MiB sidecar and 8 MiB overhead needs 88 MiB. A subsequent 96 MiB init container raises the peak to 120 MiB. Resident Pods retain resources still held during resize. Quota accounts for limits separately.

## Node diagnostics and reservations

Inspect `kubectl get node NAME -o json`. The agent reports capacity and allocatable separately. The three pressure conditions contain JSON messages with available resources, reserves in bytes and millicores, and filesystem space and inode counts. An unavailable measurement is null, an unknown capacity key is absent and an unavailable pressure signal reports `Unknown`. An active pressure condition stays latched through sampling errors.

On bundled Linux the agent checks host memory, CPUs, cgroup v2 ceilings, and the filesystems for images, writable layers, logs and scratch volumes. It counts a shared device once and uses the smallest filesystem capacity for placement across separate mounts. The CRI profile queries containerd for image and writable layer mounts and also measures local volumes and logs. Storage capacity stays unknown when CRI cannot identify its image filesystem. Containerd owns image collection. Docker reports the daemon's CPU and memory. Its storage capacity and live pressure are unknown because the daemon may run on another machine.

Set reservations on the server with a local node or on the agent. For example, `--system-reserved=cpu=50m,memory=64Mi --kube-reserved=cpu=25m,memory=32Mi --eviction-reserved=memory=32Mi,ephemeral-storage=64Mi`. System and orchestrator reservations default to zero. The example shows the default eviction reserves. Each flag replaces its whole list. Allocatable subtracts each reserve once and bottoms out at zero. Drain before changing reservations. If a node has insufficient headroom, restore the previous flags while drained, restart the agent, verify allocatable and pressure, then uncordon.

## Pressure and eviction

The agent samples every ten seconds independently of heartbeats. It reports transitions immediately and refreshes diagnostics every minute. Low memory or disk bytes, fewer than 2% free inodes, or fewer than 32 available PIDs trigger pressure. Recovery needs 25% above the threshold for one continuous minute. With crun, a kernel OOM kill outside the container’s own memory limit also latches memory pressure at the next sample, even if the kernel has already freed the memory. The monitor reports this as `nodeOOM`. A past kill alone cannot trigger another eviction. The agent first runs bundled image garbage collection and sweeps expired archived logs under the configured retention policy. If the next sample remains low or reports another node OOM kill, it evicts one Pod at a time. It ranks Pods exceeding their requests first, then lower priorities and larger excess usage. Disk usage estimates include live logs, disk-backed scratch and crun writable layers with bounded directory scans. A pressure eviction sets Pod phase `Failed` and reason `Evicted` independently of voluntary maintenance.

The `--require-node-limit` flag accepts `pids`, `scratch` and `io`. Only crun with the cgroup v2 PID controller qualifies for the existing per-container PID annotation. No runtime currently qualifies for mandatory hard scratch or I/O limits. A required unsupported control fails startup. Ephemeral-storage requests reserve placement capacity.

## Disposable Linux test

Run [the pressure fixture](../../bench/node-pressure-e2e.sh) as root on the [small host](../../CONTRIBUTING.md#small-host-fixture) with kubectl, jq, crun and util-linux. Pass the absolute path to the candidate Linux binary. The fixture isolates networking and mounts, injects unavailable and low memory, low disk space, inode exhaustion and low PID headroom, and verifies eviction, API access, Lease renewal, blocked scheduling and stabilized recovery.

## Code and tests

[`src/kube/agent/pressure.rs`](../../src/kube/agent/pressure.rs) · [`src/kube/resources.rs`](../../src/kube/resources.rs) · [`src/kube/agent/mod.rs`](../../src/kube/agent/mod.rs) · [`src/kube/controllers/scheduler.rs`](../../src/kube/controllers/scheduler.rs) · [`src/kube/quota.rs`](../../src/kube/quota.rs) · [`src/kube/resize.rs`](../../src/kube/resize.rs)
