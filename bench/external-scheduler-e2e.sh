#!/usr/bin/env bash
# Spec 12 piece 18. Run against a fresh WAL with two simulated Nodes.
set -euo pipefail
umask 077
lk=${1:?usage: external-scheduler-e2e.sh /path/to/litek8s /path/to/kube-scheduler}
scheduler=${2:?provide kube-scheduler v1.33.13}
[[ $("$scheduler" --version) == 'Kubernetes v1.33.13' ]]
kubectl version --client
work=$(mktemp -d "${TMPDIR:-/tmp}/litek8s-scheduler.XXXXXX")
export LITEK8S_HOME="$work/home" KUBECONFIG="$work/admin"
api_pid=
scheduler_pid=
cleanup() {
    local rc=$?
    for pid in "$scheduler_pid" "$api_pid"; do
        if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    done
    if [[ $rc != 0 || ${KEEP_SCHEDULER_LAB:-0} == 1 ]]; then
        # API startup may have logged a join token. Keep the private logs on disk.
        echo "Scheduler lab logs and WAL at $work" >&2
    else
        rm -rf "$work"
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

k() { kubectl --kubeconfig="$KUBECONFIG" --request-timeout=5s "$@"; }
port=$(python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    print(listener.getsockname()[1])
PY
)
python3 - "$work" <<'PY'
from pathlib import Path
import secrets
import sys

directory = Path(sys.argv[1])
token = secrets.token_hex(32)
(directory / "scheduler.token").write_text(token)
(directory / "tokens.csv").write_text(f"{token},scheduler-lab,scheduler-lab\n")
PY

start_api() {
    "$lk" apiserver --listen "127.0.0.1:$port" --data-dir "$work/data" --kubeconfig "$KUBECONFIG" \
        --scheduler "$1" --authorization-mode=RBAC --token-auth-file "$work/tokens.csv" \
        --no-node --no-cluster-dns --in-cluster-port=0 --node-monitor-grace-period=15m >"$work/api-$1.log" 2>&1 &
    api_pid=$!
    for _ in $(seq 1 60); do
        if k get --raw /readyz >/dev/null 2>&1; then
            [[ $(k get --raw /litek8s/v1/integrations | python3 -c 'import json, sys; print(json.load(sys.stdin)["scheduler"])') == "$1" ]]
            return
        fi
        kill -0 "$api_pid" || return 1
        sleep 0.25
    done
    return 1
}

start_scheduler() {
    local mode=$1 previous_holder holder
    previous_holder=$(k -n scheduler-lab get lease scheduler --ignore-not-found -o jsonpath='{.spec.holderIdentity}')
    cat >"$work/scheduler.yaml" <<YAML
apiVersion: kubescheduler.config.k8s.io/v1
kind: KubeSchedulerConfiguration
clientConnection:
  kubeconfig: "$work/scheduler.kubeconfig"
leaderElection:
  leaderElect: true
  resourceLock: leases
  resourceNamespace: scheduler-lab
  resourceName: scheduler
profiles:
- schedulerName: alternate-scheduler
  pluginConfig:
  - name: NodeAffinity
    args:
      addedAffinity:
        requiredDuringSchedulingIgnoredDuringExecution:
          nodeSelectorTerms:
          - matchExpressions:
            - key: scheduler-lab
              operator: In
              values: [alternate]
YAML
    if [[ "$mode" == handoff ]]; then
        printf '%s\n' '- schedulerName: default-scheduler' >>"$work/scheduler.yaml"
    fi
    "$scheduler" --config "$work/scheduler.yaml" --secure-port=0 --feature-gates=DynamicResourceAllocation=false >"$work/scheduler-$mode.log" 2>&1 &
    scheduler_pid=$!
    for _ in $(seq 1 120); do
        holder=$(k -n scheduler-lab get lease scheduler --ignore-not-found -o jsonpath='{.spec.holderIdentity}')
        if [[ -n "$holder" && "$holder" != "$previous_holder" ]]; then return; fi
        kill -0 "$scheduler_pid" || return 1
        sleep 0.25
    done
    return 1
}

pod() {
    local name=$1 profile=${2:-}
    if [[ -n "$profile" ]]; then profile="  schedulerName: $profile"; fi
    k -n scheduler-lab create -f - >/dev/null <<YAML
apiVersion: v1
kind: Pod
metadata:
  name: $name
spec:
$profile
  containers:
  - name: pause
    image: registry.k8s.io/pause:3.10
YAML
}

pending() {
    local name=$1 observed
    for _ in 1 2 3; do
        observed=$(k -n scheduler-lab get pod "$name" -o jsonpath='{.status.phase}:{.spec.nodeName}:{.status.conditions[?(@.type=="PodScheduled")].status}')
        [[ "$observed" == 'Pending::' ]] || { echo "$name was $observed, expected Pending and untouched by any scheduler" >&2; return 1; }
        sleep 1
    done
}

scheduled() {
    k -n scheduler-lab wait --for=condition=PodScheduled --timeout=40s "pod/$1" >/dev/null
    local node
    node=$(k -n scheduler-lab get pod "$1" -o jsonpath='{.spec.nodeName}')
    [[ -n "$node" && ( -z ${2:-} || "$node" == "$2" ) ]] || { echo "$1 bound to '$node', expected ${2:-a node}" >&2; return 1; }
}

binding() {
    printf '{"apiVersion":"v1","kind":"Binding","metadata":{"name":"race","namespace":"scheduler-lab","uid":"%s"},"target":{"kind":"Node","name":"%s"}}' "$1" "$2" |
        k create --raw /api/v1/namespaces/scheduler-lab/pods/race/binding -f -
}

conflict() {
    local output
    if output=$(binding "$1" "$2" 2>&1) || [[ "$output" != *'(Conflict)'* ]]; then
        echo "Expected binding conflict for race, got $output" >&2
        return 1
    fi
}

start_api builtin
for node in alternate regular; do
    k create -f - >/dev/null <<YAML
apiVersion: v1
kind: Node
metadata:
  name: $node
  labels:
    kubernetes.io/hostname: $node
    scheduler-lab: $node
YAML
    k patch node "$node" --subresource=status --type=merge -p '{"status":{"allocatable":{"cpu":"2","memory":"2Gi","pods":"40"},"conditions":[{"type":"Ready","status":"True"}]}}' >/dev/null
done

here=$(cd "$(dirname "$0")" && pwd)
k apply -f "$here/../compat/fixtures/external-scheduler-rbac.yaml" >/dev/null
# Reuse the cluster CA and address with the scheduler's scoped identity.
k config view --minify --raw --flatten -o json | python3 -c '
import json, sys
config = json.load(sys.stdin)
config["contexts"][0]["context"]["user"] = "scheduler-lab"
config["users"] = [{"name": "scheduler-lab", "user": {"tokenFile": sys.argv[1]}}]
json.dump(config, sys.stdout)
' "$work/scheduler.token" >"$work/scheduler.kubeconfig"

pod alternate-before-start alternate-scheduler
pod bundled
scheduled bundled
pending alternate-before-start
start_scheduler coexist
scheduled alternate-before-start alternate
pod bundled-with-alternate
scheduled bundled-with-alternate
echo 'PASS named profile coexists with the bundled scheduler and uses its configured node affinity'

kill "$scheduler_pid"
wait "$scheduler_pid" || true
scheduler_pid=
pod alternate-during-outage alternate-scheduler
pod unknown unknown-scheduler
pod bundled-during-outage
scheduled bundled-during-outage
pending alternate-during-outage

pod race unknown-scheduler
old_uid=$(k -n scheduler-lab get pod race -o jsonpath='{.metadata.uid}')
k -n scheduler-lab delete pod race --grace-period=0 --force >/dev/null
pod race unknown-scheduler
uid=$(k -n scheduler-lab get pod race -o jsonpath='{.metadata.uid}')
conflict "$old_uid" regular
binding "$uid" alternate >"$work/binding.json"
conflict "$uid" regular
scheduled race alternate
echo 'PASS first binding wins and a stale UID cannot bind a replacement Pod'

kill "$api_pid"
wait "$api_pid" || true
api_pid=
start_api external
pod default-during-handoff
pending default-during-handoff
pending alternate-during-outage
k -n scheduler-lab create -f - >/dev/null <<'YAML'
apiVersion: apps/v1
kind: DaemonSet
metadata:
  name: daemon
spec:
  selector:
    matchLabels: {app: daemon}
  template:
    metadata:
      labels: {app: daemon}
    spec:
      containers:
      - name: pause
        image: registry.k8s.io/pause:3.10
YAML
for _ in $(seq 1 60); do
    daemons=$(k -n scheduler-lab get pods -l app=daemon -o jsonpath='{.items[*].metadata.name}')
    read -r first second extra <<<"$daemons"
    if [[ -n "$first" && -n "$second" && -z "$extra" ]]; then break; fi
    sleep 0.25
done
[[ -n "$first" && -n "$second" && -z "$extra" ]]
pending "$first"
pending "$second"
start_scheduler handoff
scheduled alternate-during-outage alternate
scheduled default-during-handoff
scheduled "$first"
scheduled "$second"
nodes=$(k -n scheduler-lab get pods -l app=daemon -o jsonpath='{.items[*].spec.nodeName}')
[[ "$nodes" == 'alternate regular' || "$nodes" == 'regular alternate' ]]
scheduled race alternate
conflict "$uid" regular
pending unknown
echo 'PASS scheduler restart reacquires its Lease and full handoff schedules default Pods and DaemonSets'
echo 'PASS previously assigned Pods retain their bindings across WAL replay'
