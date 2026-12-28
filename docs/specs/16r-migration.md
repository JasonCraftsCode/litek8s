# Spec 16r · Provider and Kubernetes migration

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md), [16e](16e-recovery.md), [16k](16k-service-lifecycle.md)

The [migration trials](../spec16-qualification.md) copy digest-pinned images between authenticated registries in both directions and recover an application's volume with its encrypted control-plane state on a second host. Multi-platform signatures, live traffic cutover and migration between storage providers remain open.

## One application across environments

Use an order service as the portability test. It commits orders and pending notifications in PostgreSQL, stores invoice PDFs by object key and sends a receipt through a configured delivery service. Keep the order rules, schema migrations, OCI image index digest and base Deployment and Service unchanged. Store object keys independently of bucket names and public URLs.

| Environment | Configuration for this trial | What to prove |
| --- | --- | --- |
| Development machine | Local PostgreSQL, local S3-compatible store, captured email and SMS, localhost access | After preloading artifacts, place an order and retrieve its invoice with internet access disabled and no cloud credentials. |
| Private LAN | Separate host, persistent volumes, private DNS and internal route | A second machine can use the service. Restart the host and verify the order, invoice and access restrictions. |
| Self-hosted cloud | Independent cluster, self-managed data services and off-host backups | Recover the application on fresh machines without the original cluster or a public cloud API. |
| Public cloud | Start with generic VMs and the self-hosted configuration. Then switch the database, bucket, public edge and messaging one at a time. | Show exactly which configuration changes each switch requires. Run the same acceptance tests after each change. |

Keep provider account setup, permissions, network rules and service provisioning in the environment's deployment instructions. Accept existing endpoints and scoped credentials. Use standard clients for compatible services and a replaceable adapter where behavior differs. List each required provider extension, the feature it enables, its replacement and the cost of leaving. Mark a route blocked if a required guarantee cannot be preserved.

### Move the data back

1. **Stage.** Use synthetic orders. Restore a logical database export at the destination and copy the objects. Check extensions, roles, schema, sequence values, object metadata and checksums. Verify that every order references the correct invoice. Include an order with a pending receipt.
2. **Switch.** Pause writes and delivery, reconcile outstanding sends and synchronize final changes to a common recovery point. Allow one writer and one sender. Test the destination privately before changing DNS. Verify TLS, WAF behavior and CDN rules with two users, including that one cannot retrieve the other's invoice. Keep the old origin fenced while DNS caches expire.
3. **Return.** Place another order after cutover. Repeat the transfer in reverse to fresh self-hosted infrastructure. Revoke access to the services being replaced, restart and read both orders. Verify receipts against a recording destination, pause on an unknown outcome and never resend solely because the provider changed. Test live integrations separately with approved recipients.
4. **Publish evidence.** Repeat on a second independent compute provider before claiming cross-cloud portability. Record tested combinations, data volume, interruption, lost writes, export time, transfer charges and manual steps. Report any services that still depend on the old account. A successful deployment alone proves only that the workload starts.

## Adopt, extend or leave a managed service

Each supported integration must ship a versioned migration guide and a resumable workflow for local → managed, managed → local and provider → provider. Allow a hybrid stage or a permanent split. Identify the authoritative writer for each resource, permitted replicas, cache lifetimes and outage behavior. Never silently fall back to stale secrets or an unauthorized upstream.

| Capability | Stage and switch | Verify and reverse |
| --- | --- | --- |
| Secrets | Map keys, versions, access policies and rotation owners. Bind the destination identity, transfer exportable values through a protected channel and reissue non-exportable credentials. Test a canary before switching references and rotation. | Check allowed and denied reads, rotate once and verify reload or restart. To return, reconcile current versions or issue fresh credentials at the source before redirecting clients. Keep recovery keys available independently. |
| OCI registry | Copy manifests, platform images, signatures and attestations by digest. Configure node trust and pull credentials. Optionally keep a [local mirror](../registries.md). Pause publishing for the final sync, then change the publish target and pull configuration. | Pull on a clean node for every architecture and verify signatures. Before reverting, copy new publications back, verify digests and restore previous routing. A cache alone cannot recover missing artifacts. |
| Backup and restore | Inventory cluster state, volume data and application backups separately. Map storage classes, encryption keys and retention. Keep the old schedule while producing an independent recovery set at the new destination. | Restore into an empty isolated cluster and check data and recovery time. Switch schedules only after success. Retain old readers and keys until prior backups expire. If snapshots cannot travel, make a portable file or application export before leaving the provider. |
| Telemetry, CI/CD and Git | Mirror telemetry with one notification owner. Mirror Git refs and separately transfer metadata. Validate pipelines without publishing or deploying. | Compare history, alerts, refs and build outputs. Transfer hooks and deployment rights once. To revert, sync new changes and return those rights before enabling the old writer. |

**Migration tooling to build.** Generate a reviewable plan with source and destination, supported versions, permissions, dependencies, data volume, transfer costs, downtime, manual steps and the last safe rollback point. Mark each step automated, manual or blocked. Save progress and verification results without secret values. Retry interrupted copies safely, require explicit cutover, and keep cleanup separate. Report partial coverage when a managed backup protects only volumes or a provider requires its own control plane. Block cutover until missing coverage is addressed.

**Qualification.** Rehearse each advertised direction with a provider outage mid-copy, a restart, a failed canary and rollback after a new write. Verify namespace isolation and recovery without the previous provider. Publish the tested combinations and exact commands alongside the guide. A proposed adapter is not a supported migration path until these checks pass.

Start with a read-only inventory and a single registry migration. Use the source OCI registry or a verified archive for the copy. The [crun image store](../../src/kube/agent/crun/image.rs) keeps unpacked layers and may lack the original blobs needed to preserve digests. Save the reviewed plan digest, source and target identities, checkpoints, validation evidence and phase. On resume compare provider state with the last checkpoint. Require a new review for drift. Allow cancellation before cutover. After cutover, fence the current writer and account for all later changes before reversal.

## Replace a fleet manager

Transfer management of [standalone and clustered machines](16q-fleet.md) without changing their identities, cluster membership or control-plane leadership.

1. Export fleet, site and machine identities, current and desired membership, maintenance history, policy revisions, outstanding grants, task attempts, transfer and rollout checkpoints, and audit references. Give the replacement read-only access. Compare both placement previews against the same inventory and explain differences before proceeding.
2. Pause new actions in the affected scope. Reconcile in-flight transfers, tasks and maintenance with each site and standalone host. Revoke the old manager's authority before granting the new one. Keep unreachable sites and hosts pending until they confirm the handoff and account for outstanding work. Never infer cancellation from silence.
3. Resume with one site that includes a standalone host and a cluster member. Verify that both reject delayed commands from the former manager, an active task finishes once and an unrelated service stays available. For rollback, repeat the handoff in reverse using current checkpoints. Keep site orchestration, delivery and telemetry unchanged throughout.

## Move workloads between Kubernetes distributions

1. **Plan.** For both litek8s → Kubernetes and Kubernetes → litek8s, inventory API versions, CRDs, controllers, StorageClasses, runtime and network requirements, cloud resources and provider-specific fields. Report portable items, required translations, unsupported behavior, expected downtime and rollback limits. Block unresolved isolation requirements.
2. **Stage.** Use declarative manifests and immutable images. Install dependencies and policies first, map identities and secrets, dry-run against the destination and copy persistent data with a compatible tool. Regenerate cluster-specific IDs and credentials. Existing WAL and etcd transfers move litek8s state between its own backends. Do not copy a raw database between distributions.
3. **Switch.** Validate a canary, restore checksums and app-owner access. Quiesce writers, sync final changes, transfer each controller's ownership once, then shift traffic. Keep the source fenced for rollback. If the destination accepted writes, reconcile them before switching back.
4. **Prove reversibility.** Round-trip a stateful app with an alert, Secret, PVC and restricted network policy through a stock Kubernetes cluster. Exercise independent provider swaps, a failed cutover and a supported version upgrade. Publish the tested version matrix, downtime and any manual conversions. Keep distribution-specific extensions in overlays.

**Exit test.** For every advertised route, publish a worked example with prerequisites, command outputs, point of no return, manual tasks, verification, rollback and cleanup. Prove the destination can restart with source access revoked. Keep the scope of each result explicit, including required drivers, backup readers and external controllers.

## Code and tests

[`src/integrations.rs`](../../src/integrations.rs) · [`src/cli.rs`](../../src/cli.rs) · [`docs/kubernetes-integrations.md`](../../docs/kubernetes-integrations.md)
