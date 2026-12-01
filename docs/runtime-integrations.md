# External Pod runtimes and networking

The built-in runtime, networking and policy remain the default. Privileged Linux nodes can opt into containerd with runtime-owned CNI, or crun with direct CNI. Use a fresh node data directory for a change in runtime or network ownership. Drain the node and finish tearing down its old sandboxes and volumes before rejoining with the new profile.

The API server and its agents must use the same Pod network and policy profile. Litek8s assigns each node its Pod CIDR. Configure the selected network to allocate only from that CIDR and route between nodes. Litek8s continues to serve Kubernetes DNS and manage its Service proxy. Keep external Service proxies disabled with these profiles.

## Containerd

Use a dedicated containerd 2.x instance with CRI v1, a local Unix socket, cgroup v2 and a configured CNI network. The reference configuration uses containerd 2.1.6, runc 1.3.4 and CNI plugins 1.8.0. Run the containerd HTTP streaming server on a fixed loopback address. The default litek8s streaming address is `127.0.0.1:10010`. Set `--cri-stream-address` to the address you configured on containerd if it differs. [Containerd CRI configuration](https://github.com/containerd/containerd/blob/v2.1.6/docs/cri/config.md)

Pass these flags to `litek8s apiserver` and `litek8s agent` in addition to the usual node and join options.

```text
--runtime=cri
--cri-endpoint=unix:///run/containerd/containerd.sock
--pod-network=runtime
--policy-provider=none
```

The agent checks the runtime and CNI readiness conditions. Once running, it reports an outage on the Node condition and checks again on its heartbeat. Sandbox ownership is recorded in CRI labels and the node directory, so an agent restart can recover its own running Pods. Retain that directory across agent restarts.

The first CRI profile rejects Pod user namespaces, SELinux settings, custom `procMount`, `Localhost` seccomp, strict supplemental group policy and litek8s' untrusted-namespace profile. CRI WebSocket v4 streams have no independent stdin EOF signal. Interactive TTYs and commands that finish without waiting for stdin EOF are supported with the reference containerd streaming endpoint.

Pull Pod images from a registry, or import them separately with `ctr --namespace k8s.io images import`. The `litek8s dev` Docker API uses its existing image store. In a containerd cluster, use Kubernetes `imagePullSecrets` for private images and configure CA trust and registry mirrors on containerd.

## Direct CNI with crun

Pass these flags to the server and agents, adjusting the absolute paths for each node.

```text
--runtime=crun
--pod-network=cni
--cni-config=/etc/cni/net.d/10-litek8s.conflist
--cni-bin-dir=/opt/cni/bin
--policy-provider=none
```

The network list and binaries must be root-owned and writable only by root. Direct CNI accepts 0.4.0, 1.0.0 and 1.1.0 network lists. It persists the applied configuration and plugin result per sandbox for cleanup. Set `disableCheck` only when the selected chain does not implement `CHECK`.

The no-policy reference profiles report `litek8s.dev/pod-network-profile` as `runtime/none` or `cni/none`. To use routed CNI and external NetworkPolicy enforcement with crun, configure the pinned [kube-router profile](kube-router.md).

## Privileged two-node fixture

Create two isolated Linux guests on a shared LAN with the benchmark VM helper and install kubectl v1.33.13 on the first guest. With guests named `cria` and `crib` at `192.168.77.31` and `192.168.77.32`, run these commands from the repository root.

```bash
bench/vm.sh ssh cria 'sudo bash -s -- cri 10.42.0.0/24 10.42.1.0/24 192.168.77.32' < bench/integrations-network-node.sh
bench/vm.sh ssh crib 'sudo bash -s -- cri 10.42.1.0/24 10.42.0.0/24 192.168.77.31' < bench/integrations-network-node.sh
bench/integrations-network-e2e.sh cri /path/to/linux/litek8s
```

For direct CNI, use fresh guests with crun installed and replace `cri` with `crun`. The test runs NGINX 1.27.5 and BusyBox 1.36.1, checks DNS and traffic between nodes, exercises Service and Pod ports, uses logs and streams, and restarts the agent and selected runtime. Node and API files are isolated under `/var/lib/litek8s-external-network-fixture`. The fixture changes Linux routing and service state and is intended for disposable guests.

On 2026-11-30, the two-node Ubuntu 24.04.5 arm64 fixture exercised both the containerd 2.1.6 and crun 1.14.1 profiles with kubectl v1.33.13 and the same CNI plugins 1.8.0 network list. NGINX passed HTTP readiness, cross-node Pod traffic, DNS, ClusterIP, NodePort, LoadBalancer, HostPort, logs, port forwarding and resource metrics checks. The BusyBox containers exercised init completion, exec readiness and propagation of a nonzero exec exit code. Agent restarts preserved the NGINX container ID. Stopping containerd changed its Node to unready, and restarting containerd restored readiness and access to the same container.

The containerd profile also pulled BusyBox 1.36.1 from a loopback Distribution 2.8.2+ds1 registry using verified TLS and a generated Basic authentication credential. The same image failed with `ErrImagePull` before the Pod supplied a Kubernetes `imagePullSecret`. With kubectl v1.33.13, interactive `attach` delivered stdin to a BusyBox shell, returned its output, and changed the in-container terminal size from 31×101 to 43×123.

Run `bench/integrations-cri-auth-e2e.sh` as root inside the containerd fixture guest with the kubeconfig path and local Node name. It requires skopeo, OpenSSL and apache2-utils and temporarily restarts the fixture containerd. Run `bench/integrations-cri-stream-e2e.sh` from the benchmark host with Expect, the VM name and the kubeconfig path inside the guest.
