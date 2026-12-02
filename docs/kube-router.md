# Routed CNI with kube-router NetworkPolicy

The `cni/kube-router` profile uses kube-router v2.10.0 as a host daemon on each privileged Linux node. litek8s allocates Node Pod CIDRs and crun invokes the CNI bridge, host-local IPAM and portmap chain. kube-router advertises Pod routes with BGP and enforces NetworkPolicy. litek8s provides Service forwarding and DNS for `10.43.0.0/16`.

Configure each node's CNI bridge as `kube-bridge` and configure host-local with that node's assigned Pod CIDR. Enable IPv4 forwarding and `br_netfilter` with `net.bridge.bridge-nf-call-iptables=1`. Install `ipset` and `iptables` on the host. The reference topology uses two nodes on one LAN, with the Node InternalIP on that LAN and TCP port 179 available between the nodes. Configure Pod egress masquerading outside the cluster Pod CIDR.

Select this profile on the API server and on every agent. Use separate node state directories when switching profiles.

```bash
--runtime=crun --pod-network=cni --policy-provider=external \
  --external-policy-provider=kube-router \
  --cni-config=/etc/cni/net.d/10-litek8s.conflist --cni-bin-dir=/opt/cni/bin
```

Run the pinned kube-router binary as a privileged host service. Give it a protected kubeconfig with the upstream kube-router permissions and use its litek8s Node name for `--hostname-override`.

```bash
kube-router --kubeconfig=/etc/kube-router/kubeconfig --hostname-override="$NODE_NAME" \
  --run-router=true --run-firewall=true --run-service-proxy=false --run-loadbalancer=false \
  --enable-cni=false --enable-pod-egress=false --enable-overlay=false \
  --service-cluster-ip-range=10.43.0.0/16 \
  --health-addr=127.0.0.1 --health-port=20244 \
  --metrics-addr=127.0.0.1 --metrics-port=20245 \
  --routes-sync-period=5s --iptables-sync-period=5s
```

The node joins before kube-router starts so its controllers can read the assigned Pod CIDR. Node readiness requires kube-router's health endpoint, the pinned version, a completed route sync and a completed IPv4 firewall restore. The agent holds Pod starts while the provider is unready and resumes when it recovers. The Node's `litek8s.dev/pod-network-profile` annotation reports `cni/kube-router`.

On two disposable Ubuntu guests on the same LAN, run `BENCH_WORK=/path/to/fixture bench/integrations-network-policy-e2e.sh /path/to/linux/litek8s`. The guests need crun, ipset, iptables, curl and jq. The fixture installs kube-router v2.10.0, CNI plugins v1.8.0 and kubectl v1.33.13. It checks cross-node Pod and Service traffic, NetworkPolicy deny and allow rules, and node readiness during a provider restart.

The fixture passed on two Ubuntu 24.04.5 arm64 guests with Linux 6.8.0-147 and crun 1.14.1. NGINX 1.28.0-alpine passed HTTP readiness, DNS, ClusterIP, NodePort, LoadBalancer and HostPort checks. BusyBox 1.36.1 clients verified ingress denial and selective allowance over the BGP-learned route. Stopping kube-router made the worker unready, and restarting it restored both readiness and policy enforcement. Both nodes reclaimed their Pod IP allocations after cleanup.

See the upstream [kube-router user guide](https://www.kube-router.io/docs/user-guide/) and [controller health checks](https://www.kube-router.io/docs/health/).

## External dual-stack profile

A fresh, single-server litek8s cluster can use the same direct CNI chain with
both IPv4 and IPv6. Use crun, CNI plugins **v1.8.0**, kube-router **v2.10.0**
for BGP and NetworkPolicy, and stock kube-proxy **v1.33.13** in iptables mode
for Service forwarding. Configure IPv4 and IPv6 on the node LAN, allow BGP
between the nodes, and enable forwarding and bridge netfilter for both
families. Each host-local configuration needs one range for each assigned
Node Pod CIDR and default routes for both families.

Use the profile flags above on the server and agents, adding
`--service-dataplane=external` and each node's `--node-ip-v6`. The server
also takes both `--cluster-cidr-v6` and `--service-cidr-v6`. IPv4 remains
the primary Node and Pod family. For example, a server can use:

```bash
--node-ip=192.168.77.41 --node-ip-v6=fd77:77:77::41 \
  --cluster-cidr=10.42.0.0/16 --node-cidr-mask-size=24 \
  --cluster-cidr-v6=fd42:42:42::/56 --node-cidr-mask-size-v6=64 \
  --service-cidr-v6=fd43:43:43::/112 --service-dataplane=external \
  --cluster-dns=192.168.77.41:53
```

Use `--enable-ipv6=true` on kube-router and pass
`--service-cluster-ip-range=10.43.0.0/16,fd43:43:43::/112`. Keep its Service
proxy disabled. Use `--cluster-cidr=10.42.0.0/16,fd42:42:42::/56` on
kube-proxy. Allow both IP families through host firewalls as required by the
workload. Runtime mode, Pod CIDRs and Service CIDRs are fixed for the life of
this profile. Provision a fresh cluster and move workloads to switch back
to bundled networking.

Services default to IPv4 `SingleStack`. Use `PreferDualStack` or
`RequireDualStack` to request both families and `ipFamilies` to choose the
Service's primary family. The legacy Endpoints object follows that primary
family. EndpointSlices partition backends by address type. The built-in
resolver serves A and AAAA answers for ClusterIP and headless Services over
the configured DNS socket. The bootstrap API Service and DNS transport use
IPv4 in this profile.

Run the same workload on separate pairs of fresh Ubuntu 24.04 Linux guests
on a private LAN with outbound access to the pinned component and image
registries. The script uses the guests already present in `BENCH_WORK`. It
expects `duala` and `dualb` with IPv4 addresses `192.168.77.41` and
`192.168.77.42` by default. Override `NODE_A`, `NODE_B`, `A_IP`, and
`B_IP` to match the prepared pair. Use an unoccupied IPv6 LAN prefix
`fd77:77:77::/64`. The script provisions system services and host routes,
then deletes the workload namespace. Dispose of the guests after collecting
logs and measurements.

```bash
BENCH_WORK=/path/to/litek8s-guests bench/spec12-dual-stack-e2e.sh external /path/to/linux/litek8s
BENCH_WORK=/path/to/upstream-guests bench/spec12-dual-stack-e2e.sh upstream
```

Both targets check cross-node Pod IPs, IPv4 and IPv6 ClusterIPs and NodePorts,
A and AAAA records for VIPs and headless endpoints, NetworkPolicy deny and
allow, kube-proxy's forwarding rules, and the default IPv4 Service path.
The upstream target provisions kubeadm and kubelet v1.33.13 with the same
CNI and policy profile. Linux and performance qualification are pending.

- [kube-router v2.10.0 dual-stack configuration](https://github.com/cloudnativelabs/kube-router/blob/v2.10.0/docs/ipv6.md)
- [Kubernetes v1.33.13 Service allocation](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/registry/core/service/storage/alloc.go)
