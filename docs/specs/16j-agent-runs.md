# Spec 16j · Isolated agent runs

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Opt-in client** · [CLI and MCP instructions](../agents.md#isolated-agent-runs) cover bounded trusted OCI Jobs and the mock workflow for approval, retries and provider budgets. Untrusted execution and live provider grants remain disabled.

**Before integration** — [16b](16b-node-resources.md), [16c](16c-namespace-isolation.md), [16h](16h-artifact-trust.md), [16i](16i-egress.md) and [Spec 15 dedicated VMs](15-bundled-microvm-pods.md).

## First run

Use a standard Job with a dedicated ServiceAccount, no default API token, CPU, memory and scratch limits, `activeDeadlineSeconds` and `ttlSecondsAfterFinished`. Give the caller a run ID, status, redacted logs, cancellation and an explicit artifact export. Expose the same operations through [MCP](../agents.md) with namespace-scoped authorization. Keep host sockets, host paths, privileged mode and cluster credentials out of the sandbox. Revoke access on cancellation or expiry even if cleanup is delayed. Test the [desktop example](../../examples/agent-desktop/desktop.yaml) separately because browser profiles can retain credentials.

[Spec 15](15-bundled-microvm-pods.md) owns the dedicated VM runtime and release assets. Start with a mock runtime for lifecycle tests. Require a qualified dedicated backend and verified host policy for untrusted execution. Use explicit profiles for trusted OCI apps, hardened Pods, separately tested gVisor, dedicated VMs and dedicated nodes. Show the effective runtime and reason for a refused request.

Render an approved Pod template into a Job. Create a fresh workspace or attach a specifically authorized PVC. Report queued, running, waiting for approval, cancelling and terminal states using the run ID across CLI and MCP. Persist the terminal result and artifact manifest before Job expiry. Track cleanup separately so a cancelled run cannot look active or regain authority after a restart.

## Retries, approval and budgets

1. Persist a stable run ID and a separate attempt ID, initiating user, delegated grants, deadline, workspace retention and current lease. Treat [Job retries](https://kubernetes.io/docs/concepts/workloads/controllers/job/) as potential duplicate execution. Fence an expired attempt at the gateway and storage before starting another.
2. Use a durable operation ID across retries of the same external action. Bind required human approval to the principal, action, arguments and expiry. If a reply is lost, reconcile with the provider using that ID. Pause for review when the outcome is unknown and safe retry is unavailable.
3. Enforce CPU, memory, scratch space, runtime and concurrency locally. Reserve cost, tokens, request count and outbound bytes against a shared run budget before dispatch. Reconcile actual use and release unused reservations. Keep the original budget across retries. Reject hard caps a provider cannot enforce.

## VM boundary

1. Establish a comparison on dedicated Linux KVM nodes with containerd, [RuntimeClass](https://kubernetes.io/docs/concepts/containers/runtime-class/) and [Kata](https://github.com/kata-containers/kata-containers/blob/main/docs/design/architecture/README.md). The [worker](../../src/kube/agent/pod.rs) already forwards a handler to containerd. This needs qualification. The current [untrusted guard](../networking.md#untrusted-namespaces) requires bundled IPv4 crun, so the CRI experiment alone cannot qualify untrusted jobs.
2. Compare with Spec 15's bundled Dragonball candidate using the same workload. Keep Kubernetes reconciliation, image cache, policy and address allocation on the host. Inside the VM run only init, a supervisor over a private vsock channel and the container runtime. No kubeconfig, Kubernetes Node or second control plane. Start with the guest-only entry point of the same executable. Compare against a stripped helper on boot latency, resident pages, package size and upgrade complexity. A single fixed process can boot as init, but a general Pod needs lifecycle, stream and mount handling.
3. Use one Pod per VM for agents. Put tightly coupled containers in the same Pod first. For trusted servers only, use Spec 15's shared group bound to **one namespace UID, one administrator-approved group and one node**. Give each Pod its own IP, mounts, cgroup and policy, including same-guest traffic. Recheck membership on the node, reserve room for rollout surge and keep replicas that must survive VM loss in different VMs. Reject namespace recreation under the same name. Ship sharing only after proving a density benefit.

The [scheduler](../../src/kube/controllers/scheduler.rs) already includes Pod overhead in CPU and memory requests. Measure the fixed cost and test admission, fit, quota, preemption and restart adoption. Verify distinct guest boot IDs, denied direct binding on unsupported nodes, recovery after agent restart, and cleanup after VM loss. For idle interactive agents, compare [Substrate suspend/resume](../substrate.md) with destroying the VM and restoring only an authorized workspace.

**Exit test.** Drop an action response, partition the worker and cancel the Job. Verify one provider effect, no duplicate charge, rejection of the old attempt and eventual deletion of temporary volumes, network state and credentials. For a later pause/resume trial, restore only authorized checkpoints and renew identity and budget before resuming. Never reuse a dirty guest for another principal.

## Code and tests

[`src/kube/controllers/job.rs`](../../src/kube/controllers/job.rs) · [`src/kube/agent/runtime.rs`](../../src/kube/agent/runtime.rs) · [`src/mcp/tools.rs`](../../src/mcp/tools.rs) · [`tests/mcp.rs`](../../tests/mcp.rs)
