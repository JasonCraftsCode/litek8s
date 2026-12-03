#!/usr/bin/env bash
# Run the same dual-stack workload on litek8s and stock Kubernetes v1.33.13.
# Use two fresh, already running disposable Ubuntu guests per invocation.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
usage() {
  echo "usage: BENCH_WORK=... $0 external LINUX_LITEK8S | upstream"
  echo 'Prepare two disposable Ubuntu guests on one LAN. See docs/kube-router.md.'
}
case "${1:-}" in
  --help) usage; exit 0 ;;
  external) [[ $# == 2 && -r "$2" ]] || { usage >&2; exit 2; } ;;
  upstream) [[ $# == 1 ]] || { usage >&2; exit 2; } ;;
  *) usage >&2; exit 2 ;;
esac
: "${BENCH_WORK:?set BENCH_WORK to the directory of the two disposable guests}"
target=$1
node_a=${NODE_A:-duala} node_b=${NODE_B:-dualb}
a_ip=${A_IP:-192.168.77.41} b_ip=${B_IP:-192.168.77.42}
a_v6=fd77:77:77::41 b_v6=fd77:77:77::42
pods_v4=10.42.0.0/16 pods_v6=fd42:42:42::/56
services_v4=10.43.0.0/16 services_v6=fd43:43:43::/112
version=v1.33.13
state=/var/lib/litek8s-dual-stack-fixture
net=/var/lib/litek8s-external-network-fixture
cri=unix:///run/litek8s-external-network-fixture/containerd.sock
image=busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662

vm() { "$here/vm.sh" "$@"; }
on_a() { vm ssh "$node_a" "$@"; }
on_b() { vm ssh "$node_b" "$@"; }
remote() { local node=$1; shift; vm ssh "$node" "sudo bash -se -- $(printf '%q ' "$@")"; }
log() { printf '[dual-stack %s] %s\n' "$target" "$*" >&2; }
poll() {
  local deadline=$((SECONDS + $1)); shift
  until "$@"; do ((SECONDS < deadline)) || return 1; sleep 2; done
}

if [[ "$target" == external ]]; then kubeconfig="$state/admin.conf"; else kubeconfig=/etc/kubernetes/admin.conf; fi
k() { on_a "sudo timeout --kill-after=5s 210s $state/kubectl --kubeconfig=$kubeconfig $(printf '%q ' "$@")"; }

# Both profiles use the same bridge, host-local and portmap plugin binaries.
# kube-router owns Pod routes and policy. kube-proxy owns Service forwarding.
prepare_node() {
  local node=$1 lan_ip=$2 lan_v6=$3 local_v4=$4 local_v6=$5 runtime=crun
  if [[ "$target" == upstream ]]; then runtime=cri; fi
  remote "$node" "$state" "$target" <<'GUEST'
set -euo pipefail
state=$1 target=$2
test ! -e "$state"
test ! -e /etc/kubernetes/kubelet.conf
test -z "$(ss -Hln 'sport = :6443')"
[[ $(uname -s) == Linux && -f /sys/fs/cgroup/cgroup.controllers ]]
export DEBIAN_FRONTEND=noninteractive
apt-get -qq update
apt-get -qy install ca-certificates curl gpg iproute2 ipset iptables jq
if [[ "$target" == external ]]; then apt-get -qy install crun; fi
install -d -m 0700 "$state"
GUEST
  remote "$node" "$runtime" "$local_v4" < "$here/integrations-network-node.sh"
  remote "$node" "$state" "$net" "$target" "$version" "$lan_ip" "$lan_v6" "$local_v4" "$local_v6" <<'GUEST'
set -euo pipefail
state=$1 net=$2 target=$3 version=$4 lan_ip=$5 lan_v6=$6 local_v4=$7 local_v6=$8
iface=$(ip -o -4 addr show | awk -v addr="$lan_ip" '{split($4, ip, "/"); if (ip[1] == addr) print $2}')
[[ -n "$iface" ]]
ip -6 address add "$lan_v6/64" dev "$iface" nodad
modprobe br_netfilter
sysctl -qw net.ipv4.ip_forward=1 net.ipv6.conf.all.forwarding=1 \
  net.bridge.bridge-nf-call-iptables=1 net.bridge.bridge-nf-call-ip6tables=1
# Supply one host-local range per family. Store CNI state on each guest.
cat > "$net/cni/net.d/10-litek8s.conflist.new" <<JSON
{
  "cniVersion": "1.0.0",
  "name": "spec12-dual-stack",
  "plugins": [
    {"type":"bridge", "bridge":"kube-bridge", "isGateway":true, "hairpinMode":true,
     "ipam":{"type":"host-local", "dataDir":"$state/ipam",
       "ranges":[[{"subnet":"$local_v4"}],[{"subnet":"$local_v6"}]],
       "routes":[{"dst":"0.0.0.0/0"},{"dst":"::/0"}]}},
    {"type":"portmap", "capabilities":{"portMappings":true}, "snat":true}
  ]
}
JSON
mv "$net/cni/net.d/10-litek8s.conflist.new" "$net/cni/net.d/10-litek8s.conflist"
case $(uname -m) in
  aarch64)
    arch=arm64
    router_sha=8b8f2431635f8194804c2c2cd318016dcabdcba21c5b709cba93e031377e29de
    proxy_sha=3ddae5187df21ca988b3dabc5c21248f8e769f930bd262618c63a0a327a8de74
    ;;
  x86_64)
    arch=amd64
    router_sha=d43aa158e5c41f9a62add1d05f6f98cffdfd5bb11af249f821f1305a12a35c36
    proxy_sha=2253fdb7715d58cf8d27c0a526bece9d3a2db3fce39471db212f5de136575e44
    ;;
  *) exit 2 ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
download() { curl -fsSL --retry 3 --max-time 180 -o "$2" "$1"; }
router="kube-router_2.10.0_linux_$arch.tar.gz"
download "https://github.com/cloudnativelabs/kube-router/releases/download/v2.10.0/$router" "$router"
printf '%s  %s\n' "$router_sha" "$router" | sha256sum -c -
tar -xzf "$router"
install -m 0755 kube-router "$state/kube-router"
url="https://dl.k8s.io/release/$version/bin/linux/$arch"
download "$url/kubectl" kubectl
download "$url/kubectl.sha256" kubectl.sha256
printf '%s  kubectl\n' "$(cat kubectl.sha256)" | sha256sum -c -
install -m 0755 kubectl "$state/kubectl"
if [[ "$target" == external ]]; then
  download "$url/kube-proxy" kube-proxy
  printf '%s  kube-proxy\n' "$proxy_sha" | sha256sum -c -
  install -m 0755 kube-proxy "$state/kube-proxy"
  [[ $("$state/kube-proxy" --version) == "Kubernetes $version" ]]
else
  export DEBIAN_FRONTEND=noninteractive
  repo=https://pkgs.k8s.io/core:/stable:/v1.33/deb
  install -d -m 0755 /etc/apt/keyrings
  curl -fsSL --retry 3 "$repo/Release.key" | gpg --dearmor -o /etc/apt/keyrings/spec12-dual-stack.gpg
  chmod 0644 /etc/apt/keyrings/spec12-dual-stack.gpg
  printf 'deb [signed-by=/etc/apt/keyrings/spec12-dual-stack.gpg] %s/ /\n' "$repo" >/etc/apt/sources.list.d/spec12-dual-stack.list
  apt-get -qq update
  apt-get -qy install "kubeadm=${version#v}-1.1" "kubelet=${version#v}-1.1" "kubectl=${version#v}-1.1" \
    cri-tools=1.33.0-1.1 kubernetes-cni=1.6.0-1.1
  swapoff -a
  systemctl enable kubelet
  systemctl restart litek8s-fixture-containerd
fi
GUEST
}

log 'preparing the two Linux nodes'
prepare_node "$node_a" "$a_ip" "$a_v6" 10.42.0.0/24 fd42:42:42::/64
prepare_node "$node_b" "$b_ip" "$b_v6" 10.42.1.0/24 fd42:42:42:1::/64

if [[ "$target" == external ]]; then
  for node in "$node_a" "$node_b"; do
    vm scp "$node" "$2" /home/bench/litek8s-piece20
    vm ssh "$node" "sudo install -m 0755 /home/bench/litek8s-piece20 $state/litek8s"
  done
  flags=(--runtime=crun --pod-network=cni --policy-provider=external --external-policy-provider=kube-router
    --service-dataplane=external --cni-config="$net/cni/net.d/10-litek8s.conflist" --cni-bin-dir="$net/cni/bin")
  on_a "sudo systemd-run --unit=spec12-dual-server --property=Delegate=yes --setenv=LITEK8S_HOME=$state/home \
    $state/litek8s apiserver --listen=0.0.0.0:6443 --data-dir=$state/api --kubeconfig=$kubeconfig \
    --node-name=$node_a --node-ip=$a_ip --node-ip-v6=$a_v6 --cluster-dns=$a_ip:53 --in-cluster-port=0 \
    --cluster-cidr=$pods_v4 --cluster-cidr-v6=$pods_v6 --service-cidr-v6=$services_v6 $(printf '%q ' "${flags[@]}")"
  poll 75 k get --raw /readyz
  {
    printf 'LITEK8S_TOKEN='
    on_a "sudo cat $state/api/agent-token"
    printf '\n'
  } | on_b "sudo sh -c 'umask 077; cat > $state/agent.env'"
  on_b "sudo systemd-run --unit=spec12-dual-agent --property=Delegate=yes --setenv=LITEK8S_HOME=$state/home \
    -p EnvironmentFile=$state/agent.env $state/litek8s agent --join=https://$a_ip:6443 \
    --node-dir=$state/agent --node-name=$node_b --node-ip=$b_ip --node-ip-v6=$b_v6 $(printf '%q ' "${flags[@]}")"
else
  on_a 'sudo kubeadm init --config /dev/stdin --skip-token-print' <<YAML
apiVersion: kubeadm.k8s.io/v1beta4
kind: InitConfiguration
localAPIEndpoint:
  advertiseAddress: $a_ip
nodeRegistration:
  name: $node_a
  criSocket: $cri
  taints: []
  kubeletExtraArgs:
  - name: node-ip
    value: "$a_ip,$a_v6"
---
apiVersion: kubeadm.k8s.io/v1beta4
kind: ClusterConfiguration
kubernetesVersion: $version
controlPlaneEndpoint: "$a_ip:6443"
networking:
  podSubnet: "$pods_v4,$pods_v6"
  serviceSubnet: "$services_v4,$services_v6"
---
apiVersion: kubeproxy.config.k8s.io/v1alpha1
kind: KubeProxyConfiguration
mode: iptables
clusterCIDR: "$pods_v4,$pods_v6"
YAML
  token=$(on_a 'sudo kubeadm token create --ttl 15m')
  ca=$(on_a "sudo openssl x509 -pubkey -in /etc/kubernetes/pki/ca.crt | openssl pkey -pubin -outform DER | sha256sum | cut -d ' ' -f1")
  on_b 'sudo kubeadm join --config /dev/stdin' <<YAML
apiVersion: kubeadm.k8s.io/v1beta4
kind: JoinConfiguration
discovery:
  bootstrapToken:
    token: $token
    apiServerEndpoint: "$a_ip:6443"
    caCertHashes: ["sha256:$ca"]
nodeRegistration:
  name: $node_b
  criSocket: $cri
  kubeletExtraArgs:
  - name: node-ip
    value: "$b_ip,$b_v6"
YAML
  on_a "sudo kubeadm token delete $token"
  k version -o json | jq -e --arg v "$version" '.serverVersion.gitVersion == $v'
  k -n kube-system get daemonset kube-proxy -o json | jq -e --arg v "$version" \
    '.spec.template.spec.containers[] | select(.name == "kube-proxy") | .image == ("registry.k8s.io/kube-proxy:" + $v)'
fi

node_has_cidrs() {
  k get "node/$1" -o json | jq -e --arg v4 "$2" --arg v6 "$3" --arg ip "$4" --arg ipv6 "$5" '
    .spec.podCIDR == $v4 and .spec.podCIDRs == [$v4, $v6] and
    [.status.addresses[] | select(.type == "InternalIP").address] == [$ip, $ipv6]'
}
poll 90 node_has_cidrs "$node_a" 10.42.0.0/24 fd42:42:42::/64 "$a_ip" "$a_v6"
poll 90 node_has_cidrs "$node_b" 10.42.1.0/24 fd42:42:42:1::/64 "$b_ip" "$b_v6"
# Prepare a standalone config on the server and copy it to the worker over SSH.
# Stock kubeadm already targets the advertised LAN address with a matching SAN.
prepare_dataplane_config() {
  remote "$node_a" "$state" "$kubeconfig" "$target" "$a_ip" <<'GUEST'
set -euo pipefail
umask 077
state=$1 kubeconfig=$2 target=$3 server_ip=$4
tmp=$(mktemp "$state/.dataplane.conf.XXXXXX")
trap 'rm -f "$tmp"' EXIT
kubectl="$state/kubectl"
"$kubectl" --kubeconfig="$kubeconfig" config view --minify --raw --flatten > "$tmp"
if [[ "$target" == external ]]; then
  cluster=$("$kubectl" --kubeconfig="$tmp" config view --minify -o 'jsonpath={.contexts[0].context.cluster}')
  test -n "$cluster"
  "$kubectl" --kubeconfig="$tmp" config set-cluster "$cluster" --server="https://$server_ip:6443" \
    --tls-server-name=kubernetes.default.svc >/dev/null
fi
mv -f "$tmp" "$state/dataplane.conf"
GUEST
}
log "preparing the dataplane kubeconfig on $node_a"
poll 30 prepare_dataplane_config

copy_dataplane_config() {
  # Keep the two SSH operations separate so either failure can be retried.
  local config
  config=$(on_a "sudo cat '$state/dataplane.conf'") && [[ -n "$config" ]] &&
    on_b "sudo sh -ec 'umask 077; cat > $state/dataplane.conf'" <<< "$config"
}
log "copying the dataplane kubeconfig to $node_b"
poll 30 copy_dataplane_config
dataplane_api_ready() {
  vm ssh "$1" "sudo $state/kubectl --kubeconfig=$state/dataplane.conf --request-timeout=5s get --raw /readyz >/dev/null"
}

for node in "$node_a" "$node_b"; do
  log "checking dataplane API access from $node"
  poll 30 dataplane_api_ready "$node"
  log "starting kube-router on $node"
  vm ssh "$node" "sudo systemd-run --unit=spec12-dual-router $state/kube-router \
    --hostname-override=$node --kubeconfig=$state/dataplane.conf --enable-ipv6=true \
    --run-router=true --run-firewall=true --run-service-proxy=false --run-loadbalancer=false \
    --enable-cni=false --enable-pod-egress=false --enable-overlay=false \
    --service-cluster-ip-range=$services_v4,$services_v6 \
    --health-addr=127.0.0.1 --health-port=20244 --metrics-addr=127.0.0.1 --metrics-port=20245 \
    --routes-sync-period=5s --iptables-sync-period=5s"
  if [[ "$target" == external ]]; then
    vm ssh "$node" "sudo systemd-run --unit=spec12-dual-proxy $state/kube-proxy \
      --hostname-override=$node --kubeconfig=$state/dataplane.conf --proxy-mode=iptables \
      --cluster-cidr=$pods_v4,$pods_v6 --healthz-bind-address=127.0.0.1:10256"
  fi
done

k wait --for=condition=Ready "node/$node_a" "node/$node_b" --timeout=150s
if [[ "$target" == upstream ]]; then k -n kube-system rollout status deployment/coredns --timeout=150s; fi
k version --client -o json | jq -e --arg v "$version" '.clientVersion.gitVersion == $v'

# shellcheck source=bench/spec12-dual-stack-workload.sh
source "$here/spec12-dual-stack-workload.sh"
