# shellcheck shell=bash
# This case reads the zone labels of three disposable nodes. It does not
# change the labels so it can also run in the pinned upstream fixture.
case_def workflow_topology_zones W1 240 "hard and soft topology spread use three labeled zones"
t_workflow_topology_zones() {
    use_ns workload
    local nodes first second third pod actual
    nodes=$(k get nodes -o json | python3 -c '
import json
import sys
items = json.load(sys.stdin)["items"]
eligible = sorted(
    (node["metadata"]["name"], node["metadata"].get("labels", {}).get("topology.kubernetes.io/zone"))
    for node in items
    if not node["spec"].get("unschedulable")
    and not any(taint["effect"] in ("NoSchedule", "NoExecute") for taint in node["spec"].get("taints", []))
    and any(condition["type"] == "Ready" and condition["status"] == "True"
            for condition in node.get("status", {}).get("conditions", []))
)
if len(eligible) != 3 or len({zone for _, zone in eligible if zone}) != 3:
    sys.exit("requires three Ready schedulable nodes in three distinct zones")
print("\n".join(node for node, _ in eligible))
')
    {
        read -r first
        read -r second
        read -r third
    } <<< "$nodes"

    for pod in hard-one hard-two hard-three; do
        w1_zone_pod "$pod" hard DoNotSchedule
        wait_for 30 w1_zone_bound "$pod"
    done
    actual=$(k -n "$NS" get pods -l spread=hard -o jsonpath='{range .items[*]}{.spec.nodeName}{"\n"}{end}' | sort)
    expect_eq "$actual" "$nodes"
    w1_zone_pod hard-four hard DoNotSchedule
    w1_expect_blocked hard-four

    # Only the third zone lacks a matching Pod. Unrelated load makes it the
    # most occupied node, so simple load spreading cannot explain the result.
    w1_zone_pod soft-seed-one soft "" "$first"
    w1_zone_pod soft-seed-two soft "" "$second"
    for pod in filler-one filler-two filler-three; do
        w1_zone_pod "$pod" filler "" "$third"
    done
    w1_zone_pod soft-choice soft ScheduleAnyway
    w1_expect_node soft-choice "$third"
}

w1_zone_bound() {
    local node
    node=$(k -n "$NS" get pod "$1" --request-timeout=5s -o jsonpath='{.spec.nodeName}') || return 1
    [[ -n "$node" ]]
}

w1_zone_pod() {
    local name=$1 group=$2 policy=$3 node=${4:-}
    {
        cat <<EOF
apiVersion: v1
kind: Pod
metadata:
  name: $name
  labels: {spread: $group}
spec:
  terminationGracePeriodSeconds: 1
  containers:
  - name: pause
    image: registry.k8s.io/pause:3.10
    resources:
      requests: {cpu: 10m, memory: 8Mi}
EOF
        if [[ -n "$node" ]]; then
            printf '  nodeName: "%s"\n' "$node"
        fi
        if [[ -n "$policy" ]]; then
            cat <<EOF
  topologySpreadConstraints:
  - maxSkew: 1
    topologyKey: topology.kubernetes.io/zone
    whenUnsatisfiable: $policy
    labelSelector: {matchLabels: {spread: $group}}
EOF
            if [[ "$policy" == DoNotSchedule ]]; then
                printf '    minDomains: 4\n'
            fi
        fi
    } | k -n "$NS" create -f -
}
