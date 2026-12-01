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
