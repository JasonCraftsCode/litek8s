# W1: end-to-end workflows with stock Helm and kubectl.

case_def workflow_helm W1 540 "Helm installs, upgrades, rolls back and uninstalls a ready HTTP app"
t_workflow_helm() {
    use_ns workload
    local release=workflow-helm chart="$COMPAT_DIR/fixtures/spec12/workflow-helm"
    trap 'with_timeout 30 helm -n "$NS" uninstall '"$release"' >/dev/null 2>&1 || true' EXIT

    with_timeout 135 helm -n "$NS" install "$release" "$chart" --wait --timeout 2m
    workflow_helm_check "$release" revision-one

    with_timeout 135 helm -n "$NS" upgrade "$release" "$chart" --wait --timeout 2m \
        --set-string message=revision-two
    workflow_helm_check "$release" revision-two

    with_timeout 135 helm -n "$NS" rollback "$release" 1 --wait --timeout 2m
    workflow_helm_check "$release" revision-one

    with_timeout 75 helm -n "$NS" uninstall "$release" --wait --timeout 1m
    trap - EXIT
    local remaining
    remaining=$(k -n "$NS" get "deployment/$release" "service/$release" --ignore-not-found -o name)
    expect_eq "$remaining" ""
}

workflow_helm_check() { # release expected-response
    k -n "$NS" rollout status "deployment/$1" --timeout=45s >/dev/null
    wait_for 30 workflow_helm_response "$@" || workflow_helm_response "$@"
}

workflow_helm_response() { # release expected-response
    local response
    response=$(with_timeout 10 kubectl -n "$NS" exec "deployment/$1" -- wget -qO- -T 3 "http://$1/") || return 1
    expect_eq "$response" "$2"
}

case_def workflow_placement W1 240 "kubectl rolls out two replicas onto distinct nodes"
t_workflow_placement() {
    local eligible
    eligible=$(k get nodes -o json | python3 -c '
import json, sys

def schedulable(node):
    spec = node.get("spec", {})
    conditions = node.get("status", {}).get("conditions", [])
    return (
        not node["metadata"].get("deletionTimestamp")
        and not spec.get("unschedulable")
        and not any(t["effect"] in ("NoSchedule", "NoExecute") for t in spec.get("taints", []))
        and any(c["type"] == "Ready" and c["status"] == "True" for c in conditions)
    )

print(sum(schedulable(node) for node in json.load(sys.stdin)["items"]))')
    if ((eligible < 2)); then
        echo "placement needs at least 2 Ready schedulable nodes, found $eligible" >&2
        return 1
    fi

    use_ns workload
    # The bundled scheduler spreads siblings. The soft hostname preference
    # also steers the stock Kubernetes scheduler on the reference cluster.
    k -n "$NS" apply -f - >/dev/null <<'EOF'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: workflow-placement
spec:
  replicas: 2
  selector:
    matchLabels: {app: workflow-placement}
  template:
    metadata:
      labels: {app: workflow-placement}
    spec:
      topologySpreadConstraints:
        - maxSkew: 1
          topologyKey: kubernetes.io/hostname
          whenUnsatisfiable: ScheduleAnyway
          labelSelector:
            matchLabels: {app: workflow-placement}
      containers:
        - name: worker
          image: busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
          command: [sleep, infinity]
EOF
    with_timeout 160 kubectl -n "$NS" rollout status deployment/workflow-placement --timeout=150s >/dev/null
    k -n "$NS" get pods -l app=workflow-placement -o json | python3 -c '
import json, sys

placements = {
    pod["metadata"]["name"]: pod["spec"].get("nodeName")
    for pod in json.load(sys.stdin)["items"]
    if not pod["metadata"].get("deletionTimestamp")
    and any(c["type"] == "Ready" and c["status"] == "True" for c in pod.get("status", {}).get("conditions", []))
}
nodes = set(placements.values())
if len(placements) != 2 or len(nodes) != 2 or not all(nodes):
    sys.exit(f"expected two Ready replicas on distinct nodes, got {placements}")
print(f"two Ready replicas on distinct nodes: {placements}")'
}
