# Spec 14 implementation status

**Updated December 3, 2026 (Pacific time).** All nine pieces are planned. The post-Spec 12 starting revision is `5e3332fc440edd86df1f4e0ffa89d8fee2098add`. The first release slice covers worker authorization, configurable API transport, the untrusted-workload guard, and the warning interfaces those changes need. [Spec 14](14-security-hardening.md) · [Spec 12 baseline evidence](12-workflow-status.md)

## Existing baseline

Spec 12 integrated request auditing, encryption for selected API objects in WAL, Raft and etcd, and authenticated caller forwarding for aggregated APIs over verified backend TLS. Use that evidence as the reference for Spec 14's audit defaults, encryption status reporting and credential rotation checks. [Spec 12 integration status](12-workflow-status.md#piece-progress) · [Aggregation documentation](../auth.md#aggregated-apis)

## Status by piece

| Piece | Status | Next evidence |
| --- | --- | --- |
| 1. Private agent authorization | Planned · first slice | Two-worker permission checks, projection and lifecycle recovery, mixed-version upgrade, and affected CRI, CSI and DRA workflows. |
| 2. Configurable API transport and authenticated dev | Planned · first slice | HTTPS default, explicit HTTP, TLS startup failure, verified joins, upgrade rehearsal, and Linux and macOS dev smoke tests. |
| 3. Untrusted workloads and Pod Security | Planned · first slice | Guard behavior per network and runtime profile, policy loss and recovery, and client warnings and audit annotations. |
| 4. Security warnings | Planned · starts with the first shipped override | Startup logs, active status, Kubernetes Events in stock Headlamp, and the persistent TUI indicator. Verify clearing, permissions and HA member disagreement. |
| 5. Kubernetes-facing authentication and authorization | Planned | Node authorizer and `NodeRestriction` parity, multiple issuers and CEL claim mapping, configuration reload, and aggregation identity through CA rotation. |
| 6. Enrollment, peer and admin credentials | Planned | Three-server rolling migration, renewal, revocation, peer removal, and recovery while preserving service-account tokens. |
| 7. Metrics and Docker socket access | Planned | Authorized scrapes, working `kubectl top`, Docker socket permissions and existing dev Docker workflows. |
| 8. Audit defaults and encryption status | Planned | Bounded metadata audit logging, sink failure behavior, and Secret write-policy reporting for all three backends. |
| 9. macOS signing and notarization | Planned · release credentials required | Developer ID signature, notarization, Gatekeeper verification and `dev up` from the final package. |

## Evidence to retain

Update the relevant row as each piece starts, enters qualification or review, or merges. Record the candidate and merge revisions, branch or PR, applicable runtime and storage profiles, focused test results, live qualification results, review verdict and revision, and the next pending check. Link logs and reports and identify any artifacts that exist only in the checkout. Carry unresolved findings forward with the affected revision and scope.

At each release slice, record the integrated revision and the upgrade, rollback, compatibility, conformance and resource results applicable to that slice. Keep the tested configuration and build settings with those results. [Spec 14 qualification and handoff](14-security-hardening.md#order-qualification-and-handoff)
