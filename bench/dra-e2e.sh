#!/usr/bin/env bash
# Run against a disposable stock Kubernetes v1.33.13 or litek8s cluster.
# See docs/dra.md for cluster setup, native driver builds and restart hooks.
set -euo pipefail
umask 077

: "${KUBECONFIG:?Set KUBECONFIG to the disposable DRA test cluster}"
: "${DRA_NODE:?Set DRA_NODE to the hostname of the Linux worker that will run the driver}"
: "${DRA_RESTART_HOOK:?Set DRA_RESTART_HOOK to the cluster script that handles agent NODE and server}"
target=${1:-}
driver=${DRA_DRIVER_IMAGE:-registry.k8s.io/dra-example-driver/dra-example-driver@sha256:50358e27c213a483c23d15f1cd9ea47cf59ae706cbf7e6dc56d38db8fbf7ec05}
busybox=docker.io/library/busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
# The pinned driver and the field assertions use the v1beta1 wire format.
resource_slice=resourceslices.v1beta1.resource.k8s.io
resource_claim=resourceclaims.v1beta1.resource.k8s.io
claim_template=resourceclaimtemplates.v1beta1.resource.k8s.io
device_class=deviceclasses.v1beta1.resource.k8s.io
ns="dra-e2e-$(date +%s)-$$"
artifacts=${DRA_ARTIFACTS:-$(mktemp -d "${TMPDIR:-/tmp}/litek8s-dra-e2e.XXXXXX")}
timeout=${DRA_WAIT_SECONDS:-240}
mkdir -p "$artifacts"

log() { printf '[dra-e2e] %s\n' "$*" >&2; }
die() { log "$*"; exit 1; }
k() { kubectl --kubeconfig "$KUBECONFIG" --request-timeout=25s "$@"; }
n() { k -n "$ns" "$@"; }

mixed=${SPEC18_MIXED:-0}
if [[ $mixed == 1 ]]; then
  here=$(cd "$(dirname "$0")" && pwd)
  # shellcheck source=spec12-vm-state.sh
  source "$here/spec12-vm-state.sh"
  : "${BENCH_WORK:?set the Spec 12 scratch directory}"
  [[ $target == litek8s && $DRA_NODE == lk2 && $KUBECONFIG == "$BENCH_WORK/spec12.kubeconfig" ]]
  spec12_owns "$BENCH_WORK" csi
  spec12_check_uid "$BENCH_WORK" "$KUBECONFIG"
  k get csinode "$DRA_NODE" -o json | jq -e '
    [.spec.drivers[].name] == ["hostpath.csi.k8s.io"]' >/dev/null
  k get storageclass spec11-csi-delete -o json | jq -e '
    .provisioner == "hostpath.csi.k8s.io" and .reclaimPolicy == "Delete"' >/dev/null
fi

[[ "$DRA_NODE" =~ ^[a-z0-9]([-a-z0-9.]*[a-z0-9])?$ ]] || die 'Invalid worker hostname'
[[ "$driver" =~ ^[a-z0-9._:/-]+@sha256:[0-9a-f]{64}$ ]] || die 'Use a digest-pinned driver image'
[[ "$timeout" =~ ^[1-9][0-9]{0,3}$ ]] || die 'Invalid DRA_WAIT_SECONDS'
[[ -x "$DRA_RESTART_HOOK" ]] || die 'DRA_RESTART_HOOK must be an executable path'
version=$(k get --raw /version | tee "$artifacts/version.json" | jq -er .gitVersion)
case "$target:$version" in
  upstream:v1.33.13|litek8s:*+litek8s*) ;;
  *) die "Unexpected version $version for target $target (expected upstream or litek8s)" ;;
esac
k get node "$DRA_NODE" -o json >"$artifacts/node.json"
if [[ ${SPEC18_VERIFY_DEFAULTS:-0} == 1 ]]; then
    jq -e '.metadata.annotations["litek8s.dev/plugin-capabilities"] | fromjson | .dra' "$artifacts/node.json" >/dev/null
fi
[[ $(jq -r '.metadata.labels["kubernetes.io/hostname"]' "$artifacts/node.json") == "$DRA_NODE" ]] ||
    die 'The node must carry kubernetes.io/hostname equal to its name'
[[ $(jq -r .status.nodeInfo.operatingSystem "$artifacts/node.json") == linux ]] || die 'The worker must run Linux'
if [[ -z ${DRA_DRIVER_IMAGE:-} && $(jq -r .status.nodeInfo.architecture "$artifacts/node.json") != amd64 ]]; then
  die 'The published v0.1.0 image is amd64-only. Use the native ARM64 build or an amd64 guest.'
fi
k get --raw /apis/resource.k8s.io/v1beta1 >"$artifacts/discovery.json"
[[ $(k get "$resource_slice" --field-selector spec.driver=gpu.example.com -o json | jq '.items | length') == 0 ]] ||
    die 'The fixture requires exclusive use of the example driver identity'
printf '%s\n' "$driver" >"$artifacts/driver-image"

wait_for() {
  local label="$1"; shift
  local deadline=$((SECONDS + timeout))
  until "$@"; do
    (( SECONDS < deadline )) || die "Timed out waiting for $label (evidence in $artifacts)"
    sleep 2
  done
}

collect() {
  n get "pods,$resource_claim,$claim_template,events" -o yaml >"$artifacts/objects.yaml" 2>&1 || true
  k get "$resource_slice" --field-selector spec.driver=gpu.example.com -o yaml >"$artifacts/slices.yaml" 2>&1 || true
  n logs daemonset/example-driver >"$artifacts/driver.log" 2>&1 || true
  for pod in holder contender; do
    n describe pod "$pod" >"$artifacts/$pod.describe" 2>&1 || true
  done
}

cleanup() {
  local status=$?
  trap - EXIT
  collect
  if ! n delete pod holder contender --ignore-not-found --timeout="${timeout}s" >/dev/null; then
    log "Pod cleanup is still pending in $ns. The driver is still available for retries."
    exit 1
  fi
  if ! n delete "$resource_claim" --all --timeout="${timeout}s" >/dev/null; then
    log "Claim cleanup is still pending in $ns. The driver is still available for retries."
    exit 1
  fi
  k delete namespace "$ns" --ignore-not-found --timeout="${timeout}s" >/dev/null || status=1
  k delete "$device_class,clusterrole,clusterrolebinding" "$ns" --ignore-not-found >/dev/null || status=1
  k delete "$resource_slice" --field-selector "spec.driver=gpu.example.com,spec.nodeName=$DRA_NODE" >/dev/null || status=1
  log "Evidence in $artifacts"
  exit "$status"
}

k create namespace "$ns"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
k apply --server-side -f - <<MANIFEST
apiVersion: v1
kind: ServiceAccount
metadata: {name: example-driver, namespace: $ns}
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: {name: $ns}
rules:
- apiGroups: [resource.k8s.io]
  resources: [resourceclaims]
  verbs: [get]
- apiGroups: [""]
  resources: [nodes]
  verbs: [get]
- apiGroups: [resource.k8s.io]
  resources: [resourceslices]
  verbs: [get, list, watch, create, patch, update, delete]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: {name: $ns}
roleRef: {apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: $ns}
subjects:
- {kind: ServiceAccount, name: example-driver, namespace: $ns}
---
apiVersion: resource.k8s.io/v1beta1
kind: DeviceClass
metadata: {name: $ns}
spec:
  selectors:
  - cel: {expression: "device.driver == 'gpu.example.com'"}
---
apiVersion: apps/v1
kind: DaemonSet
metadata: {name: example-driver, namespace: $ns}
spec:
  selector:
    matchLabels: {app: example-driver}
  template:
    metadata:
      labels: {app: example-driver}
    spec:
      nodeSelector: {kubernetes.io/hostname: "$DRA_NODE"}
      serviceAccountName: example-driver
      containers:
      - name: driver
        image: $driver
        command: [/usr/bin/dra-example-kubeletplugin]
        securityContext: {privileged: true}
        env:
        - {name: NUM_DEVICES, value: "1"}
        - {name: CDI_ROOT, value: /var/run/cdi}
        - name: NODE_NAME
          valueFrom: {fieldRef: {fieldPath: spec.nodeName}}
        volumeMounts:
        - {name: registrar, mountPath: /var/lib/kubelet/plugins_registry}
        - {name: plugins, mountPath: /var/lib/kubelet/plugins}
        - {name: cdi, mountPath: /var/run/cdi}
      volumes:
      - name: registrar
        hostPath: {path: /var/lib/kubelet/plugins_registry, type: DirectoryOrCreate}
      - name: plugins
        hostPath: {path: /var/lib/kubelet/plugins, type: DirectoryOrCreate}
      - name: cdi
        hostPath: {path: /var/run/cdi, type: DirectoryOrCreate}
MANIFEST

driver_ready() {
  n get pods -l app=example-driver -o json | jq -e '
    any(.items[]; .metadata.deletionTimestamp == null and
      any(.status.conditions[]?; .type == "Ready" and .status == "True"))
  ' >/dev/null
}

inventory() {
  k get "$resource_slice" --field-selector "spec.driver=gpu.example.com,spec.nodeName=$DRA_NODE" -o json |
    jq -e --arg node "$DRA_NODE" '
      [.items[].spec] as $s | ($s | length) == 1 and
      $s[0].nodeName == $node and $s[0].pool.resourceSliceCount == 1 and
      $s[0].devices[0].basic.capacity.memory.value == "80Gi" and
      ($s[0].devices | length) == 1
    ' >/dev/null
}
wait_for 'the driver Pod' driver_ready
wait_for inventory inventory
k get "$resource_slice" --field-selector "spec.driver=gpu.example.com,spec.nodeName=$DRA_NODE" -o json >"$artifacts/inventory.json"

n apply --server-side -f - <<MANIFEST
apiVersion: resource.k8s.io/v1beta1
kind: ResourceClaim
metadata: {name: held}
spec:
  devices:
    requests:
    - name: mock
      deviceClassName: $ns
      selectors:
      - cel: {expression: "device.capacity['gpu.example.com'].memory.compareTo(quantity('40Gi')) >= 0"}
---
apiVersion: resource.k8s.io/v1beta1
kind: ResourceClaimTemplate
metadata: {name: generated}
spec:
  spec:
    devices:
      requests:
      - name: mock
        deviceClassName: $ns
        selectors:
        - cel: {expression: "device.capacity['gpu.example.com'].memory.compareTo(quantity('40Gi')) >= 0"}
MANIFEST

volume=
mount=
if [[ $mixed == 1 ]]; then
  n create -f - <<MANIFEST
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: mixed}
spec:
  accessModes: [ReadWriteOnce]
  storageClassName: spec11-csi-delete
  resources: {requests: {storage: 64Mi}}
MANIFEST
  volume='volumes: [{name: proof, persistentVolumeClaim: {claimName: mixed}}]'
  mount='volumeMounts: [{name: proof, mountPath: /proof}]'
fi

create_pod() {
  n apply --server-side -f - <<MANIFEST
apiVersion: v1
kind: Pod
metadata: {name: $1}
spec:
  terminationGracePeriodSeconds: 1
  $volume
  resourceClaims:
  - {name: gpu, $2: $3}
  containers:
  - name: consumer
    image: $busybox
    $mount
    command: [sleep, "3600"]
    resources:
      claims:
      - {name: gpu, request: mock}
  - name: observer
    image: $busybox
    command: [sleep, "3600"]
MANIFEST
}

ready() {
  n get pod "$1" -o json | jq -e --arg node "$DRA_NODE" '
    .spec.nodeName == $node and any(.status.conditions[]?; .type == "Ready" and .status == "True")
  ' >/dev/null
}

allocation() {
  local pod_uid
  pod_uid=$(n get pod "$1" -o jsonpath='{.metadata.uid}')
  n get "$resource_claim" "$2" -o json | jq -ecS --arg uid "$pod_uid" --arg node "$DRA_NODE" '
    select(any(.status.reservedFor[]?; .uid == $uid and .resource == "pods")) |
    .status.allocation.devices.results |
    select(length == 1 and .[0].driver == "gpu.example.com" and .[0].pool == $node and .[0].request == "mock")
  '
}

cdi() {
  local uid consumer observer
  uid=$(n get "$resource_claim" "$2" -o jsonpath='{.metadata.uid}') || return
  consumer=$(n exec "$1" -c consumer -- env) || return
  observer=$(n exec "$1" -c observer -- env) || return
  [[ "$consumer" == *"GPU_DEVICE_0_RESOURCE_CLAIM=$uid"* && "$observer" != *"RESOURCE_CLAIM=$uid"* ]]
}

pending() {
  n get pod contender -o json | jq -e '
    (.spec.nodeName // "") == "" and
    any(.status.conditions[]?; .type == "PodScheduled" and .reason == "Unschedulable")
  ' >/dev/null
}

unprepared() {
  n logs daemonset/example-driver | awk -v min="$1" '/NodeUnPrepareResource is called/ { count++ } END {exit !(count > min)}'
}

unprepare_count() {
  n logs daemonset/example-driver | awk '/NodeUnPrepareResource is called/ { count++ } END {print count + 0}'
}

gone() {
  local name
  name=$(n get "$1" "$2" --ignore-not-found -o name) && [[ -z "$name" ]]
}

idle_claim() {
  n get "$resource_claim" "$1" -o json | jq -e '
    .status.allocation == null and ((.status.reservedFor // []) | length) == 0
  ' >/dev/null
}

create_pod holder resourceClaimName held
wait_for 'the holder Pod and its CDI devices' ready holder
wait_for 'the holder claim UID in the consumer only' cdi holder held
allocation holder held >"$artifacts/allocation-before.json"
holder_uid=$(n get pod holder -o jsonpath='{.metadata.uid}')
if [[ $mixed == 1 ]]; then
  mixed_pv=$(n get pvc mixed -o json | jq -er '.spec.volumeName | select(length > 0)')
  k get "pv/$mixed_pv" -o json | jq -e '.spec.csi.driver == "hostpath.csi.k8s.io"' >/dev/null
  # The positional parameter belongs to the consumer's shell.
  # shellcheck disable=SC2016
  n exec holder -c consumer -- sh -ec 'echo "$1" >/proof/uid' sh "$holder_uid"
  # Exercise real allocations and a worker restart while the other two
  # drivers still have a mounted volume and a prepared claim on that worker.
  SPEC18_VM_DEVICE=1 "$here/device-plugin-e2e.sh" "$KUBECONFIG" "$DRA_NODE" \
    "$DRA_RESTART_HOOK" agent "$DRA_NODE" | tee "$artifacts/device-plugin.log"
  wait_for 'holder CDI after device plugin restart' cdi holder held
  [[ $(n exec holder -c consumer -- cat /proof/uid) == "$holder_uid" ]]
  allocation holder held >"$artifacts/allocation-mixed.json"
  cmp "$artifacts/allocation-before.json" "$artifacts/allocation-mixed.json"
fi
create_pod contender resourceClaimTemplateName generated
wait_for 'the competing Pod to be unschedulable' pending
contender_claim=$(n get pod contender -o jsonpath='{.status.resourceClaimStatuses[0].resourceClaimName}')
[[ -n "$contender_claim" ]] || die 'Expected a generated ResourceClaim for the competing Pod'
contender_uid=$(n get pod contender -o jsonpath='{.metadata.uid}')
n get "$resource_claim" "$contender_claim" -o json | jq -e --arg uid "$contender_uid" '
  any(.metadata.ownerReferences[]?; .uid == $uid and .kind == "Pod" and .controller)
' >/dev/null
idle_claim "$contender_claim"
n get pod contender -o json >"$artifacts/contention.json"

"$DRA_RESTART_HOOK" agent "$DRA_NODE" | tee "$artifacts/agent-restart.log"
"$DRA_RESTART_HOOK" server | tee "$artifacts/server-restart.log"
wait_for 'the holder after both restarts' ready holder
wait_for 'the same holder and its CDI allocation' cdi holder held
[[ "$holder_uid" == "$(n get pod holder -o jsonpath='{.metadata.uid}')" ]] || die 'The holder Pod was replaced'
allocation holder held >"$artifacts/allocation-after.json"
cmp "$artifacts/allocation-before.json" "$artifacts/allocation-after.json"
pending
idle_claim "$contender_claim"

driver_pod=$(n get pods -l app=example-driver -o jsonpath='{.items[0].metadata.name}')
n logs "$driver_pod" >"$artifacts/driver-before-restart.log"
n delete pod "$driver_pod" --wait=false
wait_for 'the old driver Pod to terminate' gone pod "$driver_pod"
wait_for 'the replacement driver Pod' driver_ready
wait_for 'republished inventory following kubelet and driver restart' inventory
wait_for 'the holder CDI after the driver restart' cdi holder held
before=$(unprepare_count)
n delete pod holder --wait=false
wait_for 'the holder to terminate' gone pod holder
wait_for 'the driver to unprepare the holder claim' unprepared "$before"
wait_for 'the named claim to deallocate' idle_claim held
wait_for 'the competing Pod to acquire the released device' ready contender
wait_for 'the competing Pod CDI to expose its own claim UID' cdi contender "$contender_claim"
allocation contender "$contender_claim" >"$artifacts/contender-allocation.json"
if [[ $mixed == 1 ]]; then
  [[ $(n exec contender -c consumer -- cat /proof/uid) == "$holder_uid" ]]
fi
jq -e --slurp '.[0][0].device == .[1][0].device' "$artifacts/allocation-before.json" "$artifacts/contender-allocation.json" >/dev/null

before=$(unprepare_count)
n delete pod contender --wait=false
wait_for 'the contender to terminate' gone pod contender
wait_for 'the driver to unprepare the generated claim' unprepared "$before"
wait_for 'the generated claim to disappear' gone "$resource_claim" "$contender_claim"
n delete "$resource_claim" held --timeout="${timeout}s"
if [[ $mixed == 1 ]]; then
  n delete pvc mixed --timeout="${timeout}s"
  k wait "pv/$mixed_pv" --for=delete --timeout="${timeout}s"
  log 'PASS concurrent CSI I/O, DRA claim delivery and device plugin allocation'
fi
n logs daemonset/example-driver >"$artifacts/driver-lifecycle.log"
log 'PASS inventory, scheduling, contention, CDI isolation, restarts and claim cleanup'
