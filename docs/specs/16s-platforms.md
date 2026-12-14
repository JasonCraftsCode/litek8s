# Spec 16s · Platform qualification

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16d](16d-release-compatibility.md)

## Support by role

- **Platforms.** Preserve [Linux production and Apple silicon development](../platforms.md). Qualify remote CLI and MCP first on Windows, Intel Macs and FreeBSD, then Linux guests via WSL2 or a VM where available. Track install, networking, storage and virtualization separately. Native [Windows workers](https://kubernetes.io/docs/concepts/windows/intro/) need Windows images, runtime and network semantics. Treat native BSD and macOS workloads as independent research.

1. Split platform-neutral remote operations from host-specific launchers. Test installation, TLS, kubeconfig and context selection, port forwarding, logs and read-only MCP against an isolated remote Linux cluster. Preserve the existing guard limiting MCP to litek8s targets.
2. Qualify a local Linux guest independently for each host and architecture. Check file sharing, network reachability, restart, resource reporting and uninstall. Advertise nested virtualization only after a real guest isolation test. Offer an explicitly selected remote KVM node when local support is missing.
3. Defer native workers to a separate decision per OS. Reuse the Pod runtime interface. Require honest node OS labels, compatible images and a tested isolation, volume and networking matrix before accepting placement.

**Exit test.** Publish pass, blocked and untested results separately for each role. Unsupported actions must stop before host mutation. Verify rollback of the launcher leaves existing clusters, contexts and volumes intact.

## Code and tests

[`src/dev/vm.rs`](../../src/dev/vm.rs) · [`src/dev/guest.rs`](../../src/dev/guest.rs) · [`src/kube/agent/runtime.rs`](../../src/kube/agent/runtime.rs) · [`tests/mcp.rs`](../../tests/mcp.rs)
