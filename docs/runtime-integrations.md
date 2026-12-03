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

The agent runs exec probes and hooks through CRI `ExecSync` on the Unix socket, the same RPC the upstream kubelet uses for in-container commands. Interactive exec, attach and port forwarding use the loopback streaming listener. The fixture exercises both endpoints independently. [Kubernetes v1.33.13 kubelet](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_container.go) · [CRI v1 protocol](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cri-api/pkg/apis/runtime/v1/api.proto)

CRI exec probes send `timeoutSeconds` as the command deadline and allow two extra minutes for RPC setup, output draining and delivery of the result. A nonzero exit code or a runtime-reported command timeout counts toward the probe's failure threshold. The agent tries other execution errors up to three times and discards the sample if all attempts fail. [Kubernetes v1.33.13 probe retries](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/prober/prober.go#L120-L132) · [CRI client timeout handling](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cri-client/pkg/remote_runtime.go#L484-L516)

Each container spends its own shutdown budget on `preStop`. Native sidecars wait for application containers and stop in reverse declaration order while grace remains. A shorter deletion grace takes effect during shutdown. Explicit zero-grace deletion skips hooks and permits a two-second runtime stop window. [Kubernetes v1.33.13 termination order](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_termination_order.go) · [Kubelet stop grace](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_container.go#L776-L793)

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

## Helm and kubectl qualification

Run the same Spec 12 Piece 7 gate on a fresh pair of guests for each profile. Use a Linux build of the revision under test, stock Linux kubectl v1.33.13 and Helm v3.18.6 for the guest architecture, and `jq` on the host. Both guests need registry access for the digest-pinned BusyBox app and the fixture pause image in the CRI profile. The setup uses two 1 GiB, two-vCPU Ubuntu guests per run. Provision a separate `BENCH_WORK` for each profile and use available SSH and LAN ports.

| Gate profile | Sandbox and Pod network | Service DNS and forwarding |
| --- | --- | --- |
| `cri` | containerd 2.1.6 and runc 1.3.4. Containerd calls the CNI 1.8.0 plugins and owns attachment teardown via CRI. | litek8s |
| `crun` | litek8s creates the crun sandbox and calls the same CNI plugins directly, with the applied chain saved for teardown. | litek8s |
| `bundled` | litek8s uses crun, its bridge and file IPAM, and the WireGuard overlay. | litek8s |

Both external profiles use the configured LAN routes and the pinned bridge/portmap chain with host-local IPAM. CRI `StopPodSandbox` releases the network attachment. Direct CNI teardown invokes `DEL` in reverse order. [Kubernetes v1.33.13 sandbox lifecycle](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_sandbox.go) · [CNI spec 1.0.0](https://github.com/containernetworking/cni/blob/spec-v1.0.0/SPEC.md#deleting-an-attachment) · [Host-local v1.8.0 allocator](https://github.com/containernetworking/plugins/blob/v1.8.0/plugins/ipam/host-local/backend/disk/backend.go)

Run from the repository root with `LINUX_LITEK8S`, `LINUX_KUBECTL` and `LINUX_HELM` set to the respective Linux binaries. Repeat the block for `cri`, `crun` and `bundled`, changing the profile on the first line.

```bash
profile=cri
export BENCH_WORK="$PWD/target/spec12/piece7/$profile"
export BENCH_LAN_PORT=47800
set -o pipefail
bench/vm.sh up cria 2431 1024 2 192.168.77.31
bench/vm.sh up crib 2432 1024 2 192.168.77.32
bench/vm.sh scp cria "$LINUX_KUBECTL" /tmp/kubectl
bench/vm.sh scp cria "$LINUX_HELM" /tmp/helm
bench/vm.sh ssh cria 'sudo install -m 0755 /tmp/kubectl /tmp/helm /usr/local/bin/'
for node in cria crib; do
  bench/vm.sh ssh "$node" 'sudo apt-get update -qq && sudo apt-get install -y -qq crun iptables curl'
done
if [[ "$profile" != bundled ]]; then
  bench/vm.sh ssh cria "sudo bash -s -- $profile 10.42.0.0/24 10.42.1.0/24 192.168.77.32" < bench/integrations-network-node.sh
  bench/vm.sh ssh crib "sudo bash -s -- $profile 10.42.1.0/24 10.42.0.0/24 192.168.77.31" < bench/integrations-network-node.sh
fi
bench/spec12-runtime-e2e.sh "$profile" "$LINUX_LITEK8S" 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/vm.sh down crib
bench/vm.sh down cria
bench/vm.sh lanhub-stop
```

The gate installs, upgrades, rolls back and uninstalls the W1 chart. It checks cold image pulls, HTTP and exec probes, current and followed logs, exec stdin and exit codes, pod port forwarding, and requests to the remote Pod IP and Service DNS name. The peer Pod checks `postStart` exec and readiness recovery after a nonzero exit and a timed-out command. The gate compares live Pods with their allocator records and restarts the worker agent. In CRI mode it also stops containerd on each node in turn. After restart it checks the original Pod UIDs, IPs, IPAM owners and container IDs, and verifies that the same peer container responds to probes. At teardown each node's allocator must have released all Pod IPs. The bundled profile restarts the agent and reuses the surviving crun shims.

Retain each log with the build SHA and guest package versions. The protected guest data lives under `/var/lib/litek8s-external-network-fixture/test-<profile>`. Repeat on fresh guests to keep the cold-pull and ownership assertions meaningful. The separate Spec 11 combined fixture adds CSI and etcd to a runtime-owned CNI topology.
