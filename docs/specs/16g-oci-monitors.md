# Spec 16g · OCI monitor lifecycle

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md), [16d](16d-release-compatibility.md)

## Keep the existing lifecycle

**Decouple monitoring.** The [installer](../../src/install.rs) replaces the executable atomically. Existing [shims](../../src/kube/agent/crun/shim.rs) keep the old inode alive. First package the current monitor and shared-PID pause helper independently with a versioned state contract, retaining the single-binary default. Benchmark [conmon](https://github.com/containers/conmon) per container and [conmon-rs](https://github.com/containers/conmon-rs) per Pod. Compare single and multi-container Pods, retained executable bytes across upgrades, idle PSS, attach, log rotation, exit/OOM, mount cleanup and monitor death. Record the selected monitor with each sandbox. Adopt old monitors until workloads terminate. Updating a running monitor itself may require a drain.

Define a small launch and adoption contract around the current runtime. Persist the monitor kind, state version, process identity and container attempt before reporting success. Keep one owner for exit collection and cleanup. Compare the standalone helper with the bundled default before committing to any third-party dependency. Select one additional backend only if it improves retained bytes or memory without losing required semantics.

**Exit test.** Upgrade twice during a long-running multi-container Pod. Verify stable IDs, live and previous logs, TTY resize, shared PID reaping, exit codes and cleanup after killing the monitor. Roll back selection for new starts while continuing to adopt existing helpers. Reject unknown records without starting duplicate containers.

## Code and tests

[`src/kube/agent/crun/mod.rs`](../../src/kube/agent/crun/mod.rs) · [`src/kube/agent/crun/shim.rs`](../../src/kube/agent/crun/shim.rs) · [`src/install.rs`](../../src/install.rs)

## Implementation and qualification

The shipped [standalone monitor](../runtime-integrations.md#standalone-crun-monitor)
is the default and only selectable backend. Its v1 contract covers crun Pods
on the host and in guests. Docker retains its separate restart lifecycle.
An older bundled build is a comparison baseline. No third-party monitor
has qualified for selection.

On a fresh [small-host fixture](../../CONTRIBUTING.md#small-host-fixture)
with crun, iproute2, iptables, kubectl and Python 3.10 or later, run the
[lifecycle harness](../../bench/node/oci_monitors.py) as root. Each argument
names a release directory containing a v1 agent and its matching shim.
Use a disposable VM with an empty runtime and no client environment.
Destroy it after the trial, including after a failure.

```sh
python3 bench/node/oci_monitors.py lifecycle --disposable-vm /opt/a/bin /opt/b/bin /opt/c/bin > trial.jsonl
```

Require the final `passed` record. The test starts a single container, then
two containers with a shared PID namespace. It replaces both executables
twice and rolls back to A. It checks adoption, log rotation and previous
logs, TTY input and resize, orphan reaping, exit 37, OOM and forced monitor
loss. The sixteen one-second samples per stage include PSS, cumulative CPU
ticks, cgroup memory and guest headroom. Deleted executable bytes count each
device and inode once per sample.

To compare externally provisioned monitors, use `sample KIND SHAPE STAGE PID...`
with the same workload and replacement schedule. Use `single` or `multi` and
supply every monitor PID including any separate namespace holder. Use
`bundled` for the earlier binary, `standalone` for this pair, `conmon` per
container and `conmon-rs` per Pod. Sampling alone cannot qualify a backend.
The [ARM64 trial](../spec16-core.md) covers three server builds with the standalone monitor and rollback to the first. Comparisons with external monitors remain open.
