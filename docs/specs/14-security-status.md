# Spec 14 implementation status

**December 3, 2026.** Development branch `spec14/security-hardening`, based
on `48377ee3`. The implementation candidate started at `0ccc42d0`.
Review corrections are in `4736d595` and follow-up commits. The main
branch is awaiting completion of the required gates.

[Spec 14](14-security-hardening.md) · [Spec 12 baseline evidence](12-workflow-status.md)

## Status by piece

| Piece | Candidate behavior | Work and evidence still needed |
| --- | --- | --- |
| 1. Private agent authorization | Worker lookups are scoped to the current Node and assigned Pod UID. Projected tokens use the declared ServiceAccount, audience and lifetime. Legacy lookups derive scope from an active workload. Denial audits are bounded metadata. | Roll a mixed-version multi-worker cluster through reconnect, replacement, storage teardown and failover. Qualify CRI, CSI and DRA workflows with real providers. |
| 2. Configurable API transport and authenticated dev | Verified HTTPS is the default. The explicit HTTP override emits a Kubernetes Warning. Both dev profiles boot a two-node cluster and keep the data across profile switches. | Rehearse a rolling upgrade of an existing HTTP installation. Qualify forwarded and upgraded request paths against external frontends. |
| 3. Untrusted workloads and Pod Security | Scheduler and agent require the built-in IPv4 crun guard. Pod Security supports warn, audit and version labels. Default baseline is opt-in. | Qualify enforcement loss, DNS, private traffic and NodePort behavior. Complete upstream policy parity and the external runtime, CNI and dual-stack matrix. |
| 4. Security warnings | An authenticated status endpoint, startup logs, Kubernetes Warning Events and a TUI indication expose active settings. Embedded Raft members have status entries. | Check stock Headlamp, warning expiry and rediscovery after restart, disagreement between members, and external etcd frontend reporting. |
| 5. Kubernetes-facing authentication and authorization | Node HTTP access covers assigned objects and guarded status writes. Structured JWT issuer configuration includes CEL mapping, audience checks and atomic reload. | Compare Node and NodeRestriction behavior, list/watch and delegated reviews against the pinned upstream reference. Rehearse aggregation during CA rotation. |
| 6. Enrollment, peer and administrator credentials | Routine admin certificates last seven days. Local recovery lasts one hour. Fresh clusters use a separate human client CA. Workers can enroll with a short-lived token scoped to their name and reconnect with a revocable per-node password. A migration flag removes the shared server token's general Kubernetes API access. | Implement scoped peer enrollment, automatic worker credential renewal, membership-bound Raft and forwarding mTLS, overlapping CA rotation, cross-frontend revocation and the rolling migration. |
| 7. Metrics and Docker socket access | Kubelet serving certificates and endpoint-specific RBAC protect metrics and pod reads. The explicit Docker socket is published with owner or trusted-group access. | Qualify stock Metrics Server, serving certificate renewal, access from another user, the group socket and a scoped read-only Docker interface. |
| 8. Audit defaults and encryption status | Fresh systemd installs use bounded metadata auditing. Security status exposes sink health and the effective Secret write policy. | Exercise failure reporting, retention and mixed Secret write policy on live WAL, Raft and etcd deployments. |
| 9. macOS signing and notarization | Release workflow supports Developer ID signing, notarizing and stapling a signed installer, then hashing and attesting the final artifacts. | Provision release credentials. Verify Gatekeeper and run `dev up` from a notarized installer. |

## Qualification evidence

- The native ARM64 macOS test suite at the review-fix candidate passed all
  1,376 unit tests, 77 integration tests, and the binary unit test. Nine
  platform-specific or live tests were ignored. The log is
  `/tmp/litek8s-spec14-test-6.log` on the implementation host.
- On a disposable Ubuntu ARM64 VM with crun 1.14.1 and two rootless dev
  nodes, both dev profiles reached Ready. The secure profile used an
  owner-only host kubeconfig and a working Docker socket. Verified
  standalone defaults, warning activation in status and Events, and
  clearing after restoring secure settings. See
  `/private/tmp/litek8s-spec14-linux-v3.log`.
- The same Linux fixture passed all 57 L0 and L1 compatibility cases
  with kubectl v1.37.3. See `/private/tmp/litek8s-spec14-compat.log`.
- A disposable rootful Linux/crun server passed verified kubelet
  certificate checks, anonymous health, authorized resource scrapes,
  denied pod reads and built-in `kubectl top nodes`. See
  `/private/tmp/litek8s-spec14-metrics.log`.
- An ad-hoc signed Apple silicon checkout build booted a rebuilt Alpine
  guest in both profiles with two Ready nodes. The secure profile passed
  authenticated kubectl and Docker socket checks. The compatibility
  profile returned the HTTP Warning. See `macos-profiles.log` in the
  disposable fixture directory.
- The qualification host used isolated `LITEK8S_HOME` directories.
  The Linux VM used 6 GiB RAM and six vCPUs. During rootless dev smoke
  tests, Ubuntu's AppArmor unprivileged user namespace restriction was
  temporarily disabled and restored afterward.

## Release gates

Record the final candidate and merge revisions and associate each
verification run with its build, backing store, runtime and network
profile. The pinned full conformance suite, Spec 12 workflow matrix,
512 MiB resource budgets, rolling upgrade and rollback, and signed
release qualification still need completion.

[Spec 14 qualification](14-security-hardening.md#order-qualification-and-handoff)
