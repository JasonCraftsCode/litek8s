# Spec 16p · Git, builds and delivery

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16j](16j-agent-runs.md), [16l](16l-secrets-registry.md)

The [promotion tools](../spec16-qualification.md) verify a signed push payload, independently signed build evidence and a release approval before rendering a change against an exact Git input. A disposable Git test reverts the proposal. These offline tests use synthetic events and locally generated test keys.

## One repository to production

- **Forge and delivery.** Split Gitea, registry, runners and litecd out of the platform example. Start with a remote forge or Gitea with SQLite for a single instance. Launch isolated, ephemeral build Jobs from authenticated events. Keep signing and deployment rights out of untrusted builds. Promote immutable digests through Git and test rollback. Measure idle runner cost separately from builds.

Use one revision and one build ID across stages. Authenticate webhook deliveries, deduplicate retries and pin source and build inputs. Run untrusted changes in the isolated Job profile with no host Docker socket. Protect build caches by repository and trust level. Grant a separate publisher scoped write access after checks. Sign the resulting digest and record the source and SBOM.

Create a preview namespace with a deadline, quota and temporary route. Require approval before updating the environment repository. For [agent-proposed changes](16u-application-maintenance.md), independently verify human authorization or the applicable policy for the exact artifact and target. Have a single CD controller reconcile staging and production. Keep Git hosting, runner and delivery selectable independently. Use provider migration checks for hooks, secrets, refs, metadata and controller handoff.

**Exit test.** Replay the event, cancel a build and expire a preview. Verify cleanup, one publication per accepted build and no production credentials in untrusted jobs. Deploy the same digest from a local and a hosted forge in separate trials. Revert the Git change and verify the previous healthy digest serves traffic.

## Code and tests

[`examples/platform/README.md`](../../examples/platform/README.md) · [`examples/platform/smoke.sh`](../../examples/platform/smoke.sh) · [`examples/litecd`](../../examples/litecd)
