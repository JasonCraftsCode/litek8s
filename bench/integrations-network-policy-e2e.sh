#!/usr/bin/env bash
# Exercise kube-router on two disposable Ubuntu guests with crun, ipset,
# iptables, curl and jq. The guests must be on the same test LAN.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
binary=${1:?usage: integrations-network-policy-e2e.sh LINUX_LITEK8S}
node_a=${NODE_A:-policya}
node_b=${NODE_B:-policyb}
a_ip=${A_IP:-192.168.77.41}
b_ip=${B_IP:-192.168.77.42}
state=/var/lib/litek8s-kube-router-fixture
net=/var/lib/litek8s-external-network-fixture
flags="--runtime=crun --pod-network=cni --policy-provider=external --external-policy-provider=kube-router --cni-config=$net/cni/net.d/10-litek8s.conflist --cni-bin-dir=$net/cni/bin"

vm() { "$here/vm.sh" "$@"; }
on_a() { vm ssh "$node_a" "$@"; }
on_b() { vm ssh "$node_b" "$@"; }
k() { on_a "sudo $state/kubectl --kubeconfig=$state/admin.conf $(printf '%q ' "$@")"; }
ns() { k -n kube-router-e2e "$@"; }

prepare() {
  local node=$1 subnet=$2
  # No static peer route. BGP must learn the other Pod subnet.
  vm ssh "$node" "sudo bash -se -- crun '$subnet'" < "$here/integrations-network-node.sh"
  vm scp "$node" "$binary" /home/bench/litek8s-policy-fixture
  vm ssh "$node" "sudo bash -se -- '$state' '$net'" <<'EOF'
state=$1 net=$2
modprobe br_netfilter
sysctl -qw net.bridge.bridge-nf-call-iptables=1
install -d -m 0700 "$state"
install -m 0755 /home/bench/litek8s-policy-fixture "$state/litek8s"
sed -i 's/"lkcni0"/"kube-bridge"/' "$net/cni/net.d/10-litek8s.conflist"
case $(uname -m) in
  aarch64) arch=arm64; sha=8b8f2431635f8194804c2c2cd318016dcabdcba21c5b709cba93e031377e29de ;;
  x86_64) arch=amd64; sha=d43aa158e5c41f9a62add1d05f6f98cffdfd5bb11af249f821f1305a12a35c36 ;;
  *) exit 2 ;;
esac
archive="kube-router_2.10.0_linux_$arch.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
curl -fsSL --retry 3 "https://github.com/cloudnativelabs/kube-router/releases/download/v2.10.0/$archive" -o "$archive"
printf '%s  %s\n' "$sha" "$archive" | sha256sum -c -
tar -xzf "$archive"
install -m 0755 kube-router "$state/kube-router"
kubectl_url="https://dl.k8s.io/release/v1.33.13/bin/linux/$arch/kubectl"
curl -fsSL --retry 3 "$kubectl_url" -o kubectl
curl -fsSL --retry 3 "$kubectl_url.sha256" -o kubectl.sha256
printf '%s  kubectl\n' "$(cat kubectl.sha256)" | sha256sum -c -
install -m 0755 kubectl "$state/kubectl"
EOF
}

prepare "$node_a" 10.42.0.0/24
prepare "$node_b" 10.42.1.0/24
on_a "sudo systemd-run --unit=litek8s-kube-router-server --property=Delegate=yes --setenv=LITEK8S_HOME=$state/home \
    $state/litek8s apiserver --listen=0.0.0.0:6443 --data-dir=$state/api --kubeconfig=$state/admin.conf \
    --node-name=$node_a --node-ip=$a_ip --cluster-dns=$a_ip:53 --in-cluster-port=0 $flags"
for _ in $(seq 60); do k get --raw /readyz >/dev/null 2>&1 && break; sleep 1; done
k get --raw /readyz
{
  printf 'LITEK8S_TOKEN='
  on_a "sudo cat $state/api/agent-token"
  printf '\n'
} | on_b "sudo sh -c 'umask 077; cat > $state/agent.env'"
on_b "sudo systemd-run --unit=litek8s-kube-router-agent --property=Delegate=yes --setenv=LITEK8S_HOME=$state/home \
    -p EnvironmentFile=$state/agent.env $state/litek8s agent --join=https://$a_ip:6443 --node-dir=$state/agent --node-name=$node_b --node-ip=$b_ip $flags"
k wait "node/$node_a" --for=condition=Ready=false --timeout=60s
for _ in $(seq 60); do k get "node/$node_b" >/dev/null 2>&1 && break; sleep 1; done
k wait "node/$node_b" --for=condition=Ready=false --timeout=60s

# The kubeconfig is confined to these disposable privileged guests.
on_a "sudo cat $state/admin.conf" | sed "s#server: https://127.0.0.1:6443#server: https://$a_ip:6443\\
    tls-server-name: kubernetes.default.svc#" | on_b "sudo sh -c 'umask 077; cat > $state/admin.conf'"

router_flags='--run-router=true --run-firewall=true --run-service-proxy=false --run-loadbalancer=false --enable-cni=false --enable-pod-egress=false --enable-overlay=false --service-cluster-ip-range=10.43.0.0/16 --health-addr=127.0.0.1 --health-port=20244 --metrics-addr=127.0.0.1 --metrics-port=20245 --routes-sync-period=5s --iptables-sync-period=5s'
for node in "$node_a" "$node_b"; do
  vm ssh "$node" "sudo tee /etc/systemd/system/litek8s-kube-router.service >/dev/null" <<EOF
[Service]
ExecStart=$state/kube-router --hostname-override=$node --kubeconfig=$state/admin.conf $router_flags
EOF
  vm ssh "$node" 'sudo systemctl daemon-reload && sudo systemctl start litek8s-kube-router'
done
k wait "node/$node_a" "node/$node_b" --for=condition=Ready --timeout=120s
for node in "$node_a" "$node_b"; do
  [[ $(k get node "$node" -o 'jsonpath={.metadata.annotations.litek8s\.dev/pod-network-profile}') == cni/kube-router ]]
done
on_a "sudo $state/kube-router --version"
k version
k create namespace kube-router-e2e
trap 'k delete namespace kube-router-e2e --wait=false >/dev/null 2>&1 || true' EXIT
ns apply -f - <<EOF
apiVersion: v1
kind: Pod
metadata: {name: web, labels: {app: web}}
spec:
  nodeName: $node_b
  containers:
  - name: nginx
    image: nginx:1.28.0-alpine
    ports: [{containerPort: 80, hostPort: 18080}]
    readinessProbe: {httpGet: {path: /, port: 80}, periodSeconds: 1}
---
apiVersion: v1
kind: Service
metadata: {name: web}
spec:
  type: NodePort
  selector: {app: web}
  ports: [{port: 80, targetPort: 80, nodePort: 31080}]
---
apiVersion: v1
kind: Service
metadata: {name: web-lb}
spec:
  type: LoadBalancer
  selector: {app: web}
  ports: [{port: 18081, targetPort: 80}]
EOF
for client in allowed denied; do
  ns run "$client" --image=busybox:1.36.1 --labels="client=$client" --restart=Never \
    --overrides="{\"spec\":{\"nodeName\":\"$node_a\"}}" --command -- sleep 3600
done
ns wait pod/web pod/allowed pod/denied --for=condition=Ready --timeout=180s
ip=$(ns get pod web -o jsonpath='{.status.podIP}')
fetch() { ns exec "$1" -- wget -T 2 -qO- "http://$2" | grep -q 'Welcome to nginx'; }
wait_for() {
  local deadline=$((SECONDS + 60))
  until "$@"; do ((SECONDS < deadline)) || return 1; sleep 1; done
}
wait_for fetch allowed "$ip"
wait_for fetch denied web.kube-router-e2e.svc.cluster.local
on_a "curl -fsS http://$a_ip:31080/ && curl -fsS http://$b_ip:18080/ && curl -fsS http://$b_ip:18081/" | grep -F 'Welcome to nginx'
on_a "ip route get '$ip'"

ns apply -f - <<'EOF'
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: web}
spec:
  podSelector: {matchLabels: {app: web}}
  policyTypes: [Ingress]
  ingress: []
EOF
denied() {
  local result
  # The Pod shell receives the destination as its first argument.
  # shellcheck disable=SC2016
  result=$(ns exec "$1" -- sh -c 'if wget -T 2 -qO /dev/null "$1"; then echo reached; else echo blocked; fi' sh "http://$ip")
  [[ "$result" == blocked ]]
}
wait_for denied allowed
wait_for denied denied
ns patch networkpolicy web --type merge -p '{"spec":{"ingress":[{"from":[{"podSelector":{"matchLabels":{"client":"allowed"}}}]}]}}'
wait_for fetch allowed "$ip"
denied denied
on_b 'sudo systemctl stop litek8s-kube-router'
k wait "node/$node_b" --for=condition=Ready=false --timeout=60s
on_b 'sudo systemctl start litek8s-kube-router'
k wait "node/$node_b" --for=condition=Ready --timeout=90s
wait_for fetch allowed "$ip"
denied denied
k delete namespace kube-router-e2e --timeout=150s
trap - EXIT
for node in "$node_a" "$node_b"; do
  vm ssh "$node" "sudo bash -c 'for _ in \$(seq 60); do ! find $net/ipam -name \"10.42.*\" -print -quit | grep -q . && exit 0; sleep 1; done; exit 1'"
done
echo 'kube-router BGP routing, litek8s Service and DNS, deny and allow policy, and dependency recovery passed'
