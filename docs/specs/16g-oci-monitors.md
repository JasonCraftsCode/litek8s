# Spec 16g · OCI monitor lifecycle

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16a](16a-capacity-benchmarks.md), [16d](16d-release-compatibility.md)

## Keep the existing lifecycle

**Decouple monitoring.** The [installer](../../src/install.rs) replaces the executable atomically. Existing [shims](../../src/kube/agent/crun/shim.rs) keep the old inode alive. First package the current monitor and shared-PID pause helper independently with a versioned state contract, retaining the single-binary default. Benchmark [conmon](https://github.com/containers/conmon) per container and [conmon-rs](https://github.com/containers/conmon-rs) per Pod. Compare single and multi-container Pods, retained executable bytes across upgrades, idle PSS, attach, log rotation, exit/OOM, mount cleanup and monitor death. Record the selected monitor with each sandbox. Adopt old monitors until workloads terminate. Updating a running monitor itself may require a drain.

Define a small launch and adoption contract around the current runtime. Persist the monitor kind, state version, process identity and container attempt before reporting success. Keep one owner for exit collection and cleanup. Compare the standalone helper with the bundled default before committing to any third-party dependency. Select one additional backend only if it improves retained bytes or memory without losing required semantics.

**Exit test.** Upgrade twice during a long-running multi-container Pod. Verify stable IDs, live and previous logs, TTY resize, shared PID reaping, exit codes and cleanup after killing the monitor. Roll back selection for new starts while continuing to adopt existing helpers. Reject unknown records without starting duplicate containers.

## Code and tests

[`src/kube/agent/crun/mod.rs`](../../src/kube/agent/crun/mod.rs) · [`src/kube/agent/crun/shim.rs`](../../src/kube/agent/crun/shim.rs) · [`src/install.rs`](../../src/install.rs)
