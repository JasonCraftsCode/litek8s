# Spec 16l · Secrets and OCI registry

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16e](16e-recovery.md), [16k](16k-service-lifecycle.md)

The [service trials](../spec16-qualification.md) cover OpenBao snapshot restore, unseal after restart, Kubernetes identity, rotation and revocation. Distribution required separate credentials for both directions of an OCI copy and rejected anonymous access and an incorrect password. Independent share custody and a clean worker's private pull remain open.

## Independent packages

| Service | Smallest useful deployment | Production checks |
| --- | --- | --- |
| Secrets | Native encrypted Secrets or an external provider. Offer [OpenBao](https://openbao.org/docs/auth/kubernetes/) with persistent storage and scoped workload authentication. Reuse the [platform example](../../examples/platform/README.md) as a fixture. | Replace the demo static key and broad store with independent [unseal](https://openbao.org/docs/concepts/seal/) custody, per-namespace policies and tested snapshots. Use files or a provider API for gateway keys. Offer [External Secrets](https://external-secrets.io/latest/api/spec/) for other providers and deliberate Secret copies. [Environment injection](https://kubernetes.io/docs/tasks/inject-data-application/distribute-credentials-secure/) requires restart on rotation. Move renewable internal credentials after bootstrap. |
| OCI registry | [Distribution](https://distribution.github.io/distribution/about/deploying/) with TLS, authentication and durable storage, or Gitea's registry if already deployed. Reuse [node mirror configuration](../registries.md). | Verify an authenticated digest pull from each node using host-resolvable addresses and CA trust. Test an empty cache, upstream fallback policy, retention, garbage collection and restore. Keep the registry's own image independently available. |

Ship separate inventories and health checks. Start with a registry seeded from the offline bundle and a workload using an encrypted Secret. Then validate each optional provider without requiring the other package. Distinguish provider readiness from permission to read a specific path or image. Report only reference, version and expiry in diagnostics.

For gateway credentials, authorize the gateway alone to read upstream keys. Exercise file refresh and controlled restarts for environment consumers. Keep bootstrap, seal and recovery credentials outside the dependency graph they unlock. Use the [migration procedure](16r-migration.md) for handoff, including retention of old readers.

**Exit test.** On an empty node, pull a private image and read an authorized secret. Rotate both credentials, restart, deny stale credentials and verify a second namespace cannot reuse the grant. Seal the store and stop the registry separately. Confirm unaffected workloads remain usable and recovery never requires the failed service.

## Code and tests

[`src/registries.rs`](../../src/registries.rs) · [`src/kube/agent/pull_secrets.rs`](../../src/kube/agent/pull_secrets.rs) · [`examples/platform/README.md`](../../examples/platform/README.md)
