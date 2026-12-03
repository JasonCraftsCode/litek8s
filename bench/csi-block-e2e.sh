#!/usr/bin/env bash
# Run after csi-integration-e2e.sh --setup-only or --reference-setup-only.
# Dollar expansions in single-quoted scripts run in the target container.
# shellcheck disable=SC2016
set -euo pipefail
usage="usage: $0 KUBECONFIG HOOK [--reference]"
export KUBECONFIG=${1:?$usage}
HOOK=${2:?$usage}
profile=${3:-}
[[ -x "$HOOK" && ( -z "$profile" || "$profile" == --reference ) && $# -le 3 ]] ||
    { echo "$usage" >&2; exit 2; }

NS=spec12-csi-block
DRIVER=hostpath.csi.k8s.io
CLASS=spec11-csi-delete
DEVICE=/dev/spec12-disk
k() { kubectl --kubeconfig "$KUBECONFIG" "$@"; }
ns() { k -n "$NS" "$@"; }
driver_exec() { k -n spec11-csi exec driver -c hostpath -- "$@"; }
die() { echo "$*" >&2; exit 1; }

if [[ "$profile" == --reference ]]; then
    k get --raw /version | jq -e '.gitVersion == "v1.33.13"' >/dev/null
else
    k get --raw /litek8s/v1/integrations | jq -e '.enableCsi' >/dev/null
fi
node=$(k -n spec11-csi get pod driver -o json | jq -er '
    select(any(.spec.containers[]; .name == "hostpath"
        and .image == "registry.k8s.io/sig-storage/hostpathplugin:v1.15.0"
        and (.args | index("--check-volume-lifecycle=true"))))
    | select(any(.status.conditions[]; .type == "Ready" and .status == "True"))
    | .spec.nodeName | select(length > 0)
') || die "Install the pinned CSI fixture with lifecycle checks first"
k get "storageclass/$CLASS" -o json | jq -e --arg driver "$DRIVER" '
    .provisioner == $driver and .reclaimPolicy == "Delete" and .volumeBindingMode == "WaitForFirstConsumer"
' >/dev/null
selector=$(k get "node/$node" -o json | jq -ce '{ "kubernetes.io/hostname": .metadata.labels["kubernetes.io/hostname"] }
    | select(.["kubernetes.io/hostname"] | type == "string" and length > 0)')
driver_exec test -c /dev/loop-control || die "The CSI worker needs Linux loop devices"

agent_stopped=false
cleanup() {
    local status=$?
    if ((status != 0)); then
        ns get pod,pvc -o wide >&2 || true
        k get pv,volumeattachment -o wide >&2 || true
        ns get events >&2 || true
    fi
    if "$agent_stopped"; then "$HOOK" agent start "$node" || status=1; fi
    ns delete pod --all --wait=true --timeout=3m || status=1
    ns delete pvc --all --wait=true --timeout=3m || status=1
    k delete namespace "$NS" --wait=true --timeout=2m || status=1
    if ((status == 0)); then
        echo "CSI block I/O, device isolation, restart, detach, and cleanup passed"
    fi
    exit "$status"
}
k create namespace "$NS"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ns wait serviceaccount/default --for=create --timeout=30s

consumer() {
    local pod=$1 claim=$2 readonly=$3
    ns create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $pod}
spec:
  nodeSelector: $selector
  terminationGracePeriodSeconds: 1
  initContainers:
  - name: check-device
    image: busybox:1.36.1
    command: [sh, -ec, 'test -b $DEVICE']
    volumeDevices: [{name: disk, devicePath: $DEVICE}]
  containers:
  - name: app
    image: busybox:1.36.1
    command: [sh, -ec, 'test -b $DEVICE; trap "exit 1" USR1; sleep 86400 & wait']
    volumeDevices: [{name: disk, devicePath: $DEVICE}]
  - name: unmapped
    image: busybox:1.36.1
    command: [sh, -ec, 'test ! -e $DEVICE; exec sleep 86400']
  volumes:
  - name: disk
    persistentVolumeClaim: {claimName: $claim, readOnly: $readonly}
YAML
    ns wait "pod/$pod" --for=condition=Ready --timeout=3m
    [[ $(ns get "pod/$pod" -o jsonpath='{.spec.nodeName}') == "$node" ]]
}

attachment_for() {
    k get volumeattachments -o json | jq -er --arg pv "$1" --arg node "$node" --arg driver "$DRIVER" '
        [.items[] | select(.spec.source.persistentVolumeName == $pv and .spec.nodeName == $node
            and .spec.attacher == $driver and .status.attached == true)]
        | select(length == 1) | .[0].metadata.name'
}

checksum() {
    ns exec "$1" -c app -- sh -ec 'set -o pipefail; test -b "$1"; dd if="$1" bs=4096 count=1 | sha256sum' sh "$DEVICE"
}

wait_published_cleanup() {
    local uid=$1
    for _ in {1..90}; do
        if driver_exec sh -ec '
            test ! -e "$1" && test ! -L "$1" || exit 1
            loops=$(losetup --list --noheadings --output BACK-FILE)
            ! printf "%s\n" "$loops" | grep -F -e "$1" -e "$2"
        ' sh "$publish_dir/$uid" "$block_dir/$pv/dev/$uid"; then
            return 0
        fi
        sleep 1
    done
    die "CSI publish path still exists for $uid"
}

ns create -f - <<YAML
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: disk}
spec:
  storageClassName: $CLASS
  accessModes: [ReadWriteOnce]
  volumeMode: Block
  resources: {requests: {storage: 64Mi}}
YAML

echo "Checking block I/O and container-scoped device mapping"
consumer writer disk false
pv=$(ns get pvc disk -o jsonpath='{.spec.volumeName}')
handle=$(k get "pv/$pv" -o json | jq -er --arg driver "$DRIVER" '
    select(.spec.volumeMode == "Block" and .spec.csi.driver == $driver)
    | .spec.csi.volumeHandle | select(test("^[a-zA-Z0-9-]+$"))')
block_dir=/var/lib/kubelet/plugins/kubernetes.io/csi/volumeDevices
publish_dir="$block_dir/publish/$pv"
writer_uid=$(ns get pod writer -o jsonpath='{.metadata.uid}')
driver_exec test -b "$publish_dir/$writer_uid"
driver_exec sh -ec 'test -n "$(losetup -j "/csi-data-dir/$1")"' sh "$handle"
attachment=$(attachment_for "$pv")
attachment_uid=$(k get "volumeattachment/$attachment" -o jsonpath='{.metadata.uid}')
initial=$(checksum writer)
ns exec writer -c app -- dd if=/dev/urandom "of=$DEVICE" bs=4096 count=1 conv=fsync
proof=$(checksum writer)
[[ "$proof" != "$initial" ]]
ns exec writer -c unmapped -- test ! -e "$DEVICE"

echo "Restarting the agent and the consuming container"
agent_stopped=true
"$HOOK" agent stop "$node"
"$HOOK" agent start "$node"
agent_stopped=false
k wait "node/$node" --for=condition=Ready --timeout=3m
# The node can stay Ready while the restarted kubelet reloads its Pod cache.
deadline=$((SECONDS + 45))
until ns --request-timeout=5s exec writer -c app -- true; do
    ((SECONDS < deadline)) || die "Block consumer exec did not recover after the node agent restarted"
    sleep 1
done
[[ $(checksum writer) == "$proof" ]]
app_id() { ns get pod writer -o jsonpath='{.status.containerStatuses[?(@.name=="app")].containerID}'; }
before=$(app_id)
# The container can exit before the exec stream returns its status.
ns exec writer -c app -- kill -USR1 1 || true
for _ in {1..90}; do
    after=$(app_id)
    [[ -n "$after" && "$after" != "$before" ]] && break
    sleep 1
done
[[ -n "$after" && "$after" != "$before" ]] || die "Block consumer did not restart"
ns wait pod/writer --for=condition=Ready --timeout=3m
[[ $(checksum writer) == "$proof" ]]

echo "Checking read-only publication and shared staging"
consumer shared disk true
shared_uid=$(ns get pod shared -o jsonpath='{.metadata.uid}')
driver_exec test -b "$publish_dir/$shared_uid"
[[ $(checksum shared) == "$proof" ]]
ns exec shared -c app -- sh -ec 'test -b "$1"; ! dd if=/dev/zero of="$1" bs=4096 count=1' sh "$DEVICE" ||
    die "Read-only block device write check failed"
ns delete pod writer --wait=true --timeout=3m
wait_published_cleanup "$writer_uid"
[[ $(attachment_for "$pv") == "$attachment" ]]
[[ $(checksum shared) == "$proof" ]]
ns delete pod shared --wait=true --timeout=3m
wait_published_cleanup "$shared_uid"
k wait "volumeattachment/$attachment" --for=delete --timeout=3m

echo "Checking reattachment, retained bytes, and loop device cleanup"
consumer reader disk true
reader_uid=$(ns get pod reader -o jsonpath='{.metadata.uid}')
reader_attachment=$(attachment_for "$pv")
[[ $(k get "volumeattachment/$reader_attachment" -o jsonpath='{.metadata.uid}') != "$attachment_uid" ]]
[[ $(checksum reader) == "$proof" ]]
ns delete pod reader --wait=true --timeout=3m
wait_published_cleanup "$reader_uid"
k wait "volumeattachment/$reader_attachment" --for=delete --timeout=3m
ns delete pvc disk --wait=true --timeout=3m
k wait "pv/$pv" --for=delete --timeout=3m
driver_exec sh -ec '
    backing="/csi-data-dir/$1"
    test ! -e "$backing"
    loops=$(losetup --list --noheadings --output BACK-FILE)
    ! printf "%s\n" "$loops" | grep -Fq "$backing"
' sh "$handle"
