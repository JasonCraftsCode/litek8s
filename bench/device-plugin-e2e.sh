#!/usr/bin/env bash
# Run as root on the disposable Linux node, or target lk2 in a Spec 12 VM.
set -euo pipefail
KCFG=${1:?usage: device-plugin-e2e.sh isolated-kubeconfig node restart-command [args...]}
NODE=${2:?node name is required}
shift 2
[[ $# -gt 0 ]] || { echo "a restart command is required" >&2; exit 2; }
if [[ ${SPEC18_VM_DEVICE:-0} == 1 ]]; then
    here=$(cd "$(dirname "$0")" && pwd)
    # shellcheck source=spec12-vm-state.sh
    source "$here/spec12-vm-state.sh"
    : "${BENCH_WORK:?set the Spec 12 scratch directory}"
    [[ $NODE == lk2 && $KCFG == "$BENCH_WORK/spec12.kubeconfig" &&
       -z ${BENCH_HOST_lk2:-} && ! -f $BENCH_WORK/vms/lk2/target ]]
    spec12_litek8s_profile "$BENCH_WORK" >/dev/null
    spec12_check_uid "$BENCH_WORK" "$KCFG"
    on_node() { "$here/vm.sh" ssh "$NODE" sudo bash -se; }
else
    [[ $EUID -eq 0 ]] || { echo "run as root on the node" >&2; exit 2; }
    on_node() { bash -se; }
fi
on_node <<'CHECK'
[[ -S /var/lib/kubelet/device-plugins/kubelet.sock ]] || { echo "device plugin registration socket is missing" >&2; exit 2; }
for id in Dev-1 Dev-2; do
    [[ ! -e /tmp/$id && ! -L /tmp/$id ]] || { echo "/tmp/$id already exists" >&2; exit 2; }
done
CHECK

# Kubernetes v1.33.13 pins tag 1.7 in its sample-device-plugin e2e manifest.
IMAGE=registry.k8s.io/e2e-test-images/sample-device-plugin:1.7@sha256:333840c95378b183bb004a858fd456a2db0116e285b45f57c42e25a17fe130b5
RESOURCE=example.com/resource
NS=dp-e2e-$(date +%s)-$$
k() { kubectl --kubeconfig "$KCFG" --request-timeout=15s "$@"; }
kn() { k -n "$NS" "$@"; }
HOSTNAME_LABEL=$(k get node "$NODE" -o json | jq -er '.metadata.labels["kubernetes.io/hostname"]')
k get node "$NODE" -o json | jq -e --arg r "$RESOURCE" '(.status.allocatable[$r] // "0") == "0"' >/dev/null
k create namespace "$NS" >/dev/null
cleanup() {
    local rc=$?
    if [[ $rc != 0 ]]; then
        kn get pods -o wide >&2 || true
        kn logs sample --tail=25 >&2 || true
        k get node "$NODE" -o json | jq '.status | {capacity, allocatable}' >&2 || true
    fi
    if ! kn delete pod --all --timeout=40s --ignore-not-found >/dev/null; then
        k delete namespace "$NS" --wait=false >/dev/null || true
        return 1
    fi
    k delete namespace "$NS" --timeout=40s >/dev/null
    on_node <<< 'rm -f -- /tmp/Dev-1 /tmp/Dev-2'
}
trap cleanup EXIT
k label namespace "$NS" pod-security.kubernetes.io/enforce=privileged >/dev/null
kn create serviceaccount fixture >/dev/null

plugin() {
    kn create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: sample}
spec:
  nodeName: $NODE
  serviceAccountName: fixture
  terminationGracePeriodSeconds: 2
  containers:
  - name: plugin
    image: $IMAGE
    securityContext: {privileged: true}
    volumeMounts:
    - {name: sockets, mountPath: /var/lib/kubelet/device-plugins}
    - {name: device-files, mountPath: /tmp}
  volumes:
  - name: sockets
    hostPath: {path: /var/lib/kubelet/device-plugins, type: Directory}
  - name: device-files
    hostPath: {path: /tmp, type: Directory}
YAML
}

consumer() {
    kn create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $1}
spec:
  nodeSelector:
    kubernetes.io/hostname: "$HOSTNAME_LABEL"
  serviceAccountName: fixture
  terminationGracePeriodSeconds: 2
  containers:
  - name: app
    image: docker.io/library/busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
    command: [sh, -ec]
    args:
    - |
      set -- /tmp/Dev-*
      test "\$#" = 1
      test -f "\$1"
      echo "\$1"
      exec sleep 3600
    resources:
      limits:
        $RESOURCE: 1
YAML
}

resources() {
    local capacity=$1 allocatable=$2
    local end=$((SECONDS + 120))
    while (( SECONDS < end )); do
        if k get node "$NODE" -o json | jq -e --arg r "$RESOURCE" --arg c "$capacity" --arg a "$allocatable" '
            (.status.capacity[$r] // "0") == $c and (.status.allocatable[$r] // "0") == $a
        ' >/dev/null; then return; fi
        sleep 1
    done
    echo "timed out waiting for $RESOURCE capacity=$capacity allocatable=$allocatable" >&2
    return 1
}

wait_ready() {
    # The api server may also restart with the bundled agent.
    local end=$((SECONDS + 120))
    until kn get pod "$1" -o json | jq -e 'any(.status.conditions[]?; .type == "Ready" and .status == "True")' >/dev/null; do
        (( SECONDS < end )) || { echo "timed out waiting for $1" >&2; return 1; }
        sleep 1
    done
}
device() {
    local path end=$((SECONDS + 45))
    # The container's shell expands the positional parameters.
    # shellcheck disable=SC2016
    until path=$(kn exec "$1" -- sh -ec 'set -- /tmp/Dev-*; test "$#" = 1; test -f "$1"; echo "$1"' 2>/dev/null); do
        (( SECONDS < end )) || { echo "could not verify $1 device mount" >&2; return 1; }
        sleep 1
    done
    [[ $path == /tmp/Dev-1 || $path == /tmp/Dev-2 ]]
    printf '%s\n' "$path"
}
container_id() { kn get pod "$1" -o json | jq -er '.status.containerStatuses[0].containerID'; }
registrations() {
    kn logs sample | awk '/Device Plugin registered with the Kubelet/ { count++ } END { print count+0 }'
}
wait_reregistered() {
    local previous=$1 count end=$((SECONDS + 120))
    # Node status can still show the previous inventory after kubelet restarts.
    while (( SECONDS < end )); do
        if count=$(registrations) && (( count > previous )); then return; fi
        sleep 1
    done
    echo "timed out waiting for the sample plugin to register with the restarted agent" >&2
    return 1
}

if [[ ${SPEC18_VERIFY_DEFAULTS:-0} == 1 ]]; then
    k get node "$NODE" -o json | jq -e '.metadata.annotations["litek8s.dev/plugin-capabilities"] | fromjson | .devicePlugins' >/dev/null
fi
start=$SECONDS
plugin
resources 2 2
printf 'initial_registration_seconds=%s\n' "$((SECONDS - start))"
consumer first
consumer second
wait_ready first
wait_ready second
first_device=$(device first)
second_device=$(device second)
[[ $first_device != "$second_device" ]]
first_id=$(container_id first)
second_id=$(container_id second)
consumer third
kn wait pod/third --for=condition=PodScheduled=false --timeout=45s
kn get pod third -o json | jq -e --arg resource "$RESOURCE" '
    (.spec.nodeName // "") == "" and any(.status.conditions[]?;
        .type == "PodScheduled" and .status == "False" and .reason == "Unschedulable"
        and (.message | contains("Insufficient " + $resource)))
' >/dev/null

before_restart=$(registrations)
test "$before_restart" -gt 0
start=$SECONDS
"$@"
wait_reregistered "$before_restart"
resources 2 2
wait_ready first
wait_ready second
[[ $(container_id first) == "$first_id" && $(container_id second) == "$second_id" ]]
[[ $(device first) == "$first_device" && $(device second) == "$second_device" ]]
printf 'agent_recovery_seconds=%s\n' "$((SECONDS - start))"
echo "agent restart kept running containers and their devices"

start=$SECONDS
kn delete pod sample --timeout=45s
resources 2 0
printf 'withdrawal_seconds=%s\n' "$((SECONDS - start))"
[[ $(device first) == "$first_device" && $(device second) == "$second_device" ]]
start=$SECONDS
plugin
resources 2 2
printf 'plugin_reregistration_seconds=%s\n' "$((SECONDS - start))"
[[ -z $(kn get pod third -o jsonpath='{.spec.nodeName}') ]]
start=$SECONDS
kn delete pod first --timeout=45s
wait_ready third
printf 'device_reuse_seconds=%s\n' "$((SECONDS - start))"
[[ $(device third) == "$first_device" && $(device second) == "$second_device" ]]
echo "plugin restart recovered capacity and Pod teardown recycled only the released device"

kn delete pod second third --timeout=45s
consumer fourth
wait_ready fourth
device fourth
kn delete pod fourth sample --timeout=45s
resources 2 0
echo "device plugin disconnect withdrew allocatable devices"
