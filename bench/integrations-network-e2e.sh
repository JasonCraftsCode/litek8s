#!/usr/bin/env bash
# Exercise two disposable nodes provisioned by integrations-network-node.sh.
# NODE_A/NODE_B are bench/vm.sh names; A_IP/B_IP are their shared LAN IPs.
# The supplied Linux litek8s binary is copied into the two fixture guests.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
[[ "${1:-}" == cri || "${1:-}" == crun ]] || {
  echo "usage: integrations-network-e2e.sh cri|crun LINUX_LITEK8S" >&2
  exit 2
}
# shellcheck source=bench/integrations-network-fixture.sh
source "$here/integrations-network-fixture.sh"

if [[ "${FIXTURE_USE_RUNNING:-0}" != 1 ]]; then
  start_fixture
fi
wait_fixture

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
