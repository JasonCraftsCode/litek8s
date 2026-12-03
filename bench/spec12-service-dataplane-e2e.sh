#!/usr/bin/env bash
# Compare stock kube-proxy on litek8s with the same dataplane on Kubernetes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
usage() {
  echo "usage: $0 external LINUX_LITEK8S | upstream"
  echo 'Use separate BENCH_WORK directories for the prepared litek8s and kubeadm guests.'
}
case "${1:-}" in
  --help) usage; exit 0 ;;
  external) [[ $# == 2 && -r "$2" ]] || { usage >&2; exit 2; } ;;
  upstream) [[ $# == 1 ]] || { usage >&2; exit 2; } ;;
  *) usage >&2; exit 2 ;;
esac
target=$1
: "${BENCH_WORK:?set BENCH_WORK to the fixture guest directory}"
proxy_version=v1.33.13
proxy_unit=litek8s-fixture-kube-proxy
image=busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
ns="spec12-service-$(date +%s)-$$"
created=false
proxy_paused=false
proxy_pid=
proxy_id=

if [[ "$target" == external ]]; then
  # shellcheck source=bench/integrations-network-fixture.sh
  source "$here/integrations-network-fixture.sh" bundled "$2"
  profile=service-external
  state="$dir/test-$profile"
  runtime_args+=' --service-dataplane=external'
else
  # shellcheck source=bench/spec12-vm-state.sh
  source "$here/spec12-vm-state.sh"
  spec12_owns "$BENCH_WORK" reference
  spec12_check_uid "$BENCH_WORK" "$BENCH_WORK/spec12.kubeconfig"
  node_a=lk1
  node_b=lk2
  b_ip=192.168.77.12
  vm() { "$here/vm.sh" "$@"; }
  on_a() { vm ssh "$node_a" "$@"; }
  on_b() { vm ssh "$node_b" "$@"; }
  k() {
    on_a "sudo timeout --kill-after=5s 185s kubectl --kubeconfig=/etc/kubernetes/admin.conf $(printf '%q ' "$@")"
  }
  # Also check that the SSH path leads to the same API as the host kubeconfig.
  [[ "$(k get namespace kube-system -o 'jsonpath={.metadata.uid}')" == "$(cat "$BENCH_WORK/spec12-cluster.uid")" ]]
fi

log() { printf '[service-dataplane %s] %s\n' "$target" "$*"; }
fail() { log "$*" >&2; exit 1; }
kn() { k -n "$ns" "$@"; }
poll() {
  local deadline=$((SECONDS + $1))
  shift
  until "$@"; do ((SECONDS < deadline)) || return 1; sleep 2; done
}

configure_proxy_clients() {
  # Prepare the server's config on the server. Only the worker needs a copy.
  on_a "sudo bash -se -- $(printf '%q ' "$state" "$a_ip")" <<'GUEST'
set -euo pipefail
umask 077
state=$1 server_ip=$2
tmp=$(mktemp "$state/.proxy.conf.XXXXXX")
trap 'rm -f "$tmp"' EXIT
kubectl --kubeconfig="$state/kubeconfig" config view --minify --raw --flatten > "$tmp"
cluster=$(kubectl --kubeconfig="$tmp" config view --minify -o 'jsonpath={.contexts[0].context.cluster}')
test -n "$cluster"
kubectl --kubeconfig="$tmp" config set-cluster "$cluster" --server="https://$server_ip:6443" \
  --tls-server-name=kubernetes.default.svc >/dev/null
mv -f "$tmp" "$state/proxy.conf"
GUEST
  on_a "sudo cat '$state/proxy.conf'" | on_b "sudo sh -c 'umask 077; cat > $state/proxy.conf'"
}

prepare_proxy() {
  local node=$1
  vm ssh "$node" "sudo bash -se -- $state $node $a_ip $proxy_version $proxy_unit" <<'GUEST'
set -euo pipefail
state=$1 node=$2 server_ip=$3 version=$4 unit=$5
case $(uname -m) in
  aarch64) arch=arm64; sha=3ddae5187df21ca988b3dabc5c21248f8e769f930bd262618c63a0a327a8de74 ;;
  x86_64) arch=amd64; sha=2253fdb7715d58cf8d27c0a526bece9d3a2db3fce39471db212f5de136575e44 ;;
  *) echo 'unsupported kube-proxy architecture' >&2; exit 2 ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 3 --max-time 180 "https://dl.k8s.io/release/$version/bin/linux/$arch/kube-proxy" -o "$tmp/kube-proxy"
printf '%s  %s\n' "$sha" "$tmp/kube-proxy" | sha256sum -c -
install -m 0755 "$tmp/kube-proxy" "$state/kube-proxy"
[[ $("$state/kube-proxy" --version) == "Kubernetes $version" ]]
# The API kubeconfig is copied only between the two disposable fixture nodes.
grep -Fxq "    server: https://$server_ip:6443" "$state/proxy.conf"
grep -Fxq '    tls-server-name: kubernetes.default.svc' "$state/proxy.conf"
cat > "/etc/systemd/system/$unit.service" <<UNIT
[Service]
ExecStart=$state/kube-proxy --kubeconfig=$state/proxy.conf --hostname-override=$node --proxy-mode=iptables --cluster-cidr=10.42.0.0/16 --healthz-bind-address=127.0.0.1:10256
Restart=on-failure
UNIT
systemctl daemon-reload
GUEST
}

proxy_container() { on_b "sudo crictl ps --name '^kube-proxy\$' --namespace '^kube-system\$' -q"; }
proxy_health() {
  vm ssh "$1" 'curl -fsS --max-time 3 http://127.0.0.1:10256/healthz >/dev/null'
}

end_outage() {
  if [[ "$target" == external ]]; then
    on_b "sudo systemctl start $proxy_unit" || return
  else
    on_b "sudo kill -CONT $proxy_pid" || return
  fi
  proxy_paused=false
}

cleanup() {
  local rc=$?
  trap - EXIT INT TERM
  set +e
  if "$proxy_paused"; then end_outage || rc=1; fi
  if (( rc != 0 )); then
    log 'qualification failed'
    if "$created"; then kn get pods,svc,endpointslices,networkpolicies -o wide >&2; fi
    if [[ "$target" == external ]]; then
      for node in "$node_a" "$node_b"; do
        vm ssh "$node" "sudo journalctl -u $proxy_unit -n 40 --no-pager" >&2
      done
    else
      k -n kube-system logs -l k8s-app=kube-proxy --tail=20 >&2
    fi
  fi
  if "$created"; then k delete namespace "$ns" --ignore-not-found --timeout=150s || rc=1; fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

k version --client -o json | jq -e --arg v "$proxy_version" '.clientVersion.gitVersion == $v'
if [[ "$target" == external ]]; then
  for node in "$node_a" "$node_b"; do
    vm ssh "$node" "sudo test ! -e $state && ! systemctl is-active --quiet $proxy_unit" ||
      fail "use a fresh pair of disposable guests ($node)"
  done
  start_fixture
  wait_fixture
  k get --raw /litek8s/v1/integrations | jq -e '.serviceDataplane == "external" and .networkProfile == "builtin/builtin"'
  on_a "sudo $state/litek8s --version"
  configure_proxy_clients
  for node in "$node_a" "$node_b"; do
    [[ $(k get node "$node" -o 'jsonpath={.metadata.annotations.litek8s\.dev/service-dataplane}') == external ]]
    vm ssh "$node" 'test -e /sys/class/net/litek8s0 && test -e /sys/class/net/litek8s-wg'
    prepare_proxy "$node"
  done
else
  k version -o json | jq -e --arg v "$proxy_version" '.serverVersion.gitVersion == $v'
  k -n kube-system get daemonset kube-proxy -o json | jq -e --arg v "$proxy_version" '
    [.spec.template.spec.containers[] | select(.name == "kube-proxy") | .image] ==
    ["registry.k8s.io/kube-proxy:" + $v]'
fi

# A selectorless NodePort reads only our EndpointSlice. A second Service
# verifies that the bundled controller still creates its own EndpointSlices.
k create namespace "$ns"
created=true
kn create serviceaccount fixture
kn apply -f - <<'YAML'
apiVersion: v1
kind: Service
metadata: {name: manual}
spec:
  type: NodePort
  ports: [{name: http, port: 80, targetPort: 8080}]
---
apiVersion: v1
kind: Service
metadata: {name: managed}
spec:
  selector: {backend: first}
  ports: [{name: http, port: 80, targetPort: 8080}]
YAML

for backend in first second; do
  kn apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $backend, labels: {backend: $backend}}
spec:
  nodeName: $node_a
  serviceAccountName: fixture
  terminationGracePeriodSeconds: 1
  containers:
  - name: web
    image: $image
    command: [sh, -ec, 'echo $backend >/tmp/index.html; exec httpd -f -p 8080 -h /tmp']
    readinessProbe: {httpGet: {path: /, port: 8080}}
YAML
done
for client in allowed denied; do
  kn run "$client" --image="$image" --restart=Never --labels="access=$client" \
    --overrides="{\"spec\":{\"nodeName\":\"$node_b\",\"serviceAccountName\":\"fixture\",\"terminationGracePeriodSeconds\":1}}" --command -- sleep 1800
done
kn wait --for=condition=Ready pod/first pod/second pod/allowed pod/denied --timeout=170s
first_ip=$(kn get pod first -o 'jsonpath={.status.podIP}')
second_ip=$(kn get pod second -o 'jsonpath={.status.podIP}')
vip=$(kn get svc manual -o 'jsonpath={.spec.clusterIP}')
managed_ip=$(kn get svc managed -o 'jsonpath={.spec.clusterIP}')
node_port=$(kn get svc manual -o 'jsonpath={.spec.ports[0].nodePort}')
[[ "$node_port" =~ ^[0-9]+$ && -n "$first_ip" && -n "$second_ip" && -n "$vip" && -n "$managed_ip" ]]

kn apply -f - <<YAML
apiVersion: discovery.k8s.io/v1
kind: EndpointSlice
metadata:
  name: manual
  labels:
    kubernetes.io/service-name: manual
    endpointslice.kubernetes.io/managed-by: spec12.litek8s.dev
addressType: IPv4
ports: [{name: http, protocol: TCP, port: 8080}]
endpoints: [{addresses: ["$first_ip"], conditions: {ready: true}, nodeName: "$node_a"}]
YAML

pod_fetch() { [[ "$(kn exec "$1" -- wget -q -T 3 -O- "http://$2/")" == "$3" ]]; }
node_fetch() { [[ "$(on_a "curl -fsS --max-time 3 http://$b_ip:$node_port/")" == "$1" ]]; }
service_fetch() { pod_fetch allowed "$vip" "$1" && node_fetch "$1"; }
pod_blocked() {
  local result
  # shellcheck disable=SC2016
  result=$(kn exec "$1" -- sh -c 'if wget -q -T 3 -O /dev/null "$1"; then echo reached; else echo blocked; fi' sh "http://$2/") &&
    [[ "$result" == blocked ]]
}

assert_exclusive() {
  local expect_rules=$1 node rules sockets
  for node in "$node_a" "$node_b"; do
    rules=$(vm ssh "$node" 'sudo iptables-save') || return
    [[ "$rules" != *LITEK8S-SERVICES* && "$rules" != *LITEK8S-SERVICE-SNAT* ]] || fail "bundled Service rules on $node"
    sockets=$(vm ssh "$node" "sudo ss -Hln 'sport = :$node_port'") || return
    [[ -z "$sockets" ]] || fail "userspace NodePort listener on $node"
    case "$expect_rules" in
      present)
        [[ "$rules" == *":KUBE-SERVICES "* && "$rules" == *":KUBE-NODEPORTS "* && "$rules" == *"$ns/manual:http"* ]] ||
          fail "missing kube-proxy forwarding rules on $node"
        ;;
      absent) [[ "$rules" != *":KUBE-SERVICES "* ]] || fail "unexpected kube-proxy rules on $node" ;;
    esac
  done
}

poll 45 pod_fetch allowed "$first_ip:8080" first
if [[ "$target" == external ]]; then
  # A NodePort failure must come from curl, not SSH transport.
  pod_blocked allowed "$vip"
  on_a "if curl -fsS --max-time 3 http://$b_ip:$node_port/; then exit 1; fi"
  assert_exclusive absent
  for node in "$node_a" "$node_b"; do vm ssh "$node" "sudo systemctl start $proxy_unit"; done
fi
for node in "$node_a" "$node_b"; do poll 60 proxy_health "$node"; done
poll 60 service_fetch first
assert_exclusive present
poll 60 pod_fetch allowed "managed.$ns.svc.cluster.local" first
kn get endpointslice -l kubernetes.io/service-name=managed -o json |
  jq -e --arg ip "$first_ip" 'any(.items[].endpoints[]; .addresses == [$ip] and .conditions.ready == true)'
[[ "$(kn exec allowed -- printenv MANUAL_SERVICE_HOST)" == "$vip" ]]
api_vip=$(k -n default get service kubernetes -o 'jsonpath={.spec.clusterIP}')
[[ "$(kn exec allowed -- printenv KUBERNETES_SERVICE_HOST)" == "$api_vip" ]]
[[ "$(kn exec allowed -- printenv KUBERNETES_SERVICE_PORT)" == 443 ]]
kn exec allowed -- wget --no-check-certificate -q -T 3 -O- "https://$api_vip:443/version" |
  jq -e '.gitVersion | startswith("v1.33.")'
log 'ClusterIP, NodePort, managed EndpointSlice, Service links, DNS and API Service are reachable'

# The policy belongs to the Pod network profile on both clusters.
kn apply -f - <<'YAML'
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: backend-ingress}
spec:
  podSelector: {matchLabels: {backend: first}}
  policyTypes: [Ingress]
  ingress:
  - from:
    - podSelector: {matchLabels: {access: allowed}}
YAML
poll 45 pod_blocked denied "$first_ip:8080"
pod_fetch allowed "$first_ip:8080" first
pod_fetch allowed "$managed_ip" first
pod_blocked denied "$managed_ip"
kn delete networkpolicy backend-ingress
poll 45 service_fetch first

worker_lease() { k -n kube-node-lease get lease "$node_b" -o 'jsonpath={.spec.renewTime}'; }
lease_changed() { local lease; lease=$(worker_lease) && [[ -n "$lease" && "$lease" != "$1" ]]; }
paused_on_worker() {
  if [[ "$target" == external ]]; then
    on_b "test \"\$(systemctl show -p ActiveState --value $proxy_unit)\" = inactive"
  else
    on_b "grep -q '^State:[[:space:]]*T' /proc/$proxy_pid/status"
  fi
}
if [[ "$target" == external ]]; then
  proxy_paused=true
  on_b "sudo systemctl stop $proxy_unit"
else
  proxy_id=$(proxy_container)
  [[ "$proxy_id" =~ ^[a-f0-9]+$ ]] || fail 'expected one running kube-proxy container'
  proxy_pid=$(on_b "sudo crictl inspect $proxy_id" | jq -er '.info.pid')
  [[ "$proxy_pid" =~ ^[1-9][0-9]*$ ]]
  proxy_paused=true
  on_b "sudo kill -STOP $proxy_pid"
fi
poll 15 paused_on_worker
update_started=$SECONDS
kn patch endpointslice manual --type=merge -p \
  "{\"endpoints\":[{\"addresses\":[\"$second_ip\"],\"conditions\":{\"ready\":true},\"nodeName\":\"$node_a\"}]}"
# The live proxy on the control-plane node should see the same update
# while the worker is still using its last programmed rules.
control_fetch() {
  [[ "$(on_a "curl -fsS --max-time 3 http://$vip/")" == second ]]
}
poll 60 control_fetch
printf 'endpoint_update_seconds=%s\n' "$((SECONDS - update_started))"
service_fetch first
assert_exclusive present

lease=$(worker_lease)
client_id=$(kn get pod allowed -o 'jsonpath={.status.containerStatuses[0].containerID}')
if [[ "$target" == external ]]; then
  on_b "sudo systemctl restart litek8s-fixture-$profile-agent"
else
  "$here/spec12-upstream.sh" agent "$node_b"
fi
poll 65 lease_changed "$lease"
k wait --for=condition=Ready "node/$node_b" --timeout=60s
[[ -n "$client_id" && "$(kn get pod allowed -o 'jsonpath={.status.containerStatuses[0].containerID}')" == "$client_id" ]]
paused_on_worker
poll 45 service_fetch first
assert_exclusive present
log 'Worker agent restart during the proxy outage kept the selected owner and existing forwarding'

recovery_started=$SECONDS
end_outage
if [[ "$target" == upstream ]]; then
  on_b "sudo crictl stop --timeout 5 $proxy_id" >/dev/null
  replaced() { local id; id=$(proxy_container) && [[ "$id" =~ ^[a-f0-9]+$ && "$id" != "$proxy_id" ]]; }
  poll 90 replaced
fi
poll 60 proxy_health "$node_b"
poll 60 service_fetch second
printf 'proxy_recovery_seconds=%s\n' "$((SECONDS - recovery_started))"
assert_exclusive present
kn delete service manual
retired() {
  local node rules
  for node in "$node_a" "$node_b"; do
    rules=$(vm ssh "$node" 'sudo iptables-save') || return
    [[ "$rules" != *"$ns/manual:http"* ]] || return 1
  done
}
poll 60 retired
log 'kube-proxy restart reconciled the EndpointSlice update and removed forwarding after Service deletion'
