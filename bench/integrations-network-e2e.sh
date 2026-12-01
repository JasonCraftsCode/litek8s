#!/usr/bin/env bash
# Exercise two disposable nodes provisioned by integrations-network-node.sh.
# NODE_A/NODE_B are bench/vm.sh names; A_IP/B_IP are their shared LAN IPs.
# The supplied Linux litek8s binary is copied into the two fixture guests.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
profile=${1:?usage: integrations-network-e2e.sh cri|crun LINUX_LITEK8S}
binary=${2:?Linux litek8s executable is required}
node_a=${NODE_A:-cria}
node_b=${NODE_B:-crib}
a_ip=${A_IP:-192.168.77.31}
b_ip=${B_IP:-192.168.77.32}
[[ "$profile" == cri || "$profile" == crun ]]
dir=/var/lib/litek8s-external-network-fixture
state="$dir/test-$profile"
runtime_args="--runtime=cri --pod-network=runtime --policy-provider=none --cri-endpoint=unix:///run/litek8s-external-network-fixture/containerd.sock"
network_profile=runtime/none
if [[ "$profile" == crun ]]; then
  runtime_args="--runtime=crun --pod-network=cni --policy-provider=none --cni-config=$dir/cni/net.d/10-litek8s.conflist --cni-bin-dir=$dir/cni/bin"
  network_profile=cni/none
fi

vm() { "$here/vm.sh" "$@"; }
on_a() { vm ssh "$node_a" "$@"; }
on_b() { vm ssh "$node_b" "$@"; }
k() { on_a "sudo kubectl --kubeconfig=$state/kubeconfig $(printf '%q ' "$@")"; }
remote_a() { on_a "sudo bash -se"; }
remote_b() { on_b "sudo bash -se"; }
log() { printf '[integration %s] %s\n' "$profile" "$*"; }

if [[ "${FIXTURE_USE_RUNNING:-0}" != 1 ]]; then
  on_b "sudo systemctl stop litek8s-fixture-$profile-agent 2>/dev/null || true"
  on_a "sudo systemctl stop litek8s-fixture-$profile-server 2>/dev/null || true"
  for node in "$node_a" "$node_b"; do
    vm scp "$node" "$binary" "/home/bench/litek8s-fixture-$profile"
    vm ssh "$node" "sudo install -d -m 0700 $state && sudo install -m 0755 /home/bench/litek8s-fixture-$profile $state/litek8s"
  done
  remote_a <<EOF
cat > /etc/systemd/system/litek8s-fixture-$profile-server.service <<UNIT
[Service]
Environment=LITEK8S_HOME=$state/home
ExecStart=$state/litek8s apiserver --listen=0.0.0.0:6443 --data-dir=$state/api --kubeconfig=$state/kubeconfig --node-name=$node_a --node-ip=$a_ip --cluster-dns=$a_ip:53 --in-cluster-port=0 $runtime_args
KillMode=process
Delegate=yes
Restart=on-failure
UNIT
systemctl daemon-reload
systemctl restart litek8s-fixture-$profile-server
EOF
  log 'waiting for the local node'
  for _ in $(seq 60); do
    on_a "sudo test -s $state/api/agent-token" && break
    sleep 1
  done
  {
    printf 'LITEK8S_TOKEN='
    on_a "sudo cat $state/api/agent-token"
    printf '\n'
  } | on_b "sudo sh -c 'umask 077; cat > $state/agent.env'"
  remote_b <<EOF
cat > /etc/systemd/system/litek8s-fixture-$profile-agent.service <<UNIT
[Service]
Environment=LITEK8S_HOME=$state/home
EnvironmentFile=$state/agent.env
ExecStart=$state/litek8s agent --join=https://$a_ip:6443 --node-name=$node_b --node-ip=$b_ip --node-dir=$state/agent $runtime_args
KillMode=process
Delegate=yes
Restart=on-failure
UNIT
systemctl daemon-reload
systemctl restart litek8s-fixture-$profile-agent
EOF
fi

for _ in $(seq 60); do
  if k get "node/$node_b" >/dev/null 2>&1; then break; fi
  sleep 1
done
k version
k wait --for=condition=Ready "node/$node_a" "node/$node_b" --timeout=120s
for node in "$node_a" "$node_b"; do
  [[ $(k get node "$node" -o 'jsonpath={.metadata.annotations.litek8s\.dev/pod-network-profile}') == "$network_profile" ]]
done
log 'both nodes report the no-policy network profile'

namespace=external-network-e2e
printf 'apiVersion: v1\nkind: Namespace\nmetadata: {name: %s}\n' "$namespace" | k apply -f -
k -n "$namespace" apply -f - <<EOF
apiVersion: v1
kind: Pod
metadata: {name: web, labels: {app: external-network-web}}
spec:
  nodeName: $node_b
  initContainers:
    - name: init
      image: docker.io/library/busybox:1.36.1
      command: [sh, -c, "echo completed-init"]
  containers:
    - name: nginx
      image: docker.io/library/nginx:1.27.5-alpine
      ports: [{containerPort: 80, hostPort: 18080}]
      readinessProbe: {httpGet: {path: /, port: 80}, periodSeconds: 1}
      resources:
        requests: {cpu: 100m, memory: 16Mi}
        limits: {cpu: 500m, memory: 128Mi}
    - name: sidecar
      image: docker.io/library/busybox:1.36.1
      command: [sleep, "3600"]
      readinessProbe: {exec: {command: ["true"]}, periodSeconds: 1}
---
apiVersion: v1
kind: Pod
metadata: {name: client}
spec:
  nodeName: $node_a
  containers:
    - name: client
      image: docker.io/library/busybox:1.36.1
      command: [sleep, "3600"]
---
apiVersion: v1
kind: Service
metadata: {name: web}
spec:
  type: NodePort
  selector: {app: external-network-web}
  ports: [{port: 80, targetPort: 80, nodePort: 31080}]
---
apiVersion: v1
kind: Service
metadata: {name: web-lb}
spec:
  type: LoadBalancer
  selector: {app: external-network-web}
  ports: [{port: 18081, targetPort: 80}]
EOF
k -n "$namespace" wait --for=condition=Ready pod/web pod/client --timeout=240s
k -n "$namespace" get pods -o wide
web_ip=$(k -n "$namespace" get pod web -o 'jsonpath={.status.podIP}')
client_ip=$(k -n "$namespace" get pod client -o 'jsonpath={.status.podIP}')
[[ "$web_ip" == 10.42.1.* && "$client_ip" == 10.42.0.* ]]
k -n "$namespace" logs web -c init | grep -Fx completed-init
k -n "$namespace" exec client -- wget -qO- "http://$web_ip" | grep -F 'Welcome to nginx'
k -n "$namespace" exec client -- wget -qO- "http://web.$namespace.svc.cluster.local" | grep -F 'Welcome to nginx'
k -n "$namespace" exec web -c sidecar -- wget -T 10 -qO- "http://web.$namespace.svc.cluster.local" | grep -F 'Welcome to nginx'
on_a "curl -fsS http://$a_ip:31080/ && curl -fsS http://$b_ip:18080/ && curl -fsS http://$b_ip:18081/" | grep -F 'Welcome to nginx'
k -n "$namespace" logs web -c nginx --tail=2 | grep -F 'GET / HTTP/'
log 'verified placement, init, readiness, cross-node Pod traffic, local and cross-node Service traffic, HostPort, NodePort and LoadBalancer'

set +e
k -n "$namespace" exec client -- sh -c 'exit 17' > /dev/null 2>&1
status=$?
set -e
[[ "$status" == 17 ]]
remote_a <<EOF
log=\$(mktemp)
kubectl --kubeconfig=$state/kubeconfig -n $namespace port-forward pod/web 28080:80 > "\$log" 2>&1 &
pid=\$!
trap 'kill "\$pid" 2>/dev/null || true; cat "\$log"; rm -f "\$log"' EXIT
for _ in \$(seq 40); do
  if curl -fsS http://127.0.0.1:28080/ | grep -F 'Welcome to nginx'; then exit 0; fi
  sleep 0.25
done
exit 1
EOF
for _ in $(seq 30); do
  if k -n "$namespace" top pod web --containers; then break; fi
  sleep 3
done
k -n "$namespace" top pod web --containers
log 'verified exec status, port-forward, log output and resource statistics'

if [[ "${FIXTURE_USE_RUNNING:-0}" != 1 ]]; then
  container_id() { k -n "$namespace" get pod web -o 'jsonpath={.status.containerStatuses[?(@.name=="nginx")].containerID}'; }
  before=$(container_id)
  on_b "sudo systemctl restart litek8s-fixture-$profile-agent"
  k wait --for=condition=Ready "node/$node_b" --timeout=120s
  k -n "$namespace" exec web -c nginx -- nginx -v
  [[ $(container_id) == "$before" ]]
  if [[ "$profile" == cri ]]; then
    on_b 'sudo systemctl stop litek8s-fixture-containerd'
    k wait --for=condition=Ready=false "node/$node_b" --timeout=60s
    on_b 'sudo systemctl start litek8s-fixture-containerd'
    k wait --for=condition=Ready "node/$node_b" --timeout=120s
    k -n "$namespace" exec web -c nginx -- nginx -v
    [[ $(container_id) == "$before" ]]
  fi
  log 'verified runtime adoption and dependency recovery'
fi

k delete namespace "$namespace" --timeout=180s
for node in "$node_a" "$node_b"; do
  vm ssh "$node" "sudo bash -c 'for attempt in \$(seq 90); do
    if ! find $dir/ipam -type f -name \"10.42.*\" | grep -q .; then exit 0; fi
    sleep 1
  done
  find $dir/ipam -type f -name \"10.42.*\" >&2
  exit 1'"
done
log 'verified CNI IP allocation cleanup'
