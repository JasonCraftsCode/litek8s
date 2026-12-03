#!/usr/bin/env bash
# Reuses the driver and classes installed by csi-integration-e2e.sh.
set -euo pipefail
usage="usage: $0 KUBECONFIG HOOK [--reference]"
KCFG=${1:?$usage}
HOOK=${2:?$usage}
profile=${3:-}
[[ -x "$HOOK" && ( -z "$profile" || "$profile" == --reference ) && $# -le 3 ]] || {
    echo "$usage" >&2
    exit 2
}
export KUBECONFIG="$KCFG"

NS=spec12-csi-handoff
DRIVER=hostpath.csi.k8s.io
LOCAL=local-path
CSI=spec11-csi-delete
DEFAULT=storageclass.kubernetes.io/is-default-class
BETA_DEFAULT=storageclass.beta.kubernetes.io/is-default-class
k() { kubectl --kubeconfig "$KCFG" "$@"; }
ns() { k -n "$NS" "$@"; }
die() { echo "$*" >&2; exit 1; }

local_owner=litek8s.dev/local-path
if [[ "$profile" == --reference ]]; then
    k get --raw /version | jq -e '.gitVersion == "v1.33.13"' >/dev/null
    k -n local-path-storage get deployment local-path-provisioner -o json |
        jq -e '.spec.replicas == 1 and .status.readyReplicas == 1' >/dev/null
    local_owner=rancher.io/local-path
else
    k get --raw /litek8s/v1/integrations |
        jq -e '.enableCsi and .localProvisioner == "enabled"' >/dev/null
fi
node=$(k -n spec11-csi get pod driver -o json | jq -er '
    select(any(.spec.containers[]; .name == "hostpath"
        and .image == "registry.k8s.io/sig-storage/hostpathplugin:v1.15.0"
        and (.args | index("--check-volume-lifecycle=true"))))
    | select(any(.status.conditions[]; .type == "Ready" and .status == "True"))
    | .spec.nodeName | select(length > 0)
') || die "A ready pinned hostpath driver with lifecycle checks is required"
k get "csinode/$node" -o json |
    jq -e --arg driver "$DRIVER" 'any(.spec.drivers[]; .name == $driver)' >/dev/null
k get "storageclass/$CSI" -o json |
    jq -e --arg driver "$DRIVER" '
        .provisioner == $driver and .reclaimPolicy == "Delete" and .volumeBindingMode == "WaitForFirstConsumer"
    ' >/dev/null
classes=$(k get storageclass -o json)
jq -e --arg key "$DEFAULT" --arg beta "$BETA_DEFAULT" --arg name "$LOCAL" --arg owner "$local_owner" '
    [.items[] | select(.metadata.annotations[$key] == "true" or .metadata.annotations[$beta] == "true")]
    | length == 1 and .[0].metadata.name == $name and .[0].provisioner == $owner and .[0].reclaimPolicy == "Delete"
' <<<"$classes" >/dev/null

saved_default() {
    jq -c --arg name "$1" --arg key "$DEFAULT" --arg beta "$BETA_DEFAULT" '
        .items[] | select(.metadata.name == $name)
        | {metadata: {annotations: {($key): .metadata.annotations[$key], ($beta): .metadata.annotations[$beta]}}}
    ' <<<"$classes"
}
old_local=$(saved_default "$LOCAL")
old_csi=$(saved_default "$CSI")

set_local() {
    if [[ "$profile" == --reference ]]; then
        local replicas=0
        if [[ "$1" == enabled ]]; then replicas=1; fi
        k -n local-path-storage scale deployment/local-path-provisioner --replicas="$replicas" || return
        k -n local-path-storage rollout status deployment/local-path-provisioner --timeout=2m || return
        if [[ "$replicas" == 0 ]]; then
            k -n local-path-storage wait pod -l app=local-path-provisioner --for=delete --timeout=2m
        fi
    else
        "$HOOK" local "$1" &&
            k get --raw /litek8s/v1/integrations |
            jq -e --arg state "$1" '.enableCsi and .localProvisioner == $state' >/dev/null
    fi
}

agent_stopped=false
local_disabled=false
default_changed=false
cleanup() {
    local status=$?
    if ((status != 0)); then
        echo "CSI StorageClass handoff failed. Fixture state follows." >&2
        ns get pod,pvc -o wide >&2 || true
        k get pv,volumeattachment -o wide >&2 || true
        ns get events >&2 || true
    fi
    if "$agent_stopped"; then "$HOOK" agent start "$node" || status=1; fi
    if "$default_changed"; then
        k patch "storageclass/$LOCAL" --type=merge -p "$old_local" || status=1
        k patch "storageclass/$CSI" --type=merge -p "$old_csi" || status=1
    fi
    ns delete pod --all --wait=true --timeout=3m || status=1
    ns delete pvc --all --wait=true --timeout=2m || status=1
    if "$local_disabled"; then set_local enabled || status=1; fi
    for pv in "${local_pv:-}" "${before_pv:-}" "${after_pv:-}"; do
        if [[ -n "$pv" ]]; then k wait "pv/$pv" --for=delete --timeout=2m || status=1; fi
    done
    k delete namespace "$NS" --wait=true --timeout=2m || status=1
    if ((status == 0)); then
        echo "CSI StorageClass ownership, local data, and detach and reattach across agent restart passed"
    fi
    exit "$status"
}

k create namespace "$NS"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ns wait serviceaccount/default --for=create --timeout=30s

claim() {
    local class_field=
    if [[ $# == 2 ]]; then class_field="storageClassName: $(jq -Rn --arg class "$2" '$class')"; fi
    ns create -f - <<YAML
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: $1}
spec:
  $class_field
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 64Mi}}
YAML
}

consumer() {
    ns create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $1}
spec:
  terminationGracePeriodSeconds: 3
  containers:
  - name: data
    image: busybox:1.36.1
    command: [sh, -c, 'sleep 3600']
    volumeMounts: [{name: data, mountPath: /data}]
  volumes:
  - name: data
    persistentVolumeClaim: {claimName: $2}
YAML
}

ready() { ns wait "pod/$1" --for=condition=Ready --timeout=3m; }
bound() { ns wait "pvc/$1" --for='jsonpath={.status.phase}=Bound' --timeout=3m; }
pv_for() { ns get "pvc/$1" -o json | jq -er '.spec.volumeName | select(length > 0)'; }
class_is() {
    ns get "pvc/$1" -o json | jq -e --arg class "$2" '.spec.storageClassName == $class' >/dev/null
}
csi_volume_is_owned() {
    k get "pv/$1" -o json | jq -e --arg driver "$DRIVER" --arg class "$CSI" '
        .spec.storageClassName == $class and .spec.csi.driver == $driver
        and ((.spec.csi.volumeHandle // "") | length > 0)
        and .metadata.annotations["pv.kubernetes.io/provisioned-by"] == $driver
        and (.metadata.finalizers | index("external-provisioner.volume.kubernetes.io/finalizer"))
    ' >/dev/null
}
attachment_for() {
    k get volumeattachment -o json | jq -er --arg pv "$1" --arg driver "$DRIVER" --arg node "$node" '
        [.items[] | select(.spec.source.persistentVolumeName == $pv)]
        | select(length == 1) | .[0]
        | select(.spec.attacher == $driver and .spec.nodeName == $node)
        | select(.status.attached == true and .metadata.deletionTimestamp == null)
        | .metadata.name
    '
}
write_proof() {
    # shellcheck disable=SC2016
    ns exec "$1" -- sh -ec 'printf "%s\n" "$1" >/data/proof; sync; sha256sum /data/proof' sh "$2"
}
read_proof() { ns exec "$1" -- sha256sum /data/proof; }
delete_pod() { ns delete "pod/$1" --wait=true --timeout=3m; }

echo "Checking both provisioners with the original local default"
claim local
class_is local "$LOCAL"
consumer local-writer local
bound local
local_pv=$(pv_for local)
ready local-writer
k get "pv/$local_pv" -o json | jq -e --arg owner "$local_owner" --arg class "$LOCAL" '
    .spec.storageClassName == $class and .spec.csi == null
    and (.spec.local != null or .spec.hostPath != null)
    and .metadata.annotations["pv.kubernetes.io/provisioned-by"] == $owner
' >/dev/null
local_checksum=$(write_proof local-writer local-before-cutover)
delete_pod local-writer

claim external-before "$CSI"
class_is external-before "$CSI"
[[ $(ns get pvc external-before -o jsonpath='{.status.phase}') == Pending ]]
consumer external-before external-before
bound external-before
before_pv=$(pv_for external-before)
csi_volume_is_owned "$before_pv"
ready external-before
before_attachment=$(attachment_for "$before_pv")
delete_pod external-before
k wait "volumeattachment/$before_attachment" --for=delete --timeout=3m
ns delete pvc external-before --wait=true --timeout=2m
k wait "pv/$before_pv" --for=delete --timeout=2m

echo "Switching the default to CSI and disabling new local provisioning"
default_changed=true
k annotate "storageclass/$CSI" "$DEFAULT=true" --overwrite
k annotate "storageclass/$LOCAL" "$DEFAULT=false" "$BETA_DEFAULT=false" --overwrite
local_disabled=true
set_local disabled

class_is local "$LOCAL"
[[ $(pv_for local) == "$local_pv" ]] || die "The existing local claim changed PVs"
consumer local-reader local
ready local-reader
[[ $(read_proof local-reader) == "$local_checksum" ]] || die "The existing local checksum changed"
delete_pod local-reader

claim local-disabled "$LOCAL"
consumer local-disabled local-disabled
claim no-class ""
consumer no-class no-class
claim external-after
class_is external-after "$CSI"
consumer writer external-after
bound external-after
after_pv=$(pv_for external-after)
csi_volume_is_owned "$after_pv"
ready writer
attachment=$(attachment_for "$after_pv")
attachment_uid=$(k get "volumeattachment/$attachment" -o jsonpath='{.metadata.uid}')
checksum=$(write_proof writer csi-after-cutover)

for rejected in local-disabled no-class; do
    ns get "pvc/$rejected" -o json |
        jq -e '.status.phase == "Pending" and (.spec.volumeName // "") == ""' >/dev/null
    ns get "pod/$rejected" -o json | jq -e '(.spec.nodeName // "") == ""' >/dev/null
    k get pv -o json | jq -e --arg ns "$NS" --arg claim "$rejected" '
        all(.items[]; .spec.claimRef.namespace != $ns or .spec.claimRef.name != $claim)
    ' >/dev/null
done
class_is local-disabled "$LOCAL"
class_is no-class ""

echo "Stopping the agent during deletion and checking the attachment stays fenced"
agent_stopped=true
"$HOOK" agent stop "$node"
ns delete pod writer --wait=false
ns wait pod/writer --for='jsonpath={.metadata.deletionTimestamp}' --timeout=30s
# Give the controller and sidecar a chance to act while the node is offline.
sleep 5
[[ $(attachment_for "$after_pv") == "$attachment" ]] || die "The volume detached before the agent returned"
[[ $(k get "volumeattachment/$attachment" -o jsonpath='{.metadata.uid}') == "$attachment_uid" ]]
"$HOOK" agent start "$node"
agent_stopped=false
ns wait pod/writer --for=delete --timeout=3m
k wait "volumeattachment/$attachment" --for=delete --timeout=3m

echo "Checking reattach, the original CSI checksum and Delete reclaim"
consumer reader external-after
ready reader
new_attachment=$(attachment_for "$after_pv")
[[ $(k get "volumeattachment/$new_attachment" -o jsonpath='{.metadata.uid}') != "$attachment_uid" ]]
[[ $(read_proof reader) == "$checksum" ]] || die "The CSI checksum changed after reattach"
delete_pod reader
k wait "volumeattachment/$new_attachment" --for=delete --timeout=3m
ns delete pvc external-after --wait=true --timeout=2m
k wait "pv/$after_pv" --for=delete --timeout=2m
