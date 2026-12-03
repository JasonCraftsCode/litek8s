#!/usr/bin/env bash
# Run the same mounted filesystem expansion on disposable litek8s and kubeadm clusters.
set -euo pipefail
usage="usage: $0 KUBECONFIG HOOK LINUX_PROXY [--reference]"
KCFG=${1:?$usage}
HOOK=${2:?$usage}
PROXY=${3:?$usage}
profile=${4:-}
[[ -x "$HOOK" && -f "$PROXY" && ( -z "$profile" || "$profile" == --reference ) && $# -le 4 ]] || {
    echo "$usage" >&2
    exit 2
}
here=$(cd "$(dirname "$0")" && pwd)
NODE=${CSI_DRIVER_NODE:-lk2}
export KUBECONFIG="$KCFG"
NS=spec12-csi-expand
DRIVER_NS=spec11-csi
CLASS=spec12-csi-expand
DRIVER=hostpath.csi.k8s.io
k() { kubectl --kubeconfig "$KCFG" "$@"; }
ns() { k -n "$NS" "$@"; }
host() { "$HOOK" expansion "$1" "$NODE" "${@:2}"; }
die() { echo "$*" >&2; exit 1; }

setup=--setup-only
if [[ "$profile" == --reference ]]; then
    k get --raw /version | jq -e '.gitVersion == "v1.33.13"' >/dev/null
    setup=--reference-setup-only
else
    k get --raw /litek8s/v1/integrations | jq -e '.enableCsi' >/dev/null
fi
for object in "namespace/$NS" "namespace/$DRIVER_NS" "csidriver/$DRIVER" \
    "storageclass/$CLASS" storageclass/spec11-csi storageclass/spec11-csi-delete \
    clusterrolebinding/spec11-csi-provisioner clusterrolebinding/spec11-csi-attacher \
    clusterrolebinding/spec12-csi-resizer; do
    [[ -z $(k get "$object" --ignore-not-found -o name) ]] || die "An unused CSI fixture is required. Found $object."
done

agent_stopped=false
cleanup() {
    local status=$?
    if ((status != 0)); then
        ns get pod,pvc -o wide >&2 || true
        ns get events >&2 || true
        k get pv,volumeattachment -o wide >&2 || true
        k -n "$DRIVER_NS" logs driver -c resizer --tail=40 >&2 || true
        host diagnostics >&2 || true
    fi
    if "$agent_stopped"; then "$HOOK" agent start "$NODE" || status=1; fi
    host release || status=1
    ns delete pod writer --ignore-not-found --wait=true --timeout=3m || status=1
    ns delete pvc data --ignore-not-found --wait=true --timeout=2m || status=1
    if [[ -n ${pv:-} ]]; then k wait "pv/$pv" --for=delete --timeout=2m || status=1; fi
    k delete namespace "$NS" "$DRIVER_NS" --ignore-not-found --wait=true --timeout=3m || status=1
    k delete storageclass "$CLASS" spec11-csi spec11-csi-delete --ignore-not-found || status=1
    k delete csidriver "$DRIVER" --ignore-not-found || status=1
    k delete clusterrolebinding spec11-csi-provisioner spec11-csi-attacher spec12-csi-resizer --ignore-not-found || status=1
    host cleanup || status=1
    if ((status == 0)); then echo "CSI mounted expansion, filesystem size, data, and restart retry passed"; fi
    exit "$status"
}

host setup "$PROXY"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
CSI_DRIVER_NODE="$NODE" CSI_EXPANSION_FIXTURE=1 "$here/csi-integration-e2e.sh" "$KCFG" "$setup"
k create namespace "$NS"
ns wait serviceaccount/default --for=create --timeout=45s
ns create -f - <<YAML
apiVersion: storage.k8s.io/v1
kind: StorageClass
metadata: {name: $CLASS}
provisioner: $DRIVER
reclaimPolicy: Delete
volumeBindingMode: WaitForFirstConsumer
allowVolumeExpansion: false
allowedTopologies:
- matchLabelExpressions:
  - key: topology.hostpath.csi/node
    values: [$NODE]
---
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: data}
spec:
  storageClassName: $CLASS
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 64Mi}}
---
apiVersion: v1
kind: Pod
metadata: {name: writer}
spec:
  terminationGracePeriodSeconds: 2
  containers:
  - name: writer
    image: busybox:1.36.1
    command: [sh, -ec]
    args:
    - |
      dd if=/dev/urandom of=/data/proof bs=1M count=4
      tick=0
      while :; do
          dd if=/dev/zero of=/data/churn bs=64k count=1 2>/dev/null
          tick=\$((tick + 1))
          printf '%s\n' "\$tick" >/data/tick.new
          mv /data/tick.new /data/tick
          sync
          sleep 1
      done
    readinessProbe:
      exec: {command: [test, -s, /data/tick]}
      periodSeconds: 1
    volumeMounts: [{name: data, mountPath: /data}]
  volumes:
  - name: data
    persistentVolumeClaim: {claimName: data}
YAML
ns wait pod/writer --for=condition=Ready --timeout=3m
ns wait pvc/data --for='jsonpath={.status.capacity.storage}=64Mi' --timeout=30s
pv=$(ns get pvc data -o jsonpath='{.spec.volumeName}')
k get "pv/$pv" -o json | jq -e --arg driver "$DRIVER" '.spec.csi.driver == $driver and .spec.capacity.storage == "64Mi"' >/dev/null
container_id() { ns get pod writer -o jsonpath='{.status.containerStatuses[0].containerID}'; }
pod_id() { ns get pod writer -o jsonpath='{.metadata.uid}'; }
checksum() { ns exec writer -- sha256sum /data/proof; }
fs_blocks() { ns exec writer -- df -Pk /data | awk 'NR == 2 { print $2 }'; }
writer_tick() { ns exec writer -- cat /data/tick; }
grow_request() { ns patch pvc data --type=merge -p '{"spec":{"resources":{"requests":{"storage":"128Mi"}}}}'; }
wait_host() {
    local action=$1 attempts=$2
    for ((i=0; i<attempts; i++)); do
        if host "$action" >/dev/null; then return 0; fi
        sleep 1
    done
    die "Timed out waiting for fixture state $action"
}
assert_node_pending() {
    ns get pvc data -o json | jq -e '
        .status.phase == "Bound" and .spec.resources.requests.storage == "128Mi"
        and .status.capacity.storage == "64Mi"
        and (.status.allocatedResourceStatuses.storage == "NodeResizePending"
            or .status.allocatedResourceStatuses.storage == "NodeResizeInProgress")
    ' >/dev/null
}
# shellcheck disable=SC2016
ns exec writer -- awk '$5 == "/data" && / - ext4 / { found=1 } END { exit !found }' /proc/self/mountinfo
before_pod=$(pod_id)
before_container=$(container_id)
before_blocks=$(fs_blocks)
digest=$(checksum)
[[ -n "$before_container" && "$before_blocks" =~ ^[0-9]+$ ]]
if grow_request; then die "Resize was admitted with allowVolumeExpansion=false"; fi
[[ $(ns get pvc data -o jsonpath='{.spec.resources.requests.storage}') == 64Mi ]]
k patch "storageclass/$CLASS" --type=merge -p '{"allowVolumeExpansion":true}'
grow_request
k wait "pv/$pv" --for='jsonpath={.spec.capacity.storage}=128Mi' --timeout=2m
ns wait pvc/data --for='jsonpath={.status.conditions[?(@.type=="FileSystemResizePending")].status}=True' --timeout=2m
assert_node_pending
[[ $(fs_blocks) == "$before_blocks" ]] || die "The filesystem grew before the node recovered"
before_tick=$(writer_tick)
wait_host held 120
if host interrupted; then die "The held RPC timed out before the restart"; fi
echo "Restarting $NODE during the held NodeExpandVolume retry"
agent_stopped=true
"$HOOK" agent stop "$NODE"
wait_host interrupted 20
assert_node_pending
if host grown; then die "The interrupted RPC changed the filesystem"; fi
host release
"$HOOK" agent start "$NODE"
agent_stopped=false
ns wait pvc/data --for='jsonpath={.status.capacity.storage}=128Mi' --timeout=3m
wait_host grown 15
ns get pvc data -o json | jq -e '
    .status.phase == "Bound"
    and .status.allocatedResourceStatuses.storage == null
    and all(.status.conditions[]?; .type != "FileSystemResizePending" and .type != "NodeResizeError" and .type != "Resizing")
' >/dev/null
ns wait pod/writer --for=condition=Ready --timeout=2m
after_blocks=$(fs_blocks)
[[ "$after_blocks" =~ ^[0-9]+$ ]] && ((after_blocks > before_blocks + 32768))
[[ $(checksum) == "$digest" ]]
[[ $(pod_id) == "$before_pod" && $(container_id) == "$before_container" ]]
after_tick=$(writer_tick)
[[ "$after_tick" =~ ^[0-9]+$ && "$before_tick" =~ ^[0-9]+$ ]] && ((after_tick > before_tick))
echo "PV and PVC reached 128Mi. Mounted filesystem grew from $before_blocks to $after_blocks KiB. Writer progressed from $before_tick to $after_tick."
host diagnostics
