# Spec 14 qualification on ARM64

The [status tracker](../../../docs/specs/14-security-status.md) records the
results by piece. Runs started on December 13, 2026 in Pacific time. Logs
and certificate times use December 14 UTC. No release signing was attempted.

## Builds and fixtures

| Linux binary | SHA-256 | Use |
| --- | --- | --- |
| 0.2.29, working tree at `2bc6fdd4` with the admission, runtime and relay fixes | `22c233b22ba3cadbf7c70a7d24ab779b5bb661144b0b9716ae2db9cb0012020a` | Final candidate |
| 0.2.29, earlier `a444c19e` build | `8260c09f8b3ecad86ae70d6e6ea93bd74e0b504901317d56d10ccf402a4a0ba6` | Headlamp, Event and kubelet lifetimes |
| 0.2.26, `bf8ac058` | `21f79f2ad53cccbafdc69382114dd0fe20f5a1cdc451c3e1dd7fb5ff74e8f1bf` | Older worker |

The candidate used Rust 1.90.0, aarch64-unknown-linux-musl and
`dev/cargo build --release --locked -j 9`. Bundled clusters used the Spec 12
three-node fixture on Ubuntu 24.04.5, crun 1.14.1, WireGuard and WAL. Each
node had one vCPU, 512 MiB RAM and separate 8 GiB system and data disks.
The reference cluster ran stock kubeadm Kubernetes v1.37.3.

## Admission and workload isolation

The original implementation disagreed with 501 expected results, including
173 unexpected allows. The [final comparison](pod-security.csv) includes
every Baseline and Restricted Pod for policy versions v1.0 through v1.37.
Only the Pod name was normalized to avoid fixture names with underscores.
For the 12 invalid `procMount` examples, Kubernetes checks `hostUsers` before
admission. Both servers reject the Pods. The CSV distinguishes 422 from
Pod Security 403. This comparison covers admission decisions. It excludes exact
diagnostic wording.

To repeat, set `BENCH_WORK` to a fresh running Spec 12 bundled fixture and
run the following from the repository root. Repeat the Python command with
a separate `reference-v1.37.3` fixture. It requires PyYAML, requests, kubectl
and the pinned Spec 13 source archive.

```sh
bench/spec14-pod-security.py target/spec13/input/source/kubernetes-v1.37.3.tar.gz
bench/spec14-guard.sh
```

The [guard run](guard.txt) sent traffic from lk2 to the NodePort on lk1
and lk3 with the sole endpoint on lk3. The two connection resets are the
expected remote denials. Before the fix a timed-out connection left the
endpoint cached as unreachable even after permission changed. The test
also checks DNS, init and application settings, a live ephemeral container
and refusal to substitute an ordinary Linux sandbox for Windows or a Pod
user namespace.

| Separate two-node profile | Ordinary workload | Untrusted scheduling and explicit binding |
| --- | --- | --- |
| `integrations-network-e2e.sh cri` | Passed with containerd and CNI | Pending with guard reason, 403 |
| `integrations-network-e2e.sh crun` | Passed with crun and external CNI | Pending with guard reason, 403 |
| `spec12-dual-stack-e2e.sh external` | IPv4 and IPv6 Pod, Service, NodePort, DNS and policy passed | Pending with guard reason, 403 |

For each profile both nodes were Ready without the guard annotation. A
namespace labeled `litek8s.dev/isolation=untrusted` held an unassigned Pod
with `PodScheduled=False`. Creating the same workload with the second
node explicitly selected failed because the target lacked the guard.

## Identities, requests and storage

- [Node comparison](node.csv) used `system:node:lk2` in `system:nodes` on both
  clusters. Each node had its own assigned Pod, ServiceAccount, ConfigMap
  and Secret. Mutations were dry runs. An administrator updated both Pods
  while the node watched with `spec.nodeName=lk2`. Both streams delivered
  only the local Pod. The two Boolean rows are SubjectAccessReview decisions.
  The other entries are HTTP codes. The custom label restriction is documented
  in the [authentication guide](../../../docs/auth.md#limitations).
- [Worker access](worker.csv) used scoped credentials against two separate
  frontend VMs sharing a three-member etcd 3.6.5 quorum. The newer worker's
  password file was aged by 25 hours to exercise the normal 24-hour renewal
  check. The process renewed and reconnected automatically. Revoking the
  older worker closed its agent session and denied reconnection. After
  terminating frontend 2, frontend 1 became writer. Re-enrollment on 0.2.29
  replaced both Node and Pod UIDs. The old password stayed invalid.
- [Frontend samples](frontends.txt) start with the two membership reports.
  Each member tuple gives address, availability, Secret write provider
  and permission to read plaintext. The standby allowed HTTP only during
  the transport check. A read-only ServiceAccount made the paired requests.
  The HTTPS-only writer rejected plaintext. Verified logs, exec, port-forward
  and forwarded writes via the standby. Direct etcd reads checked the original
  and forwarded plaintext values and the AES-GCM prefix after failover.
  The final rewrite ran offline on this disposable prefix.
- A native macOS checkout build used a [loopback extension](aggregation.csv) requiring the
  front-proxy client certificate. Its APIService trusted the old CA, then
  both, then only the new CA. The extension received the authenticated
  administrator and groups with no bearer credential or injected identity
  header. Reintroducing the old leaf returned 503 and `UnknownIssuer`.
  Restoring the new leaf restored HTTP 200.

## Time-based checks and regression runs

The [stock Headlamp 0.46.0 view](headlamp.png) used a reader with access
to Events and namespaces. The permission banner concerns other overview
resources. [Event observations](events.csv) cover the core and events.k8s.io
APIs plus authenticated security status. [Kubelet samples](kubelet.csv)
use new verified TLS connections to lk2 every 30 seconds, with no clock
adjustment or worker restart. All 121 connections passed across three leaf
certificates. The first expired at 03:08:02 UTC. The Event disappeared
after 3,601 seconds. Restart preserved the active warning without emitting
a duplicate. Turning HTTP off and on produced a new Event UID. Restoring
HTTPS-only operation cleared active status while retaining the historical Event.

- [Rust tests](rust.csv) used `dev/cargo test --locked` with isolated homes
  and an explicit context prefix. Linux used one build job.
- [Compatibility](compatibility.md) used kubectl v1.37.3. [Spec 12](workflows.md)
  used the bundled-hpa profile with its pinned kubectl v1.33.13 and Helm
  v3.18.6. That older kubectl reports a client/server version skew warning.
  Both runs were repeated on a fresh cluster with `--pod-security-baseline`
  and `podSecurityDefault=baseline` verified before testing. The per-tier
  counts and per-workflow scores were identical on both clusters.
- [Kubernetes v1.37.3 conformance](conformance.md) passed 462/462 with
  zero failures, skips or missing tests. The [run metadata](conformance.json)
  records seed 137003, checksums and exit codes. The full run used the
  direct server defaults and selected 433 parallel and 29 serial cases.
