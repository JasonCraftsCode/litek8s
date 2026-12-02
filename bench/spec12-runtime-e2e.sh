#!/usr/bin/env bash
# Run on a fresh pair of disposable Linux guests prepared by the runtime fixture.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
if [[ "${1:-}" == --help ]]; then
  echo "usage: $0 cri|crun|bundled LINUX_LITEK8S"
  exit 0
fi
if [[ $# != 2 || ! -r "$2" ]]; then
  echo "usage: $0 cri|crun|bundled LINUX_LITEK8S" >&2
  exit 2
fi
# shellcheck source=bench/integrations-network-fixture.sh
source "$here/integrations-network-fixture.sh"

namespace="spec12-runtime-$(date +%s)-$$"
release=workflow-helm
chart="$here/../compat/fixtures/spec12/$release"
cri_socket=/run/litek8s-external-network-fixture/containerd.sock
cri_service=litek8s-fixture-containerd
created=false
stopped_runtime=false
stream_blocked=false
cordoned=false
rule="-d 127.0.0.1 -p tcp --dport 10010 -m comment --comment $namespace -j REJECT"

kn() { k -n "$namespace" "$@"; }
exec_pod() { k_timeout 15s -n "$namespace" exec "$@"; }
h() { on_a "sudo timeout --kill-after=5s 190s helm --kubeconfig=$state/kubeconfig -n $namespace $(printf '%q ' "$@")"; }

fail() { log "$*" >&2; exit 1; }
allow_streaming() {
  on_a "sudo iptables -w 5 -D OUTPUT $rule"
  stream_blocked=false
}
cleanup() {
  local rc=$?
  trap - EXIT
  set +e
  if "$stream_blocked"; then allow_streaming; fi
  if "$stopped_runtime"; then on_b "sudo systemctl start $cri_service"; fi
  if "$cordoned"; then k uncordon "$node_a"; fi
  if (( rc != 0 )); then
    log 'qualification failed'
    if "$created"; then
      kn get deploy,rs,pods,svc,endpointslices -o wide >&2
      kn describe pods >&2
    fi
    on_a "sudo journalctl -u litek8s-fixture-$profile-server -n 60 --no-pager | sed '/--token /s/--token .*/--token [redacted]/'" >&2
    on_b "sudo journalctl -u litek8s-fixture-$profile-agent -u $cri_service -n 80 --no-pager" >&2
  fi
  if "$created"; then k delete namespace "$namespace" --ignore-not-found --timeout=180s; fi
  exit "$rc"
}

# Use a cold image store and avoid overwriting fixture state from a prior run.
for node in "$node_a" "$node_b"; do
  vm ssh "$node" "sudo test ! -e $state" || fail "use a fresh pair of guests ($state exists or SSH failed on $node)"
done
k version --client -o json | jq -e '.clientVersion.gitVersion == "v1.33.13"'
helm_version=$(on_a 'sudo helm version --template "{{.Version}}"')
[[ "$helm_version" == v3.18.6 ]] || fail "expected Helm v3.18.6, got $helm_version"
log "kubectl v1.33.13, Helm $helm_version"

trap cleanup EXIT
start_fixture
wait_fixture
k get nodes "$node_a" "$node_b" -o wide
for node in "$node_a" "$node_b"; do
  vm ssh "$node" "sudo $state/litek8s --version"
done

assert_owner() {
  k get --raw /litek8s/v1/integrations | jq -e --arg p "$network_profile" '.networkProfile == $p'
  k get nodes "$node_a" "$node_b" -o json | jq -e --arg r "$runtime_version_pattern" --arg p "$network_profile" '
    (.items | length) == 2 and all(.items[];
      (.status.nodeInfo.containerRuntimeVersion | test($r)) and
      ((.metadata.annotations["litek8s.dev/pod-network-profile"] // "builtin/builtin") == $p))'
  local node root
  for node in "$node_a" "$node_b"; do
    root=$(node_root "$node")
    case "$profile" in
      cri)
        vm ssh "$node" "sudo test ! -e $root/crun/ipam &&
          test -e /sys/class/net/lkcni0 && test ! -e /sys/class/net/litek8s0 && test ! -e /sys/class/net/litek8s-wg"
        ;;
      crun)
        vm ssh "$node" "sudo test ! -e $root/crun/ipam && sudo test ! -S $cri_socket &&
          test -e /sys/class/net/lkcni0 && test ! -e /sys/class/net/litek8s0 && test ! -e /sys/class/net/litek8s-wg"
        ;;
      bundled)
        vm ssh "$node" "sudo test ! -e $dir/ipam && sudo test ! -S $cri_socket &&
          test -e /sys/class/net/litek8s0 && test -e /sys/class/net/litek8s-wg && test ! -e /sys/class/net/lkcni0"
        ;;
    esac
  done
}

node_root() {
  if [[ "$1" == "$node_a" ]]; then
    printf '%s/api/node-agent\n' "$state"
  else
    printf '%s/agent\n' "$state"
  fi
}

ipam_dir() {
  if [[ "$profile" == bundled ]]; then
    printf '%s/crun/ipam\n' "$(node_root "$1")"
  else
    printf '%s/ipam/litek8s-fixture\n' "$dir"
  fi
}

# The host-local lock and allocation cursor are metadata. Match only address
# records, and treat a failed SSH connection or find as a test failure.
allocations() {
  local node=$1 path
  path=$(ipam_dir "$node")
  vm ssh "$node" "sudo bash -se -- $path ${2:-required}" <<'REMOTE'
if [[ "$2" == optional && ! -e "$1" ]]; then exit 0; fi
find "$1" -maxdepth 1 -type f -name '10.42.*' -printf '%f\n'
REMOTE
}

poll() {
  local expires=$((SECONDS + $1))
  shift
  until "$@"; do
    (( SECONDS < expires )) || return 1
    sleep 2
  done
}

for node in "$node_a" "$node_b"; do
  initial=$(allocations "$node" optional)
  [[ -z "$initial" ]] || fail "unexpected initial IPAM leases on $node: $initial"
done
tar -C "$chart" -cf - . | on_a "sudo install -d -m 0700 $state/chart && sudo tar -xf - -C $state/chart"
k create namespace "$namespace"
created=true
# The chart uses normal scheduling. Keep it on the worker for the restart,
# and bind the client explicitly to the control-plane node.
cordoned=true
k cordon "$node_a"
h install "$release" "$state/chart" --wait --timeout 3m

if [[ "$profile" == cri ]]; then
  # CRI gRPC stays reachable. The initial startup and readiness commands
  # must succeed via ExecSync while the interactive transport is blocked.
  stream_blocked=true
  on_a "sudo iptables -w 5 -I OUTPUT $rule"
fi

kn apply -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: peer}
spec:
  nodeName: $node_a
  terminationGracePeriodSeconds: 2
  containers:
    - name: peer
      image: $(sed -n 's/^image: //p' "$chart/values.yaml")
      imagePullPolicy: Always
      command:
        - sh
        - -ec
        - |
          echo runtime-peer-started
          touch /tmp/started /tmp/ready
          while sleep 1; do echo runtime-peer-follow; done
      startupProbe:
        exec: {command: [test, -f, /tmp/started]}
        periodSeconds: 2
        timeoutSeconds: 3
        failureThreshold: 15
      readinessProbe:
        exec: {command: [test, -f, /tmp/ready]}
        periodSeconds: 1
        timeoutSeconds: 3
        failureThreshold: 1
YAML

kn wait --for=condition=Ready pod/peer --timeout=180s
kn get pod peer -o json | jq -e '.status.containerStatuses[0] | .started == true and .ready == true and (.imageID | length) > 0'
if "$stream_blocked"; then
  if exec_pod peer -- true; then fail 'interactive CRI exec unexpectedly succeeded with the streaming port blocked'; fi
  allow_streaming
  log 'CRI startup and readiness probes passed while interactive streaming was blocked'
fi

kn exec peer -- rm /tmp/ready
kn wait --for=condition=Ready=false pod/peer --timeout=30s
kn exec peer -- touch /tmp/ready
kn wait --for=condition=Ready pod/peer --timeout=30s
kn logs peer | grep -Fx runtime-peer-started
# grep stops the follow stream after the first new line. The guest timeout
# also terminates kubectl if a broken stream stops producing output.
remote_a <<REMOTE
timeout --kill-after=5s 20s bash -c '
  kubectl --kubeconfig=$state/kubeconfig -n $namespace logs --follow --tail=0 peer | grep -m1 -Fx runtime-peer-follow'
REMOTE
# shellcheck disable=SC2016 # The container shell expands the input line.
[[ $(printf 'client-input\n' | kn exec -i peer -- sh -ec 'IFS= read -r line; printf "echoed %s\n" "$line"') == 'echoed client-input' ]]
exit_code=0
kn exec peer -- sh -c 'exit 17' || exit_code=$?
[[ "$exit_code" == 17 ]] || fail "kubectl exec returned $exit_code instead of 17"

fqdn="$release.$namespace.svc.cluster.local"
cluster_ip=$(kn get service "$release" -o jsonpath='{.spec.clusterIP}')
kn exec peer -- nslookup "$fqdn" | grep -F "$cluster_ip"

traffic() {
  local pod_ip=$1 expected=$2 response
  response=$(exec_pod peer -- wget -T 4 -qO- "http://$pod_ip:8080/") || return 1
  [[ "$response" == "$expected" ]] || return 1
  response=$(exec_pod peer -- wget -T 4 -qO- "http://$fqdn/") || return 1
  [[ "$response" == "$expected" ]]
}

check_workload() {
  local expected=$1
  kn rollout status "deployment/$release" --timeout=90s
  # During rollouts, the old ReplicaSet can still have a terminating Pod.
  read -r web web_node web_ip < <(kn get pods -l "app=$release" -o json | jq -er '
    [.items[] | select(.metadata.deletionTimestamp == null and any(.status.conditions[]?;
      .type == "Ready" and .status == "True"))] | select(length == 1) | .[0] |
    [.metadata.name, .spec.nodeName, .status.podIP] | @tsv')
  [[ "$web_node" == "$node_b" ]] || fail "expected the Helm Pod on $node_b, got $web_node"
  poll 35 traffic "$web_ip" "$expected" || fail "expected $expected via both PodIP and ClusterIP"
}

check_workload revision-one
remote_a <<REMOTE
fwd_log=\$(mktemp)
kubectl --kubeconfig=$state/kubeconfig -n $namespace port-forward --address 127.0.0.1 pod/$web :8080 > "\$fwd_log" 2>&1 &
pid=\$!
trap 'kill "\$pid" 2>/dev/null || true; wait "\$pid" 2>/dev/null || true; cat "\$fwd_log"; rm -f "\$fwd_log"' EXIT
for _ in \$(seq 40); do
  port=\$(sed -n 's/^Forwarding from 127\.0\.0\.1:\([0-9]*\) -> 8080$/\1/p' "\$fwd_log")
  if [[ -n "\$port" ]] && [[ \$(curl -fsS --max-time 2 "http://127.0.0.1:\$port/") == revision-one ]]; then exit 0; fi
  kill -0 "\$pid"
  sleep 0.25
done
exit 1
REMOTE
log 'verified cold pulls, HTTP and exec probes, logs, exec, port forwarding, DNS, and cross-node traffic'

h upgrade "$release" "$state/chart" --wait --timeout 3m --set-string message=revision-two
check_workload revision-two
h rollback "$release" 1 --wait --timeout 3m
check_workload revision-one
k uncordon "$node_a"
cordoned=false

# Compare the two live IPs to their owning allocator, and check both network
# stacks while the selected runtime is up and during a CRI outage.
peer_ip=$(kn get pod peer -o jsonpath='{.status.podIP}')
owns_ip() {
  local entries
  entries=$(allocations "$1") || return 1
  [[ "$entries" == "$2" ]]
}
poll 90 owns_ip "$node_a" "$peer_ip" || fail "IPAM did not converge on $node_a to the peer Pod IP $peer_ip"
poll 90 owns_ip "$node_b" "$web_ip" || fail "IPAM did not converge on $node_b to the Helm Pod IP $web_ip"
assert_owner
identity() {
  kn get pod "$1" -o jsonpath='{.metadata.uid}{" "}{.status.podIP}{" "}{.status.containerStatuses[0].containerID}'
}

before_web=$(identity "$web")
before_peer=$(identity peer)
reservation() {
  local node=$1 ip=$2
  vm ssh "$node" "sudo cat $(ipam_dir "$node")/$ip"
}
before_client_ipam=$(reservation "$node_a" "$peer_ip")
before_worker_ipam=$(reservation "$node_b" "$web_ip")
[[ -n "$before_client_ipam" && -n "$before_worker_ipam" ]] || fail 'an IPAM reservation has no owner'

verify_reservations() {
  owns_ip "$node_a" "$peer_ip"
  owns_ip "$node_b" "$web_ip"
  [[ $(reservation "$node_a" "$peer_ip") == "$before_client_ipam" ]]
  [[ $(reservation "$node_b" "$web_ip") == "$before_worker_ipam" ]]
}
verify_recovery() {
  poll 45 exec_pod "$web" -- test -s /www/index.html || fail 'kubectl exec did not recover on the worker'
  poll 45 traffic "$web_ip" revision-one || fail 'cross-node traffic did not recover'
  kn wait --for=condition=Ready "pod/$web" pod/peer --timeout=60s
  [[ $(identity "$web") == "$before_web" && $(identity peer) == "$before_peer" ]] || fail 'restart replaced a Pod or container'
  verify_reservations
}

on_b "sudo systemctl restart litek8s-fixture-$profile-agent"
verify_recovery

if [[ "$profile" == cri ]]; then
  stopped_runtime=true
  on_b "sudo systemctl stop $cri_service"
  k wait --for=condition=Ready=false "node/$node_b" --timeout=60s
  assert_owner
  verify_reservations
  on_b "sudo systemctl start $cri_service"
  stopped_runtime=false
  k wait --for=condition=Ready "node/$node_b" --timeout=120s
  verify_recovery
fi
log 'verified runtime recovery with the same Pod UIDs, IPs and container IDs'

h uninstall "$release" --wait --timeout 90s
k delete namespace "$namespace" --timeout=180s
created=false
for node in "$node_a" "$node_b"; do
  poll 95 owns_ip "$node" "" || fail "IPAM allocations remain on $node: $(allocations "$node")"
done
log 'PASS: Helm lifecycle and runtime qualification, with IPAM clean on both nodes'
