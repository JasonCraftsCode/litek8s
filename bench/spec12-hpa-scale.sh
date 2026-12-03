#!/usr/bin/env bash
# Spec 12 Piece 15. Use a named, disposable context with cluster-admin access.
# The builtin and upstream profiles need a schedulable node and working Pod CPU metrics.
set -euo pipefail

if [[ $# != 3 ]]; then
  echo "Usage: $0 KUBECONFIG DISPOSABLE_CONTEXT builtin|disabled|upstream" >&2
  exit 2
fi
kubeconfig="$1"
context="$2"
profile="$3"
namespace="spec12-hpa-$(date +%s)-$$"
group="$namespace.scaling.example.test"
crd="workerpools.$group"
resources="/apis/$group/v1/namespaces/$namespace/workerpools"
scale="$resources/workers/scale"
tmp=$(mktemp -d)
k() { kubectl --kubeconfig "$kubeconfig" --context "$context" --cache-dir "$tmp/cache" --request-timeout=15s "$@"; }
namespace_created=false
crd_created=false
cleanup() {
  if "$namespace_created"; then
    k delete namespace "$namespace" --ignore-not-found --wait=false >/dev/null || true
  fi
  if "$crd_created"; then
    k delete crd "$crd" --ignore-not-found --wait=false >/dev/null || true
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT
server=$(k get --raw /version | jq -er '.gitVersion')
case "$profile" in
  builtin|disabled)
    [[ "$server" == *+litek8s* ]]
    k get --raw /litek8s/v1/integrations | jq -e --arg profile "$profile" '.hpaController == $profile' >/dev/null
    ;;
  upstream) [[ "$server" == v1.33.13 ]] ;;
  *) exit 2 ;;
esac

k create namespace "$namespace"
namespace_created=true
workload() { k -n "$namespace" "$@"; }
k create -f - <<YAML
apiVersion: apiextensions.k8s.io/v1
kind: CustomResourceDefinition
metadata:
  name: $crd
spec:
  group: $group
  scope: Namespaced
  names:
    kind: WorkerPool
    plural: workerpools
    singular: workerpool
  versions:
  - name: v1
    served: true
    storage: true
    schema:
      openAPIV3Schema:
        type: object
        properties:
          spec:
            type: object
            properties:
              capacity:
                type: object
                properties:
                  wanted: {type: integer, minimum: 0}
              note: {type: string}
          status:
            type: object
            properties:
              observed: {type: integer, minimum: 0}
              workloadSelector: {type: string}
    subresources:
      status: {}
      scale:
        specReplicasPath: .spec.capacity.wanted
        statusReplicasPath: .status.observed
        labelSelectorPath: .status.workloadSelector
YAML
crd_created=true
k wait --for=condition=Established "crd/$crd" --timeout=60s
k get --raw "/apis/$group/v1" | jq -e '
  any(.resources[]; .name == "workerpools/scale" and .kind == "Scale" and .namespaced
      and (.verbs | index("get") and index("update")))' >/dev/null

create_target() {
  workload create -f - <<YAML
apiVersion: $group/v1
kind: WorkerPool
metadata:
  name: workers
spec:
  capacity: {wanted: $1}
  note: $2
YAML
  workload patch "$crd" workers --subresource=status --type=merge \
    -p '{"status":{"observed":1,"workloadSelector":"app in (cpu-worker),!paused"}}'
}
check_target() {
  k get --raw "$resources/workers" | jq -e --argjson replicas "$1" --arg note "$2" '
    .spec == {capacity: {wanted: $replicas}, note: $note} and
    .status == {observed: 1, workloadSelector: "app in (cpu-worker),!paused"}' >/dev/null
}
expect_conflict() {
  if k replace --raw "$scale" -f "$tmp/stale.json" >"$tmp/error" 2>&1; then
    echo "Stale Scale update unexpectedly succeeded" >&2
    return 1
  fi
  grep -qi 'conflict' "$tmp/error" || { cat "$tmp/error" >&2; return 1; }
}

create_target 1 initial
k get --raw "$scale" | jq -e '
  select(.apiVersion == "autoscaling/v1" and .kind == "Scale" and .spec.replicas == 1
    and .status.replicas == 1 and .status.selector == "app in (cpu-worker),!paused") |
  .spec.replicas = 7' >"$tmp/stale.json"
workload patch "$crd" workers --type=merge -p '{"spec":{"note":"edited"}}'
expect_conflict
check_target 1 edited
workload delete "$crd" workers --timeout=30s
create_target 1 replacement
k get --raw "$scale" | jq -e --slurpfile old "$tmp/stale.json" '.metadata.uid != $old[0].metadata.uid' >/dev/null
expect_conflict
check_target 1 replacement
workload scale "$crd/workers" --current-replicas=1 --replicas=2
check_target 2 replacement
workload scale "$crd/workers" --current-replicas=2 --replicas=1

if [[ "$profile" != disabled ]]; then
  workload create -f - <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: cpu-worker
spec:
  replicas: 1
  selector:
    matchLabels: {app: cpu-worker}
  template:
    metadata:
      labels: {app: cpu-worker}
    spec:
      containers:
      - name: cpu
        image: busybox:1.36.1
        command: ["sh", "-c", "while :; do :; done"]
        resources:
          requests: {cpu: 100m, memory: 8Mi}
          limits: {cpu: 250m, memory: 16Mi}
YAML
  workload wait --for=condition=Available deployment/cpu-worker --timeout=120s
fi
workload create -f - <<YAML
apiVersion: autoscaling/v2
kind: HorizontalPodAutoscaler
metadata:
  name: workers
spec:
  scaleTargetRef: {apiVersion: $group/v1, kind: WorkerPool, name: workers}
  minReplicas: 1
  maxReplicas: 2
  metrics:
  - type: Resource
    resource:
      name: cpu
      target: {type: Utilization, averageUtilization: 50}
YAML

if [[ "$profile" == disabled ]]; then
  workload scale "$crd/workers" --replicas=3
  for _ in {1..9}; do
    check_target 3 replacement
    workload get hpa workers -o json | jq -e '(.status.conditions // []) == []' >/dev/null
    sleep 2
  done
else
  deadline=$((SECONDS + 240))
  until check_target 2 replacement && workload get hpa workers -o json | jq -e '
      .status.desiredReplicas == 2 and (.status.lastScaleTime != null)
      and any(.status.currentMetrics[]?; .resource.name == "cpu" and .resource.current.averageUtilization > 50)' >/dev/null; do
    if ((SECONDS >= deadline)); then
      workload describe hpa workers >&2
      workload get pods -o wide >&2
      exit 1
    fi
    sleep 2
  done
fi
k get --raw "$scale" | jq .
workload get hpa workers -o wide
