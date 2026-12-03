#!/usr/bin/env bash
# Exercise the same inline CSI workload on disposable litek8s and kubeadm VMs.
set -euo pipefail
KUBECONFIG=${1:?usage: csi-inline-e2e.sh KUBECONFIG [--reference]}
: "${BENCH_WORK:?Set BENCH_WORK to the running Spec 12 fixture directory}"
export KUBECONFIG BENCH_WORK
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
hook="$here/spec12-csi-hook.sh"
node=${CSI_DRIVER_NODE:-lk2}
namespace=spec12-csi-inline
driver=inline.spec12.csi.k8s.io
prefix='inline~'
profile=bundled

k() { kubectl --kubeconfig "$KUBECONFIG" "$@"; }
ns() { k -n "$namespace" "$@"; }
die() { echo "$*" >&2; exit 1; }
case "${2:-}" in
    "") k get --raw /litek8s/v1/integrations | jq -e '.enableCsi' >/dev/null ;;
    --reference)
        k get --raw /version | jq -e '.gitVersion == "v1.33.13"' >/dev/null
        prefix=''
        profile=reference
        ;;
    *) die "Unknown fixture mode: $2" ;;
esac
[[ "$node" == lk2 || "$node" == lk3 ]] || die "Select a disposable worker (lk2 or lk3)"
if ! spec12_owns "$BENCH_WORK" "$profile" || ! spec12_check_uid "$BENCH_WORK" "$KUBECONFIG"; then
    die "Use the matching disposable Spec 12 fixture and kubeconfig"
fi

stopped=false
registered=false
cleanup() {
    local status=$?
    if "$stopped"; then "$hook" agent start "$node" || status=1; fi
    if ((status != 0)); then
        ns get pods -o wide >&2 || true
        ns get events >&2 || true
        ns logs pod/driver -c hostpath >&2 || true
    fi
    # Keep the node driver running until the workloads are gone.
    if ns delete pods -l fixture=inline-csi --timeout=3m; then
        if "$registered"; then k delete "csidriver/$driver" --ignore-not-found --timeout=30s || status=1; fi
        k delete "namespace/$namespace" --timeout=3m || status=1
    else
        status=1
    fi
    exit "$status"
}

csidriver() {
    k create -f - <<YAML
apiVersion: storage.k8s.io/v1
kind: CSIDriver
metadata: {name: $driver}
spec:
  attachRequired: true
  podInfoOnMount: true
  volumeLifecycleModes: [$1]
YAML
    registered=true
}

consumer() {
    ns create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: $1, labels: {fixture: inline-csi}}
spec:
  nodeName: $node
  terminationGracePeriodSeconds: 3
  containers:
  - name: data
    image: busybox:1.36.1
    command: [sh, -c, 'sleep 3600']
    volumeMounts:
    - {name: data, mountPath: /data}
    - {name: readonly, mountPath: /readonly}
  volumes:
  - name: data
    csi:
      driver: $driver
      fsType: ext4
      nodePublishSecretRef: {name: publish}
  - name: readonly
    csi: {driver: $driver, readOnly: true}
YAML
}

driver_exec() { ns exec pod/driver -c hostpath -- "$@"; }
ready() { ns wait "pod/$1" --for=condition=Ready --timeout=3m; }
uid_for() { ns get "pod/$1" -o jsonpath='{.metadata.uid}'; }
handle() {
    local uid=$1 vol=$2 digest
    digest=$(printf '%s%s' "$uid" "$vol" | shasum -a 256) || return
    printf 'csi-%s' "${digest%% *}"
}
target() { printf '/var/lib/kubelet/pods/%s/volumes/kubernetes.io~csi/%s%s/mount' "$1" "$prefix" "$2"; }
backing() { printf '/csi-data-dir/%s' "$(handle "$1" "$2")"; }
cleaned() {
    local uid=$1
    for _ in {1..60}; do
        # shellcheck disable=SC2016
        if driver_exec sh -ec 'for path; do test ! -e "$path"; done' sh \
            "$(target "$uid" data)" "$(target "$uid" readonly)" \
            "$(backing "$uid" data)" "$(backing "$uid" readonly)" 2>/dev/null; then
            return
        fi
        sleep 2
    done
    die "CSI target or backing data survived cleanup for Pod UID $uid"
}
no_controller_volumes() {
    ns get pvc -o json | jq -e '.items | length == 0' >/dev/null
    k get pv,volumeattachments -o json | jq -e --arg driver "$driver" --arg ns "$namespace" '
        all(.items[]; .spec.csi.driver != $driver and .spec.attacher != $driver and .spec.claimRef.namespace != $ns)
    ' >/dev/null
}

k create namespace "$namespace"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ns wait serviceaccount/default --for=create --timeout=30s
ns create secret generic publish --from-literal=fixture=inline
csidriver Persistent
ns create -f - <<YAML
apiVersion: v1
kind: Pod
metadata: {name: driver}
spec:
  nodeName: $node
  containers:
  - name: hostpath
    image: registry.k8s.io/sig-storage/hostpathplugin:v1.15.0
    args: ["--drivername=$driver", "--endpoint=unix:///csi/csi.sock", "--nodeid=$node", "--enable-attach=true", "--check-volume-lifecycle=true", "--enable-topology=false"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
    - {name: pods, mountPath: /var/lib/kubelet/pods, mountPropagation: Bidirectional}
    - {name: data, mountPath: /csi-data-dir}
  - name: registrar
    image: registry.k8s.io/sig-storage/csi-node-driver-registrar:v2.13.0
    args: ["--csi-address=/csi/csi.sock", "--kubelet-registration-path=/var/lib/kubelet/plugins/$driver/csi.sock"]
    securityContext: {privileged: true}
    volumeMounts:
    - {name: socket, mountPath: /csi}
    - {name: registration, mountPath: /registration}
  volumes:
  - name: socket
    hostPath: {path: /var/lib/kubelet/plugins/$driver, type: DirectoryOrCreate}
  - name: pods
    hostPath: {path: /var/lib/kubelet/pods, type: DirectoryOrCreate}
  - name: registration
    hostPath: {path: /var/lib/kubelet/plugins_registry, type: DirectoryOrCreate}
  - name: data
    hostPath: {path: /var/lib/litek8s-spec12-csi-inline-data, type: DirectoryOrCreate}
YAML
ready driver
registration_deadline=$((SECONDS + 90))
until k --request-timeout=5s get "csinode/$node" -o json 2>/dev/null |
    jq -e --arg driver "$driver" 'any((.spec.drivers // [])[]; .name == $driver)' >/dev/null; do
    ((SECONDS < registration_deadline)) || die "CSI driver $driver did not register on $node"
    sleep 2
done

echo "Checking a registered driver that only supports Persistent volumes"
consumer refused
refused_uid=$(uid_for refused)
refused=false
for _ in {1..45}; do
    if { ns get pod/refused -o json; ns get events --field-selector "involvedObject.uid=$refused_uid" -o json; } |
        jq -e -s 'any(.. | strings; contains("Ephemeral") and (contains("not supported") or contains("not opted")))' >/dev/null; then
        refused=true
        break
    fi
    sleep 2
done
"$refused" || die "The Pod did not report the Ephemeral lifecycle requirement"
ns delete pod/refused --timeout=2m
cleaned "$refused_uid"
k delete "csidriver/$driver" --timeout=30s
csidriver Ephemeral

echo "Checking independent volumes, read-only publication and controller isolation"
consumer writer
consumer peer
ready writer
ready peer
writer_uid=$(uid_for writer)
peer_uid=$(uid_for peer)
ns exec writer -- sh -ec 'printf inline-proof >/data/proof; sync'
ns exec peer -- sh -ec 'test ! -e /data/proof; printf peer-only >/data/proof; sync'
ns exec writer -- sh -ec 'test -d /readonly && ! touch /readonly/forbidden'
for uid in "$writer_uid" "$peer_uid"; do
    for vol in data readonly; do
        driver_exec mountpoint -q "$(target "$uid" "$vol")"
        driver_exec test -d "$(backing "$uid" "$vol")"
    done
done
no_controller_volumes

echo "Deleting the peer during agent downtime and checking the writer after restart"
stopped=true
"$hook" agent stop "$node"
ns delete pod/peer --grace-period=0 --force --wait=false
if [[ "$profile" == bundled ]]; then
    ns get pod/peer -o json | jq -e '.metadata.deletionTimestamp and
        (.metadata.finalizers | index("storage.litek8s.dev/csi-pod-cleanup"))' >/dev/null
fi
"$hook" agent start "$node"
stopped=false
ns wait pod/peer --for=delete --timeout=3m
cleaned "$peer_uid"
ready writer
[[ $(uid_for writer) == "$writer_uid" ]]
[[ $(ns exec writer -- cat /data/proof) == inline-proof ]]
driver_exec mountpoint -q "$(target "$writer_uid" data)"

echo "Checking ordinary teardown and a fresh volume for the same Pod name"
ns delete pod/writer --timeout=3m
cleaned "$writer_uid"
consumer writer
ready writer
new_uid=$(uid_for writer)
[[ "$new_uid" != "$writer_uid" ]]
ns exec writer -- test ! -e /data/proof
ns delete pod/writer --timeout=3m
cleaned "$new_uid"
no_controller_volumes
echo "Inline CSI isolation, restart recovery, and teardown passed on $profile"
