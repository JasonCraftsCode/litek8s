# Spec 14 — Security hardening and developer overrides

**Status** — Implemented with [remaining qualification work](14-security-status.md).

**Starting point:** Post-Spec 12 `main` at `5e3332f`

**Priority:** P0 for worker authorization, API transport, and untrusted workload isolation

Secure new installations and dev clusters by default. Keep common local and internal workflows available through named flags or configuration. Show operators the protections actually in effect, and give developers a short warning that tells them what changed and how to restore it.

Record implementation progress, qualification evidence and release handoffs in the [Spec 14 status tracker](14-security-status.md).

## Starting point

- **Encryption at rest is implemented.** Spec 12 Pieces 14a–14c delivered encryption for selected API objects in the standalone WAL, embedded Raft logs and snapshots, and external etcd. Operators enable it with `--encryption-provider-config`. Spec 14 uses that existing capability for security status reporting. [Spec 12 status](12-workflow-status.md#piece-progress) · [WAL](../wal-encryption.md) · [Raft](../raft-encryption.md) · [etcd](../etcd-encryption.md)
- Spec 12 also delivered API request audit logging and API Priority and Fairness. Reuse the existing audit sink and its qualification fixtures when introducing a default metadata policy. [Audit](../audit.md)
- litek8s already supports one OIDC issuer, token webhook authentication and opt-in Kubernetes bearer-token semantics. Spec 12 also delivered authenticated caller forwarding to aggregated APIs with verified backend TLS. Keep that behavior and test it through certificate rotation. Update the stale OIDC and webhook statements in the security policy. [Security policy](../../SECURITY.md) · [Authentication guide](../auth.md#aggregated-apis)
- Coordinate shared TLS, authentication and admission changes with Spec 13. Use the Kubernetes reference version pinned for the base under test. Start the worker and transport fixes independently of the v1.37 conformance rollout. [Spec 13](13-kubernetes-1.37-conformance.md)

## Default and override contract

| Surface | Secure default | Explicit local or lab choice |
| --- | --- | --- |
| Installed Kubernetes API | Verified HTTPS only, enforcing RBAC | `--allow-http` accepts HTTP alongside HTTPS on the selected API listener. Keep the configured authorization mode on both transports. Keep the existing explicit `RBAC-audit` and `AlwaysAllow` modes visible as permissive choices. |
| Local dev cluster | Loopback on the host, authenticated kubeconfig and enforcing RBAC. Provision credentials automatically for the CLI, UI and clients inside the dev environment. | An explicit `local-compat` dev profile keeps the existing loopback HTTP and permissive behavior. Print its effective settings once at `dev up` and show them in the TUI. Keep worker and peer transport verified across cells. |
| Workloads and nodes | Apply per-node authorization. Enforce Pod Security `baseline` for ordinary namespaces on fresh installed clusters once the compatibility gate passes. Require the full runtime and network guard for namespaces declared untrusted. | Provide narrow Pod Security namespace exceptions for workloads that need them. A lab namespace that needs broader network access can select a trusted workload policy. Keep its effective protection visible and preserve the untrusted label's meaning. |
| Metrics and Docker API | Authenticate network scrapes. Protect full-access Unix sockets by default. | Allow an explicit loopback-only unauthenticated scrape listener and named Unix group access for authorized Docker users. Document full socket access as engine administration. |
| Audit and data protection | Enable bounded metadata audit logging on fresh installs. Report the effective Secret write policy from the existing encryption configuration. | Allow explicit audit disablement. For deliberate storage policy changes, use the existing backend-specific migration and rollback procedures. |

The flag and profile names are proposed. Use the existing service argument parser for direct starts, `install server`, remote installation, and `cluster apply` `serverArgs`. Use the existing dev settings path for the dev profile. Show the effective setting and its source when choices overlap. Fail startup for invalid required security configuration and preserve stored data on validation failure. Document the compatibility setting before changing a default on an existing deployment.

## Implementation pieces

### 1. Scope the private agent protocol to the authenticated node

Use the authenticated connection identity and current Node UID as the authority for each request. Establish an explicit permission for every agent message that reads data, issues credentials, changes API state, or accepts a callback. Make Pod-scoped requests prove the current Pod UID and assignment. Resolve Secrets, ConfigMaps, ServiceAccounts and volume references from the assigned Pod and its bound objects. Bind projected token issuance to that Pod, its ServiceAccount and the requested audience and lifetime allowed by the projection. Apply equivalent checks to CSI and DRA credentials and operations, Pod certificates, status, events and deletion acknowledgments. Validate agent-reported Node fields against ownership rules.

Use current store state and commit preconditions where reassignment, deletion or leader failover can invalidate a decision. Handle older request shapes only where the server can derive the same authority. Include a supported rolling agent upgrade path with explicit version compatibility and recovery instructions. Preserve access needed to stop workloads and finish storage teardown after deletion without granting new workload data access.

**Acceptance.** In a two-worker fixture, each worker can reconcile its own Pods and referenced objects while receiving a denial for unrelated objects and actions. Cover Pod replacement, Node name reuse, reconnects, stale assignment, projection renewal, restart and failover. Run affected CRI, CSI and DRA workflows. Record denied agent requests as bounded, credential-free audit metadata when auditing is enabled. [Agent hub](../../src/kube/agent/hub.rs) · [Agent protocol](../../src/kube/agent/protocol.rs) · [Kubernetes node authorization](https://v1-33.docs.kubernetes.io/docs/reference/access-authn-authz/node/)

### 2. Make API transport configurable and authenticate dev clusters

Add the HTTPS default and explicit HTTP option through all server entry points. Reject a plaintext connection on TLS-only listeners and stop startup on required TLS initialization errors. Keep agent enrollment, peer RPC and credential transfer on verified TLS across machines. Use verified readiness checks in installation, remote installation, load balancing and cluster management. When HTTP is enabled, emit a Kubernetes `Warning` response header on requests made over HTTP. Preserve anonymous health behavior according to the configured API policy. [API listener](../../src/kube/server.rs) · [Install](../../src/install.rs) · [Kubernetes API warnings](https://kubernetes.io/blog/2020/09/03/warnings/)

Add authenticated dev bootstrap, a generated owner-only kubeconfig, and the named local compatibility profile. Thread the selected settings through the sandbox and VM and ensure internal clients use the appropriate credentials. Preserve default context naming and the local `dev up`, `load`, `status`, UI, MCP and Docker socket workflows. Use a documented migration for legacy dev kubeconfigs. [Dev API setup](../../src/dev/mod.rs) · [Dev guide](../dev.md)

**Acceptance.** Cover HTTP accepted by opt-in, HTTPS required by default, TLS startup failure, identical RBAC decisions on both enabled transports, verified joins, and forwarded and upgraded requests. Smoke-test authenticated and compatibility profiles on Linux and macOS, including a multi-node cluster. Rehearse upgrading an existing internal HTTP installation with the option preconfigured.

### 3. Enforce workload isolation across runtime and network profiles

Make runtime and network guard capabilities part of Pod placement and node-side startup checks. For untrusted namespaces, use the built-in guard or qualify a provider for the same node, link-local and private-network boundaries and the existing runtime restrictions. Reject placement or startup when required protection is absent. Define safe behavior for running Pods if the provider or its rules stop enforcing protection, separately from how the node reports health. Test rule changes before admitting new traffic. Use the completed Spec 12 CRI, CNI, external policy and dual-stack profiles as the comparison matrix.

Implement Pod Security `warn` and `audit`, versioned policies, and narrowly scoped exceptions using the existing admission path. Expose admission warnings to clients and audit annotations through the Spec 12 audit sink. Report workloads affected by a stricter namespace policy and use that report before enabling `baseline` on upgrades. Document known network behavior for host-networked Pods, NodePort source identity and supported address families. [Pod Security implementation](../../src/kube/podsecurity.rs) · [Network guard](../../src/kube/netpol.rs) · [Kubernetes Pod Security Admission](https://v1-33.docs.kubernetes.io/docs/concepts/security/pod-security-admission/)

**Acceptance.** Qualify built-in crun and every external profile advertised as supporting untrusted workloads. Verify allowed DNS and intended traffic, denied access to protected destinations, startup and runtime behavior during policy loss, and IPv4 and IPv6 wherever enabled. Exercise ordinary, init and ephemeral containers, policy changes and old namespace configurations. Confirm that unsupported profiles visibly hold Pods pending or reject startup.

### 4. Surface active warnings in logs, the TUI and Kubernetes consoles

Derive a versioned, read-only status view from effective settings. Start with an authenticated endpoint such as `GET /litek8s/v1/security` and a narrow non-resource RBAC rule. Give each warning a stable reason, severity, affected scope, concise message and remediation. In HA, report per-member differences and visibly mark unavailable members. Keep warnings visible until the setting changes, and distinguish unavailable status or missing RBAC from a successful check with zero warnings.

Emit one startup log message per active override and a standard Kubernetes `Warning` Event when a condition first becomes active or materially changes. Deduplicate cluster-wide conditions across HA peers. Keep credentials and key material out of logs, Events, API responses and UI. Give Headlamp users access to the relevant namespace's Events through existing Kubernetes RBAC. Add a persistent warning count and detail view for the selected litek8s cluster in the TUI. An optional Headlamp plugin can show the active count from the same API in its app bar. [Kubernetes Events](https://kubernetes.io/docs/reference/kubernetes-api/events/) · [TUI Events](../ui.md#kubernetes-a-cluster-ui) · [Headlamp overview](https://headlamp.dev/docs/latest/learn/local-cluster/#show-cluster-details-overview) · [Headlamp plugin API](https://headlamp.dev/docs/latest/development/plugins/functionality/)

**Acceptance.** Enable HTTP and permissive RBAC on a disposable cluster, verify distinct warnings and remediation, then restore secure settings and see both active warnings clear. Verify startup, restart, context switching, HA disagreement, denied read access, Event expiry, and stock Headlamp displaying a standard Event. If the plugin ships, verify it keeps showing an active warning after the Event expires. Wire the warning status into the first override shipped by Pieces 2 or 3 and extend it as each later piece lands.

### 5. Complete Kubernetes-facing authorization and authentication

Add a Node authorizer and `NodeRestriction` for kubelet-compatible HTTP clients. Reuse the assignment and reference model from Piece 1 where the ownership rules match. Scope node reads and writes, label and taint ownership, and delegated token and subject reviews. Improve RBAC role escalation checks to evaluate effective rule coverage. Compare these behaviors and SubjectAccessReviews against upstream.

Support Kubernetes `AuthenticationConfiguration` for multiple JWT issuers, per-issuer audiences and trust, bounded CEL claims validation and identity mapping, and atomic reload. Keep the last valid configuration when a reload fails and surface the failure. Validate the interaction with the existing OIDC flags, token webhook, service accounts, anonymous paths and `TokenReview`. Preserve the supported legacy token path through the documented migration. Keep distinct front-proxy trust and verified backend TLS for aggregation. [Authentication guide](../auth.md) · [Kubernetes authentication configuration](https://v1-33.docs.kubernetes.io/docs/reference/access-authn-authz/authentication/#authentication-configuration-from-a-file) · [Aggregation security](https://v1-33.docs.kubernetes.io/docs/tasks/extend-kubernetes/configure-aggregation-layer/)

**Acceptance.** Compare allow and deny cases with the pinned Kubernetes reference. Cover multiple issuers, wrong audiences, identity collisions, bad reloads, TLS trust, reserved identities and mixed credential types. Verify an extension API receives the authenticated caller over verified TLS during both normal operation and CA rotation.

### 6. Separate enrollment, peer and administrative credentials

Issue short-lived, renewable admin credentials and use a dedicated RBAC-bound group for routine administration. Provide a documented local recovery credential. Decouple the human client CA from the service-account signing key. Add overlapping client CA trust, certificate revocation, and distribution to every API frontend. Define how expiry and revocation affect already-open watches and upgraded sessions. Protect issuance, key storage and kubeconfig replacement in direct, systemd, SSH and cluster-file flows.

Scope expiring enrollment credentials by role and intended identity. After enrollment, issue a unique renewable credential to each worker and peer. Authenticate Raft and forwarded requests with per-server mTLS and current membership. Keep bootstrap CA verification and protect shared key transfer. Provide an authorized administrative path for membership changes and retire the server join token's general API and steady-state peer privileges through a staged migration. [HA bootstrap and transport](../ha.md#how-it-works) · [Client and proxy CAs](../../src/kube/tls.rs)

**Acceptance.** Rehearse three-server rolling upgrades with quorum and failover, then remove trust in the legacy credentials. Verify enrollment expiry, peer removal, worker reenrollment, revocation on every frontend, recovery with overlapping trust and service-account tokens surviving human client CA rotation. Confirm install and upgrade can recover from interrupted credential provisioning and prevent fallback to older trust settings.

### 7. Protect scrape endpoints and Docker sockets

Give the kubelet-compatible endpoint a verifiable serving certificate and authenticate and authorize `/metrics/resource` and `/pods` by endpoint scope. Keep built-in metrics and qualify stock Metrics Server. Serve the standalone Prometheus API through authenticated TLS, or allow an explicit loopback-only scrape listener for local tooling. Keep distinct access controls for health probes and metrics. Apply safe permissions at bind time on the explicit Docker socket and enforce private parent directories or an explicitly chosen trusted group. For read-only UI or automation use cases, expose narrowly scoped operations without granting access to the full Docker API. [Kubelet endpoint](../../src/kube/agent/kubelet.rs) · [Observability](../observability.md) · [Docker API](../docker.md) · [Kubelet access controls](https://v1-33.docs.kubernetes.io/docs/reference/access-authn-authz/kubelet-authn-authz/)

**Acceptance.** Verify a least-privilege scraper, an unauthorized caller, wrong TLS trust, node certificate renewal, and working `kubectl top`. Check default Unix socket permissions, explicitly authorized group access, denied access by another user and restart behavior. Confirm ordinary dev Docker workflows still work.

### 8. Enable a default audit policy and report encryption status

Provide a bounded default metadata audit policy for authentication, authorization, sensitive reads and security-relevant writes. Keep Secrets, token operations and other credential-bearing requests metadata-only in the policy. Configure bounded rotation and surface audit sink failures. Reuse the existing audit configuration for operators with stricter needs. [Audit policy and sink](../audit.md)

Expose the effective Secret write provider and whether the policy still permits reading plaintext during migration. Label the result as policy status since the store and its backups may contain older records. Automatic key provisioning and default enablement for fresh installs are a separate rollout decision, gated by tested key backup and restore for each backend. [WAL migration](../wal-encryption.md#enable-encryption-and-migrate-existing-data) · [Raft rotation](../raft-encryption.md#enable-and-rotate) · [etcd encryption](../etcd-encryption.md)

**Acceptance.** Check that status distinguishes plaintext writes, encrypted writes, and encrypted writes with plaintext reads allowed. Verify status after a policy change and during a permitted HA rollout with different effective settings. Confirm default audit file permissions, bounded disk use, metadata-only Secret and token records, and timely warnings on sink errors.

### 9. Sign and notarize macOS release artifacts

Use Developer ID Application signing, hardened runtime, a secure timestamp and the existing Virtualization entitlement. Notarize supported distribution packaging, staple the ticket where supported, and verify Gatekeeper acceptance and `dev up` from the resulting download. Compute release hashes and attestations over the final published bytes. Keep ad-hoc signing for checkout builds. Wire release signing and notarization to the existing release jobs once the publisher has the required Apple credentials. [Release workflow](../../.github/workflows/release.yml) · [Apple notarization workflow](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow/)

## Order, qualification and handoff

1. **First release slice.** Start Pieces 1, 2 and 3 independently where their dependencies allow. Land the log, Event and active-status contract with the first shipped override. Publish current limitations and upgrade instructions alongside the slice.
2. **Second release slice.** Complete TUI warning visibility and verify stock Headlamp Events. Add the Kubernetes-facing authorization, metrics and Docker hardening. Complete credential migration after its rotation and recovery gates pass. Qualify the default audit policy and encryption status reporting.
3. **Release qualification.** Run focused Rust and live Linux checks, affected compatibility cases, and the Spec 12 bundled workflows on the integrated revision. Run the pinned full conformance suite when defaults or admission change. Cover fresh install, existing upgrade, older agent compatibility, HA failover, rollback and explicit dev overrides. Use isolated `LITEK8S_HOME`, kubeconfigs and data directories. Qualify macOS installation and signing on their supported release path.
4. **Resource and evidence gates.** Reuse the Spec 12 paired method and the standard Linux footprint benchmark from Spec 13. Record idle CPU, PSS, API p99 and write-to-watch cost, and warning traffic with warnings enabled and disabled. Add the measured cost of authorization checks, audit writes, and TLS reconnects where relevant. Retain exact revisions, configurations, and raw benchmark results. Report confirmed behavior per backend and runtime in the operator docs and `SECURITY.md`. [Spec 12 gates](12-kubernetes-workflow-coverage.md#validation-and-resource-gates) · [Linux footprint benchmark](13-kubernetes-1.37-conformance.md#resource-budget-on-small-linux-hosts)
