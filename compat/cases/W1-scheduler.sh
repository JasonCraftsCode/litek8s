# Run with --tiers W1 on a disposable three-node cluster. Each node must be
# Ready and uncordoned, with no hard taints and a distinct
# kubernetes.io/hostname label. The cases never change node metadata.

w1_nodes() {
    k get nodes -o json | python3 -c '
import json
import sys

nodes = json.load(sys.stdin)["items"]
hosts = set()
if len(nodes) != 3:
    sys.exit(f"W1 needs exactly three nodes, found {len(nodes)}")
for node in nodes:
    name = node["metadata"]["name"]
    spec = node.get("spec", {})
    ready = any(c["type"] == "Ready" and c["status"] == "True"
                for c in node.get("status", {}).get("conditions", []))
    cordoned = spec.get("unschedulable", False)
    hard_taints = [t["key"] for t in (spec.get("taints") or [])
                   if t["effect"] in ("NoSchedule", "NoExecute")]
    if not ready or cordoned or hard_taints:
        sys.exit(f"W1 needs schedulable nodes: {name} has Ready={ready}, "
                 f"cordoned={cordoned}, hard taints={hard_taints}")
    host = node["metadata"].get("labels", {}).get("kubernetes.io/hostname")
    if not host or host in hosts:
        sys.exit(f"W1 needs distinct kubernetes.io/hostname labels: {name} has {host!r}")
    hosts.add(host)
    print(name, host)
'
}

w1_wait_scheduled() {
    if ! k -n "$NS" wait --for=condition=PodScheduled --timeout=30s "$@" >/dev/null; then
        k -n "$NS" describe "$@" >&2 || true
        echo "expected $* to schedule in $NS" >&2
        return 1
    fi
}

w1_expect_node() { # pod node
    local node
    w1_wait_scheduled "pod/$1" || return 1
    node=$(k -n "$NS" get pod "$1" -o jsonpath='{.spec.nodeName}') || return 1
    expect_eq "$1 on $node" "$1 on $2"
}

w1_expect_blocked() { # pod
    local pod=$1 state node status reason message
    local deadline=$((SECONDS + 30))
    while :; do
        state=$(k -n "$NS" get pod "$pod" -o jsonpath='{.spec.nodeName}{"|"}{range .status.conditions[?(@.type=="PodScheduled")]}{.status}{"|"}{.reason}{"|"}{.message}{end}') || return 1
        IFS='|' read -r node status reason message <<< "$state"
        if [[ -n "$node" ]]; then
            echo "expected $pod to be unschedulable, but it bound to $node" >&2
            return 1
        fi
        if [[ "$status" == False && "$reason" == Unschedulable ]]; then
            echo "$pod is unschedulable: $message"
            return 0
        fi
        if ((SECONDS >= deadline)); then
            echo "expected $pod to be unbound with PodScheduled=False (Unschedulable), got status='$status' reason='$reason' message='$message'" >&2
            return 1
        fi
        sleep 1
    done
}

w1_spread_pod() {
    k -n "$NS" create -f - >/dev/null <<EOF
apiVersion: v1
kind: Pod
metadata: {name: $1, labels: {app: w1-spread}}
spec:
  topologySpreadConstraints:
  - topologyKey: kubernetes.io/hostname
    whenUnsatisfiable: DoNotSchedule
    maxSkew: 1
    minDomains: 4
    labelSelector: {matchLabels: {app: w1-spread}}
  containers:
  - {name: pause, image: "registry.k8s.io/pause:3.10"}
EOF
}

case_def workflow_topology W1 120 "hard hostname spread places one Pod per domain and leaves the fourth unschedulable"
t_workflow_topology() {
    w1_nodes
    use_ns workload
    # With fewer than four domains the global minimum stays zero. Each of
    # the three hosts can take one matching bare Pod before reaching maxSkew.
    local placements domains
    w1_spread_pod spread-1
    w1_spread_pod spread-2
    w1_spread_pod spread-3
    w1_wait_scheduled pod/spread-1 pod/spread-2 pod/spread-3
    placements=$(k -n "$NS" get pods -l app=w1-spread -o jsonpath='{.items[*].spec.nodeName}')
    domains=$(tr ' ' '\n' <<< "$placements" | sort -u | wc -l | tr -d ' ')
    if [[ "$domains" != 3 ]]; then
        echo "expected one Pod per hostname, observed placements: $placements" >&2
        return 1
    fi
    w1_spread_pod spread-4
    w1_expect_blocked spread-4
}

w1_anchor_pod() { # namespace node
    k -n "$1" create -f - >/dev/null <<EOF
apiVersion: v1
kind: Pod
metadata: {name: anchor, labels: {app: w1-anchor}}
spec:
  nodeName: "$2"
  containers:
  - {name: pause, image: "registry.k8s.io/pause:3.10"}
EOF
}

w1_affinity_pod() { # pod podAffinity|podAntiAffinity anchor-namespace [hostname]
    local selector=
    if [[ -n "${4:-}" ]]; then
        selector="kubernetes.io/hostname: \"$4\""
    fi
    k -n "$NS" create -f - >/dev/null <<EOF
apiVersion: v1
kind: Pod
metadata: {name: $1}
spec:
  nodeSelector: {$selector}
  affinity:
    $2:
      requiredDuringSchedulingIgnoredDuringExecution:
      - topologyKey: kubernetes.io/hostname
        labelSelector: {matchLabels: {app: w1-anchor}}
        namespaceSelector: {matchLabels: {kubernetes.io/metadata.name: "$3"}}
  containers:
  - {name: pause, image: "registry.k8s.io/pause:3.10"}
EOF
}

case_def workflow_affinity W1 150 "required Pod affinity and anti-affinity honor namespaceSelector"
t_workflow_affinity() (
    local nodes anchor_node anchor_host decoy_node decoy_host peer failed=0
    nodes=$(w1_nodes)
    {
        read -r anchor_node anchor_host
        read -r decoy_node decoy_host
    } <<< "$nodes"
    use_ns workload
    peer=$(k create -f - -o jsonpath='{.metadata.name}' <<EOF
apiVersion: v1
kind: Namespace
metadata: {generateName: "$NS-peer-"}
EOF
)
    trap 'k --request-timeout=5s delete namespace "$peer" --ignore-not-found --wait=false >/dev/null' EXIT
    trap 'exit 143' TERM
    wait_for_default_sa "$peer"

    # The same Pod label exists in both namespaces, on different hosts.
    w1_anchor_pod "$peer" "$anchor_node"
    w1_anchor_pod "$NS" "$decoy_node"
    echo "anchor: $peer/anchor on $anchor_node; decoy: $NS/anchor on $decoy_node"

    # Confirm the scheduler has seen the selected namespace and its anchor
    # before testing whether it excludes that anchor's host.
    w1_affinity_pod affinity-match podAffinity "$peer"
    w1_expect_node affinity-match "$anchor_node" || failed=1

    w1_affinity_pod affinity-decoy podAffinity "$peer" "$decoy_host"
    w1_affinity_pod anti-affinity-match podAntiAffinity "$peer" "$anchor_host"
    w1_affinity_pod anti-affinity-decoy podAntiAffinity "$peer" "$decoy_host"

    w1_expect_blocked affinity-decoy || failed=1
    w1_expect_blocked anti-affinity-match || failed=1
    w1_expect_node anti-affinity-decoy "$decoy_node" || failed=1
    return "$failed"
)
