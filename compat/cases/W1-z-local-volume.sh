# shellcheck shell=bash
# Run the permanent-loss case last. It removes the source VM and its disk.
if [[ -n "${SPEC12_VOLUME_HOOK:-}" ]]; then
    case_def workflow_local_pvc_reclaim W1 500 "local Retain preserves data and Delete completes after the worker returns"
    case_def workflow_local_pvc_restore W1 420 "restore a local PVC from an off-node backup after permanent worker loss"
fi

local_pvc_setup() {
    [[ -x "${SPEC12_VOLUME_HOOK:-}" ]] || { echo "set an executable SPEC12_VOLUME_HOOK" >&2; return 1; }
    source_node=${SPEC12_SOURCE_WORKER:-lk2}
    target_node=${SPEC12_RESTORE_WORKER:-lk3}
    [[ "$source_node" != "$target_node" ]]
    "$SPEC12_VOLUME_HOOK" check "$source_node"
    "$SPEC12_VOLUME_HOOK" check "$target_node"
    use_ns workload
    provisioner=$(k get sc local-path -o jsonpath='{.provisioner}')
    [[ -n "$provisioner" ]]
}

local_pvc_class() {
    k create -f - <<EOF_MANIFEST
apiVersion: storage.k8s.io/v1
kind: StorageClass
metadata: {name: $1}
provisioner: $provisioner
reclaimPolicy: $2
volumeBindingMode: WaitForFirstConsumer
EOF_MANIFEST
}

local_pvc_claim() {
    k -n "$NS" create -f - <<EOF_MANIFEST
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: $1}
spec:
  storageClassName: $2
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 16Mi}}
EOF_MANIFEST
}

local_pvc_pod() {
    local pod=$1 claim=$2 node=${3:-}
    {
        cat <<EOF_MANIFEST
apiVersion: v1
kind: Pod
metadata: {name: $pod}
spec:
  terminationGracePeriodSeconds: 1
  volumes: [{name: data, persistentVolumeClaim: {claimName: $claim}}]
  containers:
  - name: reader
    image: busybox:1.36.1
    command: [sleep, "3600"]
    volumeMounts: [{name: data, mountPath: /data}]
EOF_MANIFEST
        if [[ -n "$node" ]]; then
            printf '  nodeSelector: {kubernetes.io/hostname: %s}\n' "$node"
        fi
    } | k -n "$NS" create -f -
}

local_pvc_ready() {
    with_timeout 125 kubectl -n "$NS" wait --for=condition=Ready "pod/$1" --timeout=120s
}

local_pvc_write() {
    k -n "$NS" exec "$1" -- sh -ec 'dd if=/dev/urandom of=/data/sentinel bs=1024 count=32; sync'
}

local_pvc_checksum() {
    k -n "$NS" exec "$1" -- sh -ec 'cd /data; sha256sum sentinel'
}

local_pvc_volume() {
    k -n "$NS" get pvc "$1" -o jsonpath='{.spec.volumeName}'
}

local_pvc_node_path() {
    k get pv "$1" -o jsonpath='{.spec.local.path}{.spec.hostPath.path}'
}

local_pvc_cleanup_reclaim() {
    if [[ "${stopped:-}" == true ]]; then
        "$SPEC12_VOLUME_HOOK" start "$source_node"
    fi
    k delete sc "$NS-retain" "$NS-delete" --ignore-not-found --wait=false
    if [[ -n "${retained:-}" ]]; then
        k delete pv "$retained" --ignore-not-found --wait=false
    fi
}

t_workflow_local_pvc_reclaim() (
    local source_node target_node provisioner retained="" stopped=false
    local_pvc_setup
    trap local_pvc_cleanup_reclaim EXIT
    local_pvc_class "$NS-retain" Retain
    local_pvc_class "$NS-delete" Delete

    local_pvc_claim retained "$NS-retain"
    local_pvc_pod retain-reader retained "$source_node"
    local_pvc_ready retain-reader
    local_pvc_write retain-reader
    local checksum path deleted delete_checksum
    checksum=$(local_pvc_checksum retain-reader)
    [[ "$checksum" =~ ^[0-9a-f]{64}[[:space:]] ]]
    retained=$(local_pvc_volume retained)
    path=$(local_pvc_node_path "$retained")
    expect_eq "$(k get pv "$retained" -o jsonpath='{.spec.persistentVolumeReclaimPolicy}')" Retain

    # Deleting an in-use claim must leave the mount and its data available.
    k -n "$NS" delete pvc retained --wait=false
    k -n "$NS" wait --for=jsonpath='{.metadata.deletionTimestamp}' pvc/retained --timeout=45s
    expect_eq "$(local_pvc_checksum retain-reader)" "$checksum"
    k -n "$NS" delete pod retain-reader --timeout=50s
    k get pv "$retained" >/dev/null
    k wait --for=jsonpath='{.status.phase}'=Released "pv/$retained" --timeout=50s
    expect_eq "$("$SPEC12_VOLUME_HOOK" checksum "$source_node" "$retained" "$path")" "$checksum"
    k delete pv "$retained" --timeout=50s
    expect_eq "$("$SPEC12_VOLUME_HOOK" checksum "$source_node" "$retained" "$path")" "$checksum"

    local_pvc_claim deleted "$NS-delete"
    local_pvc_pod delete-reader deleted "$source_node"
    local_pvc_ready delete-reader
    local_pvc_write delete-reader
    deleted=$(local_pvc_volume deleted)
    path=$(local_pvc_node_path "$deleted")
    delete_checksum=$(local_pvc_checksum delete-reader)
    expect_eq "$("$SPEC12_VOLUME_HOOK" checksum "$source_node" "$deleted" "$path")" "$delete_checksum"
    expect_eq "$(k get pv "$deleted" -o jsonpath='{.spec.persistentVolumeReclaimPolicy}')" Delete
    k -n "$NS" delete pod delete-reader --timeout=50s

    stopped=true
    "$SPEC12_VOLUME_HOOK" stop "$source_node"
    k -n "$NS" delete pvc deleted --timeout=50s
    k wait --for=jsonpath='{.status.phase}'=Released "pv/$deleted" --timeout=50s
    if [[ "$provisioner" == litek8s.dev/local-path ]]; then
        k wait --for=jsonpath='{.metadata.deletionTimestamp}' "pv/$deleted" --timeout=50s
    fi
    "$SPEC12_VOLUME_HOOK" start "$source_node"
    stopped=false
    wait_for 90 local_pvc_deleted "$deleted"
    wait_for 90 "$SPEC12_VOLUME_HOOK" absent "$source_node" "$deleted" "$path"
    echo "Retain kept $retained and Delete removed $deleted after the worker returned"
)

local_pvc_deleted() {
    local actual
    actual=$(k get pv "$1" --ignore-not-found -o name) && [[ -z "$actual" ]]
}

local_pvc_cleanup_restore() {
    rm -rf "$backup"
    k delete sc "$NS" --ignore-not-found --wait=false
    if [[ -n "${original_volume:-}" ]]; then
        k delete pv "$original_volume" --ignore-not-found --wait=false
    fi
}

t_workflow_local_pvc_restore() (
    local source_node target_node provisioner original_volume="" backup
    local original_uid replacement_uid replacement_volume checksum
    local_pvc_setup
    umask 077
    backup=$(mktemp -d)
    trap local_pvc_cleanup_restore EXIT
    local_pvc_class "$NS" Retain
    local_pvc_claim data "$NS"
    local_pvc_pod writer data "$source_node"
    local_pvc_ready writer
    local_pvc_write writer
    checksum=$(local_pvc_checksum writer)
    [[ "$checksum" =~ ^[0-9a-f]{64}[[:space:]] ]]
    original_volume=$(local_pvc_volume data)
    original_uid=$(k -n "$NS" get pvc data -o jsonpath='{.metadata.uid}')
    k -n "$NS" exec writer -- tar -C /data -cf - . >"$backup/data.tar"
    tar -tf "$backup/data.tar" | awk '$0 == "./sentinel" {found=1} END {exit !found}'
    k -n "$NS" delete pod writer --timeout=50s

    "$SPEC12_VOLUME_HOOK" lose "$source_node"
    k delete node "$source_node" --timeout=50s
    local_pvc_pod blocked data
    k -n "$NS" wait --for=condition=PodScheduled=false pod/blocked --timeout=45s
    expect_eq "$(k -n "$NS" get pod blocked -o jsonpath='{.spec.nodeName}')" ""
    expect_eq "$(k -n "$NS" get pvc data -o 'jsonpath={.status.phase}/{.spec.volumeName}')" "Bound/$original_volume"
    k -n "$NS" delete pod blocked --timeout=50s

    k -n "$NS" delete pvc data --timeout=50s
    k wait --for=jsonpath='{.status.phase}'=Released "pv/$original_volume" --timeout=50s
    expect_eq "$(k get pv "$original_volume" -o jsonpath='{.spec.claimRef.uid}')" "$original_uid"
    local_pvc_claim data "$NS"
    local_pvc_pod restore data "$target_node"
    local_pvc_ready restore
    replacement_volume=$(local_pvc_volume data)
    replacement_uid=$(k -n "$NS" get pvc data -o jsonpath='{.metadata.uid}')
    [[ -n "$replacement_volume" && "$replacement_volume" != "$original_volume" && "$replacement_uid" != "$original_uid" ]]
    k -n "$NS" exec -i restore -- tar -C /data -xf - <"$backup/data.tar"
    expect_eq "$(local_pvc_checksum restore)" "$checksum"
    k -n "$NS" delete pod restore --timeout=50s

    # Check that a consumer without a node selector is placed on the restored PV.
    local_pvc_pod reader data
    local_pvc_ready reader
    expect_eq "$(k -n "$NS" get pod reader -o jsonpath='{.spec.nodeName}')" "$target_node"
    expect_eq "$(local_pvc_checksum reader)" "$checksum"
    echo "Restored $original_volume from the off-node backup onto $replacement_volume on $target_node"

    k -n "$NS" delete pod reader --timeout=50s
    k -n "$NS" delete pvc data --timeout=50s
    k delete pv "$replacement_volume" --timeout=50s
)
