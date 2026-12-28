# Spec 16h · Artifact and image trust

**Opt-in implementation** · See the [host policy](../install.md#pin-an-offline-host-policy)
and [image grants](../registries.md#authorize-pod-images). The default cache
is still shared. The [Linux ARM64 trial](../spec16-qualification.md) denied cached use by another namespace, after revocation and after namespace recreation. External runtimes still need verification.

[Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md), [16d](16d-release-compatibility.md)

## Two independent checks

Extend [release verification](../install.md) to the exact executable, guest kernel, root image, helpers, offline bundles and updates selected for a host. Record the digest, platform, signer, provenance and SBOM reference. Verify a pinned trust policy before staging and again before activation. Support offline trust roots, key rotation and revocation. Integrate optional external scanners and keep findings tied to the digest.

The [current image cache](../limitations.md) is shared on a node. Separate permission to use an image from verification of its contents. Resolve tags to immutable digests and check the workload's grant on cache hits, image volumes and init or debug containers too. Scope grants to cluster, namespace UID, workload identity, repository, digest, policy revision and expiry. Keep credentials out of records. Support explicitly approved preloaded images in disconnected installations.

**Exit test.** Warm the cache in one namespace and prove a second cannot start the same private image without its own grant. Test revocation, namespace recreation, changed tags, offline expiry and a modified bundle. Preserve the running verified version on failed activation. Never revert to an untrusted artifact.

## Code and tests

[`install.sh`](../../install.sh) · [`src/registries.rs`](../../src/registries.rs) · [`src/kube/agent/pod.rs`](../../src/kube/agent/pod.rs) · [`src/kube/agent/crun/image.rs`](../../src/kube/agent/crun/image.rs)
