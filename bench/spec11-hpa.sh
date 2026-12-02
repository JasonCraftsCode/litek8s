#!/usr/bin/env bash
# Real resource-metrics HPA acceptance test. Pass an isolated Linux
# cluster's kubeconfig. For the built-in path, use a local runtime with
# working per-container cgroup metrics. Pass disabled to check manual scale.
set -euo pipefail

kubeconfig="${1:?usage: bench/spec11-hpa.sh /path/to/isolated-kubeconfig [builtin|disabled]}"
controller="${2:-builtin}"
case "$controller" in
  builtin) min_replicas=1 ;;
  disabled) min_replicas=2 ;;
  *) echo "expected builtin or disabled, got $controller" >&2; exit 2 ;;
esac
namespace="spec11-hpa-$(date +%s)-$$"
k() { kubectl --kubeconfig "$kubeconfig" --request-timeout=15s "$@"; }
workload() { k -n "$namespace" "$@"; }
image="busybox:1.36.1"

wait_for() {
  local timeout="$1" check="$2"; shift 2
  local deadline=$((SECONDS + timeout))
  until "$@" >/dev/null 2>&1; do
    if ((SECONDS >= deadline)); then
      echo "Timed out after ${timeout}s waiting for $check" >&2
      workload get hpa,deploy,pods -o wide >&2 || true
      workload describe hpa exercise >&2 || true
      workload get events >&2 || true
      return 1
    fi
    sleep 2
  done
}

replicas() {
  [[ "$(workload get deploy exercise -o jsonpath='{.spec.replicas}')" == "$1" ]]
}

ready_replicas() {
  [[ "$(workload get deploy exercise -o jsonpath='{.status.readyReplicas}')" == "$1" ]]
}

scale_down_stabilized() {
  [[ "$(workload get hpa exercise -o jsonpath='{.status.conditions[?(@.type=="AbleToScale")].reason}')" == ScaleDownStabilized ]] && replicas 2
}

k get --raw /version | grep -q '+litek8s'
k get --raw /litek8s/v1/integrations | grep -Eq '"hpaController":[[:space:]]*"'"$controller"'"'
k version
k get --raw /litek8s/v1/integrations
k create namespace "$namespace"
trap 'k delete namespace "$namespace" --wait=false >/dev/null 2>&1 || true' EXIT

workload apply -f - <<EOF_MANIFEST
apiVersion: apps/v1
kind: Deployment
metadata:
  name: exercise
spec:
  replicas: 1
  selector:
    matchLabels: {app: exercise}
  template:
    metadata:
      labels: {app: exercise}
    spec:
      terminationGracePeriodSeconds: 2
      containers:
      - name: cpu
        image: $image
        command: ["sh", "-c", "touch /work/load; while [ -f /work/load ]; do :; done; exec sleep 3600"]
        resources:
          requests: {cpu: 100m, memory: 8Mi}
          limits: {cpu: 250m, memory: 16Mi}
        volumeMounts:
        - {name: work, mountPath: /work}
      volumes:
      - name: work
        emptyDir: {}
---
apiVersion: autoscaling/v2
kind: HorizontalPodAutoscaler
metadata:
  name: exercise
spec:
  scaleTargetRef: {apiVersion: apps/v1, kind: Deployment, name: exercise}
  minReplicas: $min_replicas
  maxReplicas: 2
  metrics:
  - type: Resource
    resource:
      name: cpu
      target: {type: Utilization, averageUtilization: 50}
  behavior:
    scaleDown:
      stabilizationWindowSeconds: 60
EOF_MANIFEST

if [[ "$controller" == disabled ]]; then
  wait_for 120 "one Pod Ready" ready_replicas 1
  replicas 1
  workload scale deployment/exercise --replicas=3
  wait_for 120 "three manually scaled Pods Ready" ready_replicas 3
  # Observe the manually set count outside the HPA bounds for a full sync interval.
  for _ in {1..8}; do
    replicas 3
    [[ -z "$(workload get hpa exercise -o jsonpath='{.status.conditions}')" ]]
    sleep 2
  done
  replicas 3
  workload get hpa,deploy -o wide
  exit 0
fi

echo "Waiting for CPU load from $image to increase the Deployment to two replicas"
wait_for 240 "CPU-driven scale-up" replicas 2
wait_for 120 "both Pods Ready" ready_replicas 2
workload get hpa exercise -o wide
workload top pod -l app=exercise
workload get pods -l app=exercise -o name | while read -r pod; do
  workload exec "$pod" -- rm -f /work/load
done

echo "Waiting for low CPU usage to hold two replicas through the stabilization window"
wait_for 55 "a stabilized scale-down" scale_down_stabilized
echo "Waiting for the HPA to reduce the Deployment to one replica"
wait_for 150 "stabilized scale-down" replicas 1
wait_for 120 "one Pod Ready" ready_replicas 1
workload get hpa exercise -o wide
events="$(workload get events --field-selector reason=SuccessfulRescale -o=jsonpath='{range .items[*]}{.message}{"\n"}{end}')"
printf '%s\n' "$events"
grep -q 'New size: 2' <<<"$events"
grep -q 'New size: 1' <<<"$events"
