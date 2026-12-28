# Platforms

| | dev clusters | server / node (`apiserver`, `agent`) | release binary |
|---|---|---|---|
| **macOS, Apple silicon** (13+) | yes, in a VM (Virtualization.framework) | for development only (Docker runtime) | `darwin-arm64`, VM guest included |
| **Linux x86_64 / aarch64, rootless** | yes, user-namespace sandbox (kernel ≥ 5.11, cgroup v2) | – | `linux-x86_64`, `linux-aarch64` (static) |
| **Linux, root with crun** | yes | yes: the intended server and node setup | same |
| macOS Intel, native Windows | no | no | – |
| Windows Server 2025, WSL 2 | tested as Linux root | single-node smoke test | `linux-x86_64` |
| FreeBSD 15.2, Linux ABI | blocked | API only, with `--no-node` | `linux-x86_64` |

Tested on Ubuntu 24.04 (arm64 and x86_64) and recent macOS on Apple
silicon. Ubuntu ≥ 23.10 needs `sudo "$(command -v litek8s)" dev setup` once
(AppArmor and unprivileged user namespaces).

On December 26, 2026, two disposable x86_64 guests on Fedora ran the pinned 0.2.29 Linux release. Windows Server 2025 Datacenter Evaluation build 26100.1742 used WSL 3.0.5.0, Ubuntu 24.04.5 and kernel `6.18.58.1-microsoft-standard-WSL2`. The CLI, authenticated readiness probe and ConfigMap operations passed. The Node became Ready. A BusyBox Pod reached Running with zero restarts and logged `WSL-POD-OK`. This covers Linux containers in WSL 2 only.

On FreeBSD 15.2-RELEASE, Linux compatibility ran the CLI and API. A ConfigMap survived server restart. Development cluster checks stopped at prerequisites including cgroup v2. Worker and Pod support remain unverified. See [Spec 16 qualification](spec16-qualification.md).
