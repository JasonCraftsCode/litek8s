#!/usr/bin/env bash
# Runs against the pinned CSI hostpath fixture on a disposable Linux cluster.
set -euo pipefail
usage="usage: $0 KUBECONFIG [--reference]"
KCFG=${1:?$usage}
profile=${2:-}
NS=spec12-csi-snapshots
DRIVER=hostpath.csi.k8s.io
SC=spec11-csi-delete
GROUP=snapshot.storage.k8s.io
UPSTREAM=https://raw.githubusercontent.com/kubernetes-csi/external-snapshotter/v8.2.0

k() { kubectl --kubeconfig "$KCFG" "$@"; }
ns() { k -n "$NS" "$@"; }
driver() { k -n spec11-csi exec pod/driver -c hostpath -- "$@"; }
die() { echo "$*" >&2; exit 1; }
[[ $# -le 2 && ( -z "$profile" || "$profile" == --reference ) ]] || die "$usage"
kubectl version --client -o json | jq -e '.clientVersion.gitVersion == "v1.33.13"' >/dev/null
if [[ "$profile" == --reference ]]; then
    k get --raw /version | jq -e '.gitVersion == "v1.33.13"' >/dev/null
else
    k get --raw /litek8s/v1/integrations | jq -e '.enableCsi' >/dev/null
fi
k -n spec11-csi get pod/driver -o json | jq -e '
    any(.spec.containers[]; .name == "hostpath"
        and .image == "registry.k8s.io/sig-storage/hostpathplugin:v1.15.0"
        and (.args | index("--check-volume-lifecycle=true"))) and
    any(.spec.containers[]; .name == "snapshotter"
        and .image == "registry.k8s.io/sig-storage/csi-snapshotter:v8.2.0")
' >/dev/null || die "Install csi-integration-e2e.sh with --snapshots first"
k -n spec11-csi wait pod/driver --for=condition=Ready --timeout=3m
k get "storageclass/$SC" -o json | jq -e --arg driver "$DRIVER" '
    .provisioner == $driver and .reclaimPolicy == "Delete" and .volumeBindingMode == "WaitForFirstConsumer"
' >/dev/null

k create namespace "$NS"
diagnose_failure() {
    local status=$?
    if ((status != 0)); then
        echo "CSI snapshot gate failed. Fixture objects remain for diagnosis." >&2
        ns get pods,pvc,volumesnapshots -o wide >&2 || true
        k get volumesnapshotcontents,pv,volumeattachments -o wide >&2 || true
        ns get events >&2 || true
        ns logs deploy/snapshot-controller --tail=80 >&2 || true
        k -n spec11-csi logs pod/driver -c snapshotter --tail=80 >&2 || true
    fi
}
trap diagnose_failure EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ns create serviceaccount snapshot-controller
curl -fsSL "$UPSTREAM/deploy/kubernetes/snapshot-controller/rbac-snapshot-controller.yaml" |
    k create --dry-run=client -f - -o json |
    jq -s --arg name "$NS" '.[] | select(.kind == "ClusterRole") | .metadata.name = $name' |
    k create -f -
k create clusterrolebinding "$NS" --clusterrole="$NS" --serviceaccount="$NS:snapshot-controller"
ns create -f - <<YAML
apiVersion: apps/v1
kind: Deployment
metadata: {name: snapshot-controller}
spec:
  replicas: 1
  selector: {matchLabels: {app: snapshot-controller}}
  template:
    metadata: {labels: {app: snapshot-controller}}
    spec:
      serviceAccountName: snapshot-controller
      containers:
      - name: snapshot-controller
        image: registry.k8s.io/sig-storage/snapshot-controller:v8.2.0
YAML
ns rollout status deployment/snapshot-controller --timeout=3m
ns wait serviceaccount/default --for=create --timeout=30s

claim() {
    local name=$1 snapshot=${2:-} source_ref=
    if [[ -n "$snapshot" ]]; then
        source_ref="dataSourceRef: {apiGroup: $GROUP, kind: VolumeSnapshot, name: $snapshot}"
    fi
    ns create -f - <<YAML
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: $name}
spec:
  storageClassName: $SC
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 64Mi}}
  $source_ref
YAML
    if [[ -n "$snapshot" ]]; then
        ns get "pvc/$name" -o json | jq -e --arg group "$GROUP" --arg name "$snapshot" '
            .spec.dataSource == {apiGroup: $group, kind: "VolumeSnapshot", name: $name}
            and .spec.dataSourceRef == .spec.dataSource
        ' >/dev/null
    fi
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
    persistentVolumeClaim: {claimName: $1}
YAML
    ns wait "pod/$1" --for=condition=Ready --timeout=3m
}
pv_for() {
    ns get "pvc/$1" -o json | jq -er 'select(.status.phase == "Bound") | .spec.volumeName'
}
handle_for() {
    k get "pv/$1" -o json | jq -er --arg driver "$DRIVER" '
        select(.spec.csi.driver == $driver and .spec.persistentVolumeReclaimPolicy == "Delete")
        | .spec.csi.volumeHandle
    '
}
delete_claim() {
    local name=$1 pv=$2 handle=$3
    ns delete "pvc/$name" --timeout=3m
    k wait "pv/$pv" --for=delete --timeout=3m
    k get volumeattachments -o json |
        jq -e --arg pv "$pv" 'all(.items[]; .spec.source.persistentVolumeName != $pv)' >/dev/null
    driver test ! -e "/csi-data-dir/$handle"
}

claim source
consumer source
source_pv=$(pv_for source)
source_handle=$(handle_for "$source_pv")
checksum=$(ns exec source -- sh -ec 'dd if=/dev/urandom of=/data/proof bs=1024 count=8; sync; sha256sum /data/proof')
ns delete pod/source --timeout=3m

# Set up a pending consumer before the snapshots are created so the
# controller's PVC informer has it when deletion protection is exercised.
claim pending delete
for policy in Delete Retain; do
    name=$(tr '[:upper:]' '[:lower:]' <<<"$policy")
    k create -f - <<YAML
apiVersion: $GROUP/v1
kind: VolumeSnapshotClass
metadata: {name: $NS-$name}
driver: $DRIVER
deletionPolicy: $policy
YAML
    ns create -f - <<YAML
apiVersion: $GROUP/v1
kind: VolumeSnapshot
metadata: {name: $name}
spec:
  volumeSnapshotClassName: $NS-$name
  source: {persistentVolumeClaimName: source}
YAML
    ns wait "volumesnapshot/$name" --for='jsonpath={.status.readyToUse}=true' --timeout=3m
done
content_for() {
    ns get "volumesnapshot/$1" -o json | jq -er '
        select(.status.readyToUse and .status.restoreSize == "64Mi") | .status.boundVolumeSnapshotContentName
    '
}
snapshot_handle_for() {
    k get "volumesnapshotcontent/$1" -o json |
        jq -er --arg ns "$NS" --arg name "$2" --arg driver "$DRIVER" --arg volume "$source_handle" '
            select(.spec.driver == $driver and .spec.source.volumeHandle == $volume
                and .spec.volumeSnapshotRef.namespace == $ns and .spec.volumeSnapshotRef.name == $name
                and .status.readyToUse)
            | .status.snapshotHandle | select(test("^[0-9a-f-]+$"))
        '
}
delete_content=$(content_for delete)
retain_content=$(content_for retain)
delete_handle=$(snapshot_handle_for "$delete_content" delete)
retain_handle=$(snapshot_handle_for "$retain_content" retain)
[[ "$delete_handle" != "$retain_handle" ]]
driver test -f "/csi-data-dir/$delete_handle.snap"
driver test -f "/csi-data-dir/$retain_handle.snap"
delete_claim source "$source_pv" "$source_handle"

claim restored delete
consumer restored
restored_pv=$(pv_for restored)
restored_handle=$(handle_for "$restored_pv")
[[ "$restored_pv" != "$source_pv" && "$restored_handle" != "$source_handle" ]]
[[ $(ns exec restored -- sha256sum /data/proof) == "$checksum" ]]

ns get pvc/pending -o json | jq -e '.status.phase == "Pending" and (.spec.volumeName // "") == ""' >/dev/null
delete_uid=$(ns get volumesnapshot/delete -o jsonpath='{.metadata.uid}')
ns delete volumesnapshot/delete --wait=false
protected=false
for _ in {1..60}; do
    if ns get events -o json | jq -e --arg uid "$delete_uid" '
        any(.items[]; .involvedObject.uid == $uid and .reason == "SnapshotDeletePending")
    ' >/dev/null; then
        protected=true
        break
    fi
    sleep 1
done
"$protected" || die "Snapshot controller did not report restore protection"
ns scale deployment/snapshot-controller --replicas=0
ns rollout status deployment/snapshot-controller --timeout=2m
ns wait pod -l app=snapshot-controller --for=delete --timeout=2m
ns delete pvc/pending --timeout=2m
ns get volumesnapshot/delete -o json | jq -e '.metadata.deletionTimestamp != null' >/dev/null
k get "volumesnapshotcontent/$delete_content" -o json | jq -e '.metadata.deletionTimestamp == null' >/dev/null
driver test -f "/csi-data-dir/$delete_handle.snap"
ns scale deployment/snapshot-controller --replicas=1
ns rollout status deployment/snapshot-controller --timeout=3m
ns wait volumesnapshot/delete --for=delete --timeout=3m
k wait "volumesnapshotcontent/$delete_content" --for=delete --timeout=3m
driver test ! -e "/csi-data-dir/$delete_handle.snap"
[[ $(ns exec restored -- sha256sum /data/proof) == "$checksum" ]]

ns delete volumesnapshot/retain --timeout=3m
k get "volumesnapshotcontent/$retain_content" -o json | jq -e --arg handle "$retain_handle" '
    .spec.deletionPolicy == "Retain" and .metadata.deletionTimestamp == null and .status.snapshotHandle == $handle
' >/dev/null
driver test -f "/csi-data-dir/$retain_handle.snap"
k patch "volumesnapshotcontent/$retain_content" --type=merge -p '{"spec":{"deletionPolicy":"Delete"}}'
k delete "volumesnapshotcontent/$retain_content" --timeout=3m
driver test ! -e "/csi-data-dir/$retain_handle.snap"

ns delete pod/restored --timeout=3m
delete_claim restored "$restored_pv" "$restored_handle"
k delete volumesnapshotclass "$NS-delete" "$NS-retain"
k delete namespace "$NS" --timeout=3m
k delete clusterrolebinding "$NS"
k delete clusterrole "$NS"
echo "CSI snapshot restore checksum, protection, controller restart, Retain and Delete passed"
