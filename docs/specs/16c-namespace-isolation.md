# Spec 16c · Namespace isolation

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16b](16b-node-resources.md)

## Enforcement contract

Require [Kubernetes namespace semantics](https://kubernetes.io/docs/concepts/overview/working-with-objects/namespaces/) in every supported profile. Kubernetes permits explicit grants across namespaces and [allows traffic by default](https://kubernetes.io/docs/concepts/services-networking/network-policies/). Provide a stricter, administrator-controlled policy for isolated applications and agents. Apply it before admitting workloads. Preserve existing clusters' policy on upgrade and report differences before enrollment. Defer tenant management. Namespace enforcement cannot wait for that work.

| Boundary | Required behavior for isolated namespaces |
| --- | --- |
| Identity and API | Enforce [RBAC](../auth.md) on reads, mutations, list/watch, subresources, streams, CRDs, aggregated APIs, CLI, UI and MCP. Keep cluster-scoped administration separate. Restrict ServiceAccount selection, token audiences, workload creation and delegation. Protect policy labels and grants from workload owners. |
| Network and execution | Default deny ingress and egress, including same-node and same-VM traffic. Explicitly permit scoped DNS, approved Services and gateways. Require Pod Security, resource and object quotas, and an eligible runtime. Refuse placement if any required control is missing. |
| Data and integrations | Enforce namespace ownership for Secrets, volumes, snapshots, restore targets, registry credentials, routes, CI jobs, artifacts and telemetry. Trusted controllers must authorize references on behalf of the caller. Require explicit destination approval for supported cross-namespace sharing and support revocation. |
| Lifecycle | Use cluster identity and namespace UID for persistent ownership. Invalidate sessions, caches, credentials and reservations on deletion. Prevent a recreated namespace from inheriting retained data or stale external grants. |

## Implementation order

First create paired identities and tests on bundled Linux. Check direct requests and controller-created objects against the same policy, including updates, ephemeral containers and direct node bindings. Carry authenticated scope through forwarded requests. Recheck authorization on revocation for long-lived streams in isolated profiles. Refuse enrollment until every eligible node reports the required controls.

Require [authorization for cached private images](16h-artifact-trust.md) before allowing cache reuse across namespaces. Keep [gateway access](16i-egress.md) and [telemetry](16m-app-observability.md) disabled for restricted callers until each passes this suite. Add each new integration to the same fixture. For rollback, pause admission and drain protected workloads before removing enforcement.

**Acceptance test.** Run identical app, Pod, ServiceAccount and Secret names in two namespaces with different identities and sentinel data. Check allowed operations and denied cross-namespace access in every row, then grant and revoke one permitted connection. Repeat across nodes, failover, namespace recreation, restore and provider replacement. Include an authorized operator control. Compare standard behavior with upstream Kubernetes and test stricter rules separately. Record unsupported combinations as blocked. Existing [security results](14-security-status.md) leave external networking and dual-stack enforcement open.

## Code and tests

[`src/kube/rbac.rs`](../../src/kube/rbac.rs) · [`src/kube/podsecurity.rs`](../../src/kube/podsecurity.rs) · [`src/kube/node_authz.rs`](../../src/kube/node_authz.rs) · [`src/kube/agent/netpol.rs`](../../src/kube/agent/netpol.rs) · [`tests/kube_apiserver.rs`](../../tests/kube_apiserver.rs)
