# Spec 16k · Optional services and offline installs

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16d](16d-release-compatibility.md), [16h](16h-artifact-trust.md)

The [offline bundle tool](../spec16-qualification.md) orders local dependencies, leaves external services with their current owners and stages a verified OCI layout.

In the [ARM64 trial](../spec16-arm64.md) a fresh worker failed the anonymous pull and fetched the same digest over TLS using a private CA and a Pod pull Secret. This covers Distribution 3.1.5. Interoperability with a second provider remains open.

## Interoperability checks

For each integration publish a short, versioned description alongside a working example. Include the following.

- Identify the producer, consumer, public protocol or export format, minimum operations and optional extensions. Separate required behavior from provider-specific configuration.
- State who may read and write each resource, how credentials expire and which component enforces the policy. Specify how to detect stale results, retry a request and recover from loss of either side.
- Provide sample inputs and expected outputs that another implementation can test without access to private state. Reject a missing safety guarantee before making changes. Report unavailable optional features separately.
- Run the same consumer against two independent implementations, changing only the binding or adapter. Exercise version skew, denied access and an outage. Verify the old implementation can be removed and the new one restarted independently. Publish each tested combination and its limits.

A single tested provider is a useful starting point. Mark interchangeability as unverified until the second passes. Use the [migration guide](16r-migration.md) for stateful handoffs.

## One service at a time

Ship pinned manifests, resource estimates, health checks and recovery steps. Extend [integration status](../kubernetes-integrations.md) to report the active owner, version, dependencies and health for each capability. Offer local, external and hybrid configurations per capability, plus off where optional. An external selection must work from first boot without installing the local service. Show a diff and validate prerequisites before changing ownership. Never remove externally managed resources on uninstall.

| Capability | Suggested lightweight starting point | What must survive replacement |
| --- | --- | --- |
| Secrets | Encrypted Kubernetes Secrets, optional OpenBao | Workload identity, secret references, file or environment delivery and rotation. Verify access to old encrypted data before retiring keys. |
| Images | Distribution or an existing forge registry | OCI digests, signatures, pull credentials and trust. Verify a cold pull on each node. |
| Database | Local PostgreSQL or a compatible managed database | Schema, transactions, extensions, permissions and a logical restore tested outside the source provider. |
| Object storage | Self-hosted S3-compatible storage or a managed bucket | Test the operations the application uses, including access controls, checksums, required metadata and retention. |
| Public access | Private Service or [ingress](16o-cloud-ingress.md) with optional external DNS, WAF and CDN | Domain control, certificates, origin restrictions, cache behavior and required filtering rules. Keep the origin private until checks pass. |
| Email and SMS | Local recording service for development, SMTP or a messaging adapter for live delivery | Authorized senders, opt-outs, delivery status and duplicate prevention. Make live sending an explicit choice. |
| Recovery | On-demand local export plus off-node storage | Versioned inventory, application hooks, volume mapping, checksums and restore verification. Allow other backup tools and storage providers to supply these steps. |
| Observability | Embedded logs, metrics, alerts and optional [rollout checks](16m-app-observability.md) | Preserve scoped rollout verdicts, log access, resource metrics and autoscaling when changing providers. Keep OTLP ingestion, tracing and long-term storage external. |
| CI and CD | Ephemeral Jobs and [litecd](../litecd.md) | Git revision, build events, image digest and deployment state. Validate workflow and controller differences before transferring write access. |
| Git forge | Gitea with SQLite | Git refs, hooks and permissions. Inventory issues, pull requests, large files and other metadata requiring separate migration. |

Allow a self-hosted cluster to use a cloud service independently of its node provider or CCM. For example, keep the local registry as a cache, use a managed secret store and send encrypted backups to a second provider. Keep workload manifests stable through environment-specific configuration. Prefer standard Kubernetes integrations and optional provider adapters. Load only those in use. Scope short-lived credentials to the operation and namespace where possible, separating node pulls, application reads and backup writes.

Start with a CLI that renders standard manifests or a pinned chart and shows its diff. Record the owner and version of each managed object. Plan, validate, install or adopt, check health, upgrade, export and remove independently. Require explicit adoption of existing objects. Preserve external resources and retained data. Delegate continuous reconciliation to existing controllers. Avoid a new plugin runtime.

## Offline distribution

**Bootstrap.** Preload verified images for required services on eligible nodes or use an independent mirror. Keep cluster identity, data decryption and recovery keys available independently of any Pod they unlock. Bring up storage, API and networking first. Deploy dependencies by readiness, reject cycles and gate only consumers. Exercise a cold start without public internet, then repeat with a sealed secret store and an unavailable registry. Unrelated Pods and recovery access must still work.

Build an architecture-specific inventory covering binaries, OCI images, VM assets, charts, manifests, signatures, SBOMs, configuration templates and migration tools. Import into an empty host without credentials in the bundle. Distinguish dependencies needed to boot from those needed for one feature. Show disk and memory estimates before installation.

**Exit test.** Reapply an unchanged plan with no writes. Interrupt install and retry, reject missing assets before mutation, restore the last healthy revision after a failed upgrade and remove a service without touching adopted data. Run the same workload with a local service, a remote one and a hybrid configuration.

## Code and tests

[`src/integrations.rs`](../../src/integrations.rs) · [`src/cluster.rs`](../../src/cluster.rs) · [`src/install.rs`](../../src/install.rs)
