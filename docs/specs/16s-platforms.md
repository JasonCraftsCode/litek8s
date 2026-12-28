# Spec 16s · Platform qualification

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16d](16d-release-compatibility.md)

See the [Windows and FreeBSD guest results](../platforms.md) for the Linux release tested on Fedora.

## Support by role

Preserve [Linux production and Apple silicon development](../platforms.md). Prioritize the Linux build under WSL 2 on Windows and test FreeBSD separately. Track client, control-plane and worker support independently. Native [Windows workers](https://kubernetes.io/docs/concepts/windows/intro/) need Windows images, runtime and network semantics. Treat native BSD and macOS workloads as independent research.

1. Split platform-neutral remote operations from host-specific launchers. Test installation, TLS, kubeconfig and context selection, port forwarding, logs and read-only MCP against an isolated remote Linux cluster. Preserve the existing guard limiting MCP to litek8s targets.
2. Qualify a local Linux guest independently for each host and architecture. Check file sharing, network reachability, restart, resource reporting and uninstall. Advertise nested virtualization only after a real guest isolation test. Offer an explicitly selected remote KVM node when local support is missing.
3. Defer native workers to a separate decision per OS. Reuse the Pod runtime interface. Require honest node OS labels, compatible images and a tested isolation, volume and networking matrix before accepting placement.

## Windows and FreeBSD guests on Fedora

Use separate disposable guests and a fresh `LITEK8S_HOME` for each test. Record the guest image source, OS build, architecture and litek8s version or digest. Check the kubeconfig context and Docker socket before using clients.

- **Windows.** Verify WSL 2 with `wsl.exe --list --verbose` and record the Linux kernel from inside the distribution. Run the Linux binary there. Check the CLI, API readiness, Node readiness, a Pod and its logs separately. Report a nested virtualization failure separately from a litek8s failure. Label any WSL 1 results explicitly.
- **FreeBSD.** Identify whether the binary runs natively, through [Linux binary compatibility](https://docs.freebsd.org/en/books/handbook/linuxemu/) or inside a Linux VM. Check the CLI first. Record API and workload results separately for each environment.

**Exit test.** Publish pass, blocked and untested results separately for each role. Unsupported actions must stop before host mutation. Verify rollback of the launcher leaves existing clusters, contexts and volumes intact.

## Code and tests

[`src/dev/vm.rs`](../../src/dev/vm.rs) · [`src/dev/guest.rs`](../../src/dev/guest.rs) · [`src/kube/agent/runtime.rs`](../../src/kube/agent/runtime.rs) · [`tests/mcp.rs`](../../tests/mcp.rs)
