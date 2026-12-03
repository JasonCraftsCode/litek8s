#!/usr/bin/env bash
# Spec 12 Piece 16 on a disposable cluster. See docs/specs/12-hpa-adapters.md.
set -euo pipefail

usage() { echo "Usage: $0 KUBECONFIG DISPOSABLE_CONTEXT builtin|external|upstream"; }
if [[ $# == 1 && "$1" == --help ]]; then usage; exit 0; fi
if [[ $# != 3 ]]; then usage >&2; exit 2; fi
kubeconfig=$1 context=$2 profile=$3
namespace="spec12-queue-$(date +%s)-$$"
fixture="$(cd "$(dirname "$0")/node/spec12-hpa-adapter" && pwd)"
scratch=$(mktemp -d)
created_namespace=false
auth_binding=false
scale_watch_pid=
services=()
cluster_bindings=()
cluster_roles=()
k() { kubectl --kubeconfig "$kubeconfig" --context "$context" --cache-dir "$scratch/cache" --request-timeout=15s "$@"; }
n() { k -n "$namespace" "$@"; }

cleanup() {
  local status=$? failed=0 name
  if [[ -n $scale_watch_pid ]]; then
    kill "$scale_watch_pid" 2>/dev/null || true
    wait "$scale_watch_pid" 2>/dev/null || true
    if (( status != 0 )); then cat "$scratch/scale-watch.err" >&2; fi
  fi
  if $created_namespace && ((status != 0)); then
    n get hpa,deploy,pods,events -o wide >&2 || true
    n get hpa -o yaml >&2 || true
    for name in adapter prometheus stock-hpa; do
      n logs "deploy/$name" --tail=50 >&2 || true
    done
  fi
  for name in ${services[@]+"${services[@]}"}; do
    k delete apiservice "$name" --ignore-not-found --wait=false >/dev/null || failed=1
  done
  for name in ${cluster_bindings[@]+"${cluster_bindings[@]}"}; do
    k delete clusterrolebinding "$name" --ignore-not-found --wait=false >/dev/null || failed=1
  done
  for name in ${cluster_roles[@]+"${cluster_roles[@]}"}; do
    k delete clusterrole "$name" --ignore-not-found --wait=false >/dev/null || failed=1
  done
  if $auth_binding; then
    k -n kube-system delete rolebinding "$namespace-auth" --ignore-not-found --wait=false >/dev/null || failed=1
  fi
  if $created_namespace; then
    k delete namespace "$namespace" --ignore-not-found --wait=false >/dev/null || failed=1
    k wait --for=delete "namespace/$namespace" --timeout=120s >/dev/null || failed=1
  fi
  rm -rf "$scratch"
  if (( status == 0 && failed != 0 )); then exit 1; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

k version --client -o json | jq -e '.clientVersion.gitVersion == "v1.33.13"' >/dev/null
server=$(k get --raw /version)
case "$profile" in
  builtin|external)
    jq -e '.gitVersion | endswith("+litek8s")' <<<"$server" >/dev/null
    expected=$profile
    if [[ $profile == external ]]; then expected=disabled; fi
    k get --raw /litek8s/v1/integrations | jq -e --arg want "$expected" '.hpaController == $want' >/dev/null
    ;;
  upstream)
    jq -e '.gitVersion == "v1.33.13" and .gitCommit == "c029d48d28322ad0369aabdcf8b656fd3195cd30"' <<<"$server" >/dev/null
    ;;
  *) usage >&2; exit 2 ;;
esac

custom=v1beta2.custom.metrics.k8s.io
external=v1beta1.external.metrics.k8s.io
for service in "$custom" "$external" v1beta1.custom.metrics.k8s.io; do
  if [[ -n $(k get apiservice "$service" --ignore-not-found -o name) ]]; then
    echo "Existing APIService $service. Use a disposable context without a metrics adapter." >&2
    exit 2
  fi
done
k create namespace "$namespace"
created_namespace=true
k version
k get nodes -o wide

openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 1 -subj "/CN=$namespace" \
  -keyout "$scratch/ca.key" -out "$scratch/ca.crt" 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj "/CN=adapter.$namespace.svc" \
  -keyout "$scratch/tls.key" -out "$scratch/tls.csr" 2>/dev/null
printf 'subjectAltName=DNS:adapter.%s.svc\nextendedKeyUsage=serverAuth\n' "$namespace" >"$scratch/tls.ext"
openssl x509 -req -in "$scratch/tls.csr" -CA "$scratch/ca.crt" -CAkey "$scratch/ca.key" \
  -CAcreateserial -days 1 -sha256 -extfile "$scratch/tls.ext" -out "$scratch/tls.crt"
ca=$(openssl base64 -A -in "$scratch/ca.crt")
n create secret tls adapter-tls --cert="$scratch/tls.crt" --key="$scratch/tls.key"
n create configmap adapter-config --from-file="$fixture/adapter.yaml"
n create configmap prometheus-config --from-file="$fixture/prometheus.yaml"
n create configmap queue-code --from-file="$fixture/queue.py"

k -n kube-system create rolebinding "$namespace-auth" --role=extension-apiserver-authentication-reader \
  --serviceaccount="$namespace:adapter"
auth_binding=true
k create clusterrolebinding "$namespace-delegator" --clusterrole=system:auth-delegator --serviceaccount="$namespace:adapter"
cluster_bindings+=("$namespace-delegator")
n create role adapter-lister --verb=get,list,watch --resource=pods,services
n create rolebinding adapter-lister --role=adapter-lister --serviceaccount="$namespace:adapter"
n create -f "$fixture/workload.yaml"

for service in "$custom" "$external"; do
  version=${service%%.*} group=${service#*.}
  k create -f - <<YAML
apiVersion: apiregistration.k8s.io/v1
kind: APIService
metadata:
  name: $service
spec:
  group: $group
  version: $version
  groupPriorityMinimum: 100
  versionPriority: 100
  caBundle: $ca
  service: {namespace: $namespace, name: adapter, port: 443}
YAML
  services+=("$service")
done

log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*"; }
wait_for() {
  local timeout=$1 what=$2 deadline
  shift 2
  deadline=$((SECONDS + timeout))
  until "$@" >/dev/null 2>&1; do
    if (( SECONDS >= deadline )); then log "Timed out waiting for $what" >&2; return 1; fi
    sleep 2
  done
}
worker_path="/apis/apps/v1/namespaces/$namespace/deployments/worker"
replicas() {
  n get deployment worker -o json | jq -e --argjson n "$1" '.spec.replicas == $n and (.status.readyReplicas // 0) == $n'
}
desired() {
  k get --raw "$worker_path/scale" | jq -e --argjson n "$1" '.spec.replicas == $n'
}
queue() { n exec deploy/queue -- python3 /fixture/queue.py "$@"; }
controller_metrics() {
  n get hpa queue -o json | jq -e --arg source "$1" --argjson desired "$2" '
    .status.desiredReplicas == $desired and .status.lastScaleTime != null and
    any(.status.currentMetrics[]?; .type == $source) and
    any(.status.conditions[]?; .type == "ScalingActive" and .status == "True")'
}
controller_failed() {
  n get hpa queue -o json | jq -e --arg reason "FailedGet${1}Metric" '
    any(.status.conditions[]?; .type == "ScalingActive" and .status == "False" and .reason == $reason)'
}
scale_manager=kube-controller-manager
if [[ $profile == builtin ]]; then scale_manager=horizontal-pod-autoscaler; fi
owner() {
  n get deployment worker -o json --show-managed-fields | jq -e --arg manager "$scale_manager" '
    [.metadata.managedFields[]? | select(.subresource == "scale") | .manager] | unique == [$manager]'
}
expected_scale='[1]'
start_scale_watch() {
  local initial rv collection
  initial=$(k get --raw "$worker_path")
  jq -e '.spec.replicas == 1 and all(.metadata.managedFields[]?; .subresource != "scale")' <<<"$initial" >/dev/null
  rv=$(jq -er '.metadata.resourceVersion' <<<"$initial")
  jq -c '{type: "SNAPSHOT", object: .}' <<<"$initial" >"$scratch/scale-watch.jsonl"
  collection=${worker_path%/worker}
  (
    exec kubectl --kubeconfig "$kubeconfig" --context "$context" \
      --request-timeout=0 get --raw "$collection?watch=true&timeoutSeconds=7200&fieldSelector=metadata.name%3Dworker&resourceVersion=$rv"
  ) >>"$scratch/scale-watch.jsonl" 2>"$scratch/scale-watch.err" &
  scale_watch_pid=$!
}
scale_watch_reached() {
  kill -0 "$scale_watch_pid" 2>/dev/null &&
    cp "$scratch/scale-watch.jsonl" "$scratch/scale-checkpoint.jsonl" &&
    jq -es --arg rv "$1" 'any(.[]; .object.metadata.resourceVersion == $rv)' "$scratch/scale-checkpoint.jsonl"
}
check_scale_history() {
  [[ $profile == external ]] || return 0
  local rv
  if [[ $# == 1 ]]; then
    expected_scale=$(jq -c --argjson replicas "$1" '. + [$replicas]' <<<"$expected_scale")
  fi
  rv=$(k get --raw "$worker_path" | jq -er '.metadata.resourceVersion')
  wait_for 30 "Scale watch through resourceVersion $rv" scale_watch_reached "$rv"
  jq -es --arg rv "$rv" --arg manager "$scale_manager" --argjson expected "$expected_scale" '
    def scale_entries: [.metadata.managedFields[]? | select(.subresource == "scale")];
    def owners: scale_entries | map(.manager) | unique;
    first(range(0; length) as $i | select(.[$i].object.metadata.resourceVersion == $rv) | $i) as $last |
    reduce .[:$last + 1][] as $event (
      {replicas: [], generation: null, valid: true};
      $event.object as $worker |
      $worker.spec.replicas as $replicas |
      $worker.metadata.generation as $generation |
      .valid = (.valid and ($event.type == "SNAPSHOT" or $event.type == "MODIFIED")) |
      if .generation == null then
        .replicas = [$replicas]
      elif .replicas[-1] != $replicas then
        .replicas += [$replicas] |
        .valid = (.valid and $generation == .generation + 1)
      else
        .valid = (.valid and $generation == .generation)
      end |
      if (.replicas | length) == 1 then
        .valid = (.valid and ($worker | owners == []))
      else
        .valid = (.valid and ($worker | owners == [$manager]) and
          ($worker | scale_entries | any(.operation == "Update" and
            (.fieldsV1."f:spec" | has("f:replicas")))))
      end |
      .generation = $generation
    ) |
    if .valid and .replicas == $expected
    then {resourceVersion: $rv, scaleTransitions: .replicas, manager: $manager}
    else error("unexpected Scale history: \(.), expected \($expected)")
    end' "$scratch/scale-checkpoint.jsonl"
}
hold() {
  local deadline=$((SECONDS + 35))
  while (( SECONDS < deadline )); do "$@" >/dev/null; sleep 2; done
  "$@" >/dev/null
}
worker_generation() { n get deploy worker -o jsonpath='{.metadata.generation}'; }
unmodified_scale() { desired "$1" && [[ $(worker_generation) == "$2" ]]; }
read_adapter() {
  local source=$1 version=/apis/custom.metrics.k8s.io/v1beta2
  case "$source" in
    Pods) k get --raw "$version/namespaces/$namespace/pods/*/queue_worker_backlog?labelSelector=app%3Dworker&metricLabelSelector=queue%3Dwork" ;;
    Object) k get --raw "$version/namespaces/$namespace/services/queue/queue_service_backlog?metricLabelSelector=queue%3Dwork" ;;
    External) k get --raw "/apis/external.metrics.k8s.io/v1beta1/namespaces/$namespace/queue_external_backlog?labelSelector=queue%3Dwork" ;;
  esac
}
low_adapter() { read_adapter "$1" | jq -e '(.items | length > 0) and all(.items[]; .value == "0")'; }
adapter_discovered() {
  k get --raw /apis | jq -e '
    any(.groups[]; .name == "custom.metrics.k8s.io" and .preferredVersion.version == "v1beta2") and
    any(.groups[]; .name == "external.metrics.k8s.io" and .preferredVersion.version == "v1beta1")'
}

n wait --for=condition=Available --timeout=180s deploy/queue deploy/worker deploy/prometheus deploy/adapter
k wait --for=condition=Available --timeout=90s "apiservice/$custom" "apiservice/$external"
wait_for 90 "adapter API discovery after Prometheus starts scraping" adapter_discovered

if [[ $profile == external ]]; then
  k create -f - <<YAML
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: {name: $namespace-controller}
rules:
- apiGroups: ["", autoscaling]
  resources: [pods, horizontalpodautoscalers]
  verbs: [get, list, watch]
YAML
  cluster_roles+=("$namespace-controller")
  k create clusterrolebinding "$namespace-controller" --clusterrole="$namespace-controller" \
    --serviceaccount="$namespace:stock-hpa"
  cluster_bindings+=("$namespace-controller")
  n create -f - <<'YAML'
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata: {name: stock-hpa}
rules:
- apiGroups: [apps]
  resources: [deployments/scale]
  verbs: [get, update]
- apiGroups: [autoscaling]
  resources: [horizontalpodautoscalers/status]
  verbs: [update]
- apiGroups: [custom.metrics.k8s.io, external.metrics.k8s.io]
  resources: ["*"]
  verbs: [get, list]
- apiGroups: [""]
  resources: [events]
  verbs: [create, patch, update]
YAML
  n create rolebinding stock-hpa --role=stock-hpa --serviceaccount="$namespace:stock-hpa"
fi

create_hpa() {
  local source=$1 minimum=${2:-1} key name
  case "$source" in
    Pods) key=pods name=queue_worker_backlog ;;
    Object) key=object name=queue_service_backlog ;;
    External) key=external name=queue_external_backlog ;;
  esac
  jq -n --arg type "$source" --arg key "$key" --arg name "$name" --argjson min "$minimum" '
    {apiVersion: "autoscaling/v2", kind: "HorizontalPodAutoscaler", metadata: {name: "queue"},
      spec: {scaleTargetRef: {apiVersion: "apps/v1", kind: "Deployment", name: "worker"},
        minReplicas: $min, maxReplicas: 3, behavior: {scaleDown: {stabilizationWindowSeconds: 0}},
        metrics: [{type: $type, ($key): {metric: {name: $name, selector: {
          matchExpressions: [{key: "queue", operator: "In", values: ["work"]}]
        }}, target: {type: "AverageValue", averageValue: "30"}}}]}} |
    if $type == "Object" then .spec.metrics[0].object.describedObject =
        {apiVersion: "v1", kind: "Service", name: "queue"} else . end' | n create -f -
}

no_controller() {
  desired 1 && n get hpa queue -o json | jq -e '(.status.conditions // []) == []'
}

if [[ $profile == external ]]; then
  log "Checking disabled reconciliation before the stock controller starts"
  start_scale_watch
  create_hpa External 2
  hold no_controller
  check_scale_history
  n delete hpa queue --wait
  n create -f "$fixture/controller.yaml"
  n wait --for=condition=Available --timeout=180s deploy/stock-hpa
fi

for type in Pods Object External; do
  log "$profile $type waiting for low demand and one Ready worker"
  wait_for 90 "$type series" low_adapter "$type"
  wait_for 90 "one Ready worker" replicas 1
  create_hpa "$type"
  wait_for 90 "$type at idle" n wait --for=condition=ScalingActive hpa/queue --timeout=1s
  desired 1 >/dev/null
  queue /paused value=true
  before=$(queue / | jq -c '.completed')
  queue /enqueue jobs=90
  log "$profile $type scale-up"
  wait_for 150 "$type scale-up" replicas 3
  wait_for 90 "$type status at three replicas" controller_metrics "$type" 3
  owner >/dev/null
  check_scale_history 3
  read_adapter "$type"

  log "$profile $type missing selected series"
  queue /hide source="$type"
  wait_for 120 "$type missing series condition" controller_failed "$type"
  desired 3 >/dev/null
  queue /hide source=none
  wait_for 90 "$type resumes before the outage" controller_metrics "$type" 3
  check_scale_history

  log "$profile $type adapter outage and queue drain"
  generation=$(worker_generation)
  n scale deploy/adapter --replicas=0
  wait_for 90 "APIService unavailable" k wait --for=condition=Available=false "apiservice/$custom" --timeout=1s
  queue /paused value=false
  drained() { queue / | jq -e --argjson before "$before" '
    .depth == 0 and ([.completed | to_entries[] | .value - ($before[.key] // 0)] | add) == 90 and
    ([.completed | to_entries[] | select(.value > ($before[.key] // 0))] | length >= 2)'; }
  wait_for 90 "all jobs drained by workers" drained
  wait_for 90 "$type adapter outage condition" controller_failed "$type"
  hold unmodified_scale 3 "$generation"
  owner >/dev/null
  check_scale_history

  log "$profile $type recovery and scale-down"
  n scale deploy/adapter --replicas=1
  k wait --for=condition=Available --timeout=150s "apiservice/$custom" "apiservice/$external"
  wait_for 90 "$type recovered zero backlog" low_adapter "$type"
  wait_for 150 "$type scale-down" replicas 1
  wait_for 90 "$type recovered status" controller_metrics "$type" 1
  owner >/dev/null
  check_scale_history 1
  n get hpa queue -o json
  n delete hpa queue --wait
done

if [[ $profile == external ]]; then
  log "Checking controller outage and exclusive ownership after restart"
  n scale deploy/stock-hpa --replicas=0
  stock_hpa_stopped() { n get pods -l app=stock-hpa -o json | jq -e '.items | length == 0'; }
  wait_for 90 "stock controller Pods removed" stock_hpa_stopped
  create_hpa External 2
  hold no_controller
  check_scale_history
  n scale deploy/stock-hpa --replicas=1
  wait_for 150 "stock controller scaled to the new minimum" replicas 2
  owner >/dev/null
  check_scale_history 2
fi

log "$profile Pod, Object and External metric checks passed"
