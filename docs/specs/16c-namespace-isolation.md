# Spec 16c · Namespace isolation

**Implementation and qualification** · [Roadmap and shared checks](16-production-and-agents.md)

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

## Implemented profile and checks

This opt-in profile supports new isolated namespaces on bundled Linux crun with IPv4, built-in Pod networking, policy, routes and Service forwarding, and enforcing RBAC. Existing ordinary and `untrusted` namespaces retain their policies. Preview the change using the operator kubeconfig for the intended cluster.

```sh
kubectl create namespace isolated-app --dry-run=client -o yaml |
  kubectl label --local -f - litek8s.dev/isolation=isolated -o yaml > isolated-app.yaml
kubectl create --dry-run=server -f isolated-app.yaml
kubectl create -f isolated-app.yaml
kubectl annotate namespace isolated-app litek8s.dev/allowed-images=busybox:1.36.1
kubectl -n isolated-app create quota budget --hard=pods=5,requests.cpu=2,requests.memory=512Mi,limits.cpu=5,limits.memory=3Gi
```

The server rejects enrollment without a node or if any node lacks either negotiated guard. Enrollment requires an administrator in `system:masters` or `system:litek8s:administrators` with RBAC permission. The isolation label is immutable. **While any namespace is isolated, non-operators must request namespaced resources one namespace at a time.** The node authorizer still allows a worker to watch its own assignments.

* Issue an API token for a local ServiceAccount with `kubectl -n isolated-app create token client` after creating the account. Grant access with a RoleBinding in that namespace. A wildcard grant cannot delegate privileges, create credentials, change policy, escape the namespace or open execution, log, proxy, metrics, extension or custom API streams. Watches recheck permissions and namespace identity on delivery. Administrative access remains privileged.
* Workloads run with Restricted Pod Security, the default tokenless account and resource limits. Add object counts for controllers and their children, for example `count/deployments.apps` and `count/replicasets.apps`. Both templates and effective Pods are checked. Only operators can pin Pods directly. Ephemeral containers, external runtimes, pull secrets, persistent storage, snapshots, gateways and custom integrations are blocked.
* The administrator's comma-separated image list authorizes exact references including cached copies. Use immutable public references. Private registry credential verification remains outside this profile. To release an Opaque Secret or ConfigMap to **all workloads in that namespace**, annotate the input with `litek8s.dev/workload-input=true`. Removing approval blocks future fetches. Drain old processes to retire data they already received. Supported local volumes also include emptyDir and downwardAPI.
* Traffic starts closed in both directions. Administrators can grant named Pod peers on individual numeric ports using NetworkPolicy. For cross-namespace traffic grant both directions with peer namespace labels `kubernetes.io/metadata.name` and `litek8s.dev/namespace-uid` and explicit Pod labels. The DNS exception requires `kube-system`, `k8s-app=kube-dns` and TCP or UDP 53. Removing either grant closes the original traffic direction when agents apply the rules. Namespace recreation changes the UID. The server also checks the kube-system UID and namespace UID on restore.

For rollback, annotate the namespace with `litek8s.dev/pause-admission=true`, delete controllers and Pods, wait for termination, then delete the namespace before switching providers or downgrading. Run the [paired identity fixture](../../bench/spec16-isolation.sh) in a fresh bundled `BENCH_WORK` from the [small-host fixture](../../CONTRIBUTING.md#small-host-fixture).

```sh
dev/cargo test --lib --test kube_apiserver isolated_
bench/spec12-cluster.sh up
SPEC16_STANDARD=1 bench/spec16-isolation.sh
SPEC16_RESTORE=1 bench/spec16-isolation.sh
SPEC16_SAME_NODE=1 bench/spec16-isolation.sh
bench/spec12-cluster.sh down
```

Use an absolute, dedicated `BENCH_WORK` and set `LITEK8S_BIN` to the candidate Linux binary. The restore run stops the standalone server, copies its data while offline, verifies that a second copy cannot start without policy enforcement and restarts from the first copy. For three voters, export `SPEC12_BUNDLED_HA=1` before provisioning another fresh fixture. Run the paired test without `SPEC16_RESTORE` to restart the leader and require a different leader before testing authorization again.

For the upstream comparison use a separate directory, unset `SPEC12_BUNDLED_HA` and run [the Kubernetes fixture](../../bench/spec12-upstream.sh).

```sh
export SPEC12_UPSTREAM_PROFILE=v1.37.3
bench/spec12-upstream.sh up
PATH="$BENCH_WORK/spec12-upstream/bin:$PATH" SPEC16_STANDARD=1 bench/spec16-isolation.sh
bench/spec12-upstream.sh down
```

Ordinary namespaces on both systems must allow traffic initially, honor an explicit cross-namespace RoleBinding and enforce bilateral NetworkPolicy after default deny. The isolated profile must deny that same binding and start closed. Both checks cover Pod and Service IPs, operator access, API and network revocation, and namespace recreation. The restore check covers the standalone data directory on the same host. External policy providers, dual stack, private image credentials and persistent volume recovery remain outside this profile.

## Code and tests

[`src/kube/isolation.rs`](../../src/kube/isolation.rs) · [`src/kube/rbac.rs`](../../src/kube/rbac.rs) · [`src/kube/podsecurity.rs`](../../src/kube/podsecurity.rs) · [`src/kube/node_authz.rs`](../../src/kube/node_authz.rs) · [`src/kube/agent/netpol.rs`](../../src/kube/agent/netpol.rs) · [`tests/kube_apiserver.rs`](../../tests/kube_apiserver.rs)
