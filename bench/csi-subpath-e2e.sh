#!/usr/bin/env bash
# Run against a disposable privileged Linux cluster with the pinned CSI driver installed.
set -euo pipefail
usage="usage: $0 KUBECONFIG HOOK [--reference]"
export KUBECONFIG=${1:?$usage}
hook=${2:?$usage}
profile=${3:-}
[[ -x "$hook" && ( -z "$profile" || "$profile" == --reference ) && $# -le 3 ]] || {
    echo "$usage" >&2
    exit 2
}
here=$(cd "$(dirname "$0")" && pwd)
chart="$here/../compat/fixtures/spec12/csi-subpath"
namespace=spec12-csi-subpath
release=csi-subpath
driver=hostpath.csi.k8s.io
class=spec11-csi-delete
image=busybox:1.36.1
k() { kubectl --kubeconfig "$KUBECONFIG" "$@"; }
ns() { k -n "$namespace" "$@"; }
h() { helm --kubeconfig "$KUBECONFIG" -n "$namespace" "$@"; }
die() { echo "$*" >&2; exit 1; }

k version --client -o json | jq -e '.clientVersion.gitVersion == "v1.33.13"' >/dev/null
[[ $(helm version --template '{{.Version}}') == v3.18.6 ]] || die 'Helm v3.18.6 is required'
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
') || die 'Run the pinned CSI fixture setup first'
k get "storageclass/$class" -o json | jq -e --arg driver "$driver" '
    .provisioner == $driver and .reclaimPolicy == "Delete" and .volumeBindingMode == "WaitForFirstConsumer"
' >/dev/null

pv='' attachment='' stopped=false installed=false
cleanup() {
    local status=$?
    if ((status != 0)); then
        ns get pod,pvc -o wide >&2 || true
        ns get events >&2 || true
        k get pv,volumeattachment -o wide >&2 || true
    fi
    if "$stopped"; then "$hook" agent start "$node" || status=1; fi
    if "$installed"; then h uninstall "$release" --ignore-not-found --wait --timeout 3m || status=1; fi
    k delete "namespace/$namespace" --wait=true --timeout=3m || status=1
    if [[ -n "$attachment" ]]; then k wait "volumeattachment/$attachment" --for=delete --timeout=3m || status=1; fi
    if [[ -n "$pv" ]]; then k wait "pv/$pv" --for=delete --timeout=3m || status=1; fi
    exit "$status"
}

wait_for() {
    for _ in {1..90}; do
        if "$@"; then return 0; fi
        sleep 2
    done
    die "Timed out waiting for $*"
}

ready_pod() {
    ns get pod -l "app=$release" -o json | jq -er --arg node "$node" '
        [.items[] | select(.metadata.deletionTimestamp == null and .spec.nodeName == $node
            and any(.status.conditions[]?; .type == "Ready" and .status == "True"))]
        | select(length == 1) | .[0].metadata.name
    '
}

status_field() { ns get "pod/$1" -o "jsonpath={.status.containerStatuses[?(@.name==\"app\")].$2}"; }
pod_uid() { ns get "pod/$1" -o 'jsonpath={.metadata.uid}'; }
mount_count() { [[ $("$hook" mounts count "$node" "$1") == "$2" ]]; }
stop_worker() { stopped=true; "$hook" agent stop "$node"; }
start_worker() { "$hook" agent start "$node"; stopped=false; }

read_proof() {
    # shellcheck disable=SC2016
    ns exec "$1" -c app -- sh -ec '
        test ! -e /literal/hidden
        test ! -e /expression/hidden
        test "$(cat /literal/proof)" = literal
        test "$(cat /expression/proof)" = expression
        test "$(cat /sentinel.txt)" = csi-file
        if (printf bad >/sentinel.txt) 2>/dev/null; then exit 1; fi
        sha256sum /literal/proof /expression/proof /sentinel.txt
    '
}

rejected() {
    ns get "pod/$1" -o json | jq -e '
        .spec.nodeName != null and any(.status.containerStatuses[]?;
            .state.waiting.reason == "CreateContainerConfigError"
            and (.state.waiting.message | test("subpath"; "i")))
    ' >/dev/null
}

reject_mount() {
    local name=$1 field=$2 subpath=$3 value=${4:-}
    ns create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $name}
spec:
  terminationGracePeriodSeconds: 1
  containers:
  - name: app
    image: $image
    command: [sh, -c, 'sleep 3600']
    env:
    - {name: TEST_PATH, value: $(jq -Rn --arg value "$value" '$value')}
    volumeMounts:
    - {name: data, mountPath: /test, $field: $(jq -Rn --arg path "$subpath" '$path')}
  volumes:
  - name: data
    persistentVolumeClaim: {claimName: data}
YAML
    wait_for rejected "$name"
    local uid
    uid=$(pod_uid "$name")
    ns delete "pod/$name" --wait=true --timeout=3m
    wait_for mount_count "$uid" '0 0'
}

k create namespace "$namespace"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ns wait serviceaccount/default --for=create --timeout=30s
installed=true
h install "$release" "$chart" --wait --timeout 3m
pod=$(ready_pod)
uid=$(pod_uid "$pod")
pv=$(ns get pvc/data -o 'jsonpath={.spec.volumeName}')
k get "pv/$pv" -o json | jq -e --arg driver "$driver" '.spec.csi.driver == $driver' >/dev/null
attachment=$(k get volumeattachment -o json | jq -er --arg pv "$pv" --arg node "$node" '
    [.items[] | select(.spec.source.persistentVolumeName == $pv and .spec.nodeName == $node and .status.attached)]
    | select(length == 1) | .[0].metadata.name
')
wait_for mount_count "$uid" '3 1'
ns exec "$pod" -c app -- sh -ec 'echo literal >/literal/proof; echo expression >/expression/proof; sync'
checksum=$(read_proof "$pod")

echo 'Checking adoption and container restart after the worker restarts'
container=$(status_field "$pod" containerID)
stop_worker
start_worker
wait_for ns exec "$pod" -c app -- true
[[ $(status_field "$pod" containerID) == "$container" ]]
restarted() {
    local new
    new=$(status_field "$pod" containerID) && [[ -n "$new" && "$new" != "$container" ]] && read_proof "$pod" >/dev/null
}
ns exec "$pod" -c app -- touch /restart
wait_for restarted
[[ $(read_proof "$pod") == "$checksum" ]]
wait_for mount_count "$uid" '3 1'

echo 'Checking out-of-volume paths'
reject_mount external-link subPath outside
reject_mount external-parent subPath outside/spec12-subpath-unused
# shellcheck disable=SC2016
reject_mount absolute-expr subPathExpr '$(TEST_PATH)' /var/lib/litek8s-spec11-csi-data
# shellcheck disable=SC2016
reject_mount traversal-expr subPathExpr '$(TEST_PATH)' ../outside

echo 'Deleting the mounted Pod while its worker is stopped'
stop_worker
ns delete "pod/$pod" --wait=false
mount_count "$uid" '3 1'
start_worker
k -n "$namespace" wait "pod/$pod" --for=delete --timeout=3m
wait_for mount_count "$uid" '0 0'
replacement_ready() { replacement=$(ready_pod) && [[ "$replacement" != "$pod" ]]; }
wait_for replacement_ready
replacement_uid=$(pod_uid "$replacement")
[[ $(read_proof "$replacement") == "$checksum" ]]
wait_for mount_count "$replacement_uid" '3 1'

h uninstall "$release" --wait --timeout 3m
installed=false
wait_for mount_count "$replacement_uid" '0 0'
k wait "volumeattachment/$attachment" --for=delete --timeout=3m
k wait "pv/$pv" --for=delete --timeout=3m
echo 'CSI subPath and subPathExpr, confinement, restart, and teardown passed'
