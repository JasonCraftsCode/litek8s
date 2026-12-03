#!/usr/bin/env bash
# Run against an already running, disposable bundled Spec 12 cluster.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"

fail() { echo "static local upgrade: $*" >&2; exit 1; }
if [[ $# != 3 || ( "$1" != legacy-runtime && "$1" != declared-path ) ]]; then
    echo "usage: $0 legacy-runtime|declared-path START_LINUX_BIN CANDIDATE_LINUX_BIN" >&2
    exit 2
fi
choice=$1
starting=$2
candidate=$3
[[ -f "$starting" && -x "$starting" && -f "$candidate" && -x "$candidate" ]] || fail "need two executable Linux binaries"
: "${BENCH_WORK:?Set BENCH_WORK to the scratch directory for the running Spec 12 cluster}"
[[ "$BENCH_WORK" == /* ]] || fail "BENCH_WORK must be absolute"
work=${BENCH_WORK%/}
export KUBECONFIG=${KUBECONFIG:-$work/spec12.kubeconfig}
timeout_bin=$(command -v timeout || command -v gtimeout) || fail "need GNU timeout"
vm="$here/vm.sh"
cluster="$here/spec12-cluster.sh"
guest=/var/lib/spec12
unit=spec12-kube
worker=lk2
other=lk3
nodes=(lk1 "$worker" "$other")
image=busybox:1.36.1@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
annotation=storage.litek8s.dev/local-backing

bounded() { "$timeout_bin" --kill-after=5s "$@"; }
k() { bounded 60 kubectl --kubeconfig "$KUBECONFIG" "$@"; }
r() { bounded 30 "$vm" ssh "$@"; }
digest() { sha256sum -- "$1" | awk 'NR == 1 {print $1}'; }
expect() { [[ "$1" == "$2" ]] || fail "$3 (expected '$2', got '$1')"; }

owned_vms() {
    local node attached dir pid process
    spec12_owns "$work" bundled || return 1
    for node in "${nodes[@]}"; do
        attached="BENCH_HOST_$node"
        dir="$work/vms/$node"
        [[ -z "${!attached:-}" && -d "$dir" && ! -L "$dir" && ! -e "$dir/target" && ! -L "$dir/target" ]] || return 1
        [[ -f "$dir/disk.qcow2" && ! -L "$dir/disk.qcow2" && -f "$dir/port" && -f "$dir/qemu.pid" ]] || return 1
        read -r pid <"$dir/qemu.pid" || return 1
        [[ "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
        process=$(ps -p "$pid" -o command=) || return 1
        [[ "$process" == *qemu-system-* && "$process" == *"file=$dir/disk.qcow2"* ]] || return 1
    done
}

owned_cluster() {
    [[ -s "$KUBECONFIG" && ! -L "$work/spec12-cluster.uid" ]] && owned_vms && spec12_check_uid "$work" "$KUBECONFIG"
}

binary_on() {
    r "$1" "set -eu
        pid=\$(systemctl show '$unit' -p MainPID --value)
        test \"\$pid\" -gt 0
        sudo -n sha256sum -- '$guest/kube' \"/proc/\$pid/exe\"" |
        awk '{print $1}'
}

owned_cluster || fail "need the kube-system UID and local VMs of a running bundled Spec 12 cluster"
starting_hash=$(digest "$starting")
candidate_hash=$(digest "$candidate")
[[ "$starting_hash" =~ ^[a-f0-9]{64}$ && "$candidate_hash" =~ ^[a-f0-9]{64}$ && "$starting_hash" != "$candidate_hash" ]] || fail "provide distinct starting and candidate binaries"
for node in "${nodes[@]}"; do
    k get node "$node" -o name >/dev/null
    expect "$(binary_on "$node")" "$starting_hash"$'\n'"$starting_hash" "starting binary on $node"
done

state=$(mktemp -d "$work/spec12-static-upgrade.XXXXXX")
ns=static-upgrade-$(basename "$state" | cut -d. -f2 | tr '[:upper:]' '[:lower:]')
pv=$ns
fresh=$ns-fresh
external=$ns-hostpath
volumes=("$pv" "$fresh")
label=storage.litek8s.dev/$ns
declared=/srv/$ns
runtime=$guest/node/crun/volumes/litek8s-pv-$pv
stage=/tmp/$ns-kube
owns_resources=0
owns_dirs=0
upgrade_started=0
staged_nodes=()
labels_set=0

cleanup() {
    local result=$? failed=0 node
    trap - EXIT
    if ((owns_resources || owns_dirs || upgrade_started || labels_set)); then
        if owned_cluster; then
            if ((owns_resources)); then
                k -n "$ns" delete pod writer reader wrong right legacy-hostpath --ignore-not-found --timeout=45s || failed=1
                if ((!failed)); then
                    k -n "$ns" delete pvc "${volumes[@]}" --ignore-not-found --timeout=45s || failed=1
                    k delete pv "${volumes[@]}" --ignore-not-found --timeout=45s || failed=1
                    k delete ns "$ns" --ignore-not-found --timeout=45s || failed=1
                fi
            fi
            if ((labels_set)); then
                k label node "$worker" "$other" "$label-" >/dev/null || failed=1
            fi
            if ((owns_dirs && !failed)); then
                r "$worker" "set -eu
                    sudo -n test ! -L '$declared'
                    sudo -n test ! -L '$runtime'
                    sudo -n test ! -L '$declared/mount-here'
                    sudo -n rm -f -- '$declared/mount-here/contents'
                    if sudo -n test -d '$declared/mount-here'; then sudo -n rmdir -- '$declared/mount-here'; fi
                    sudo -n rm -f -- '$declared/sentinel' '$runtime/sentinel' '$runtime.labels'
                    for dir in '$declared' '$runtime'; do
                        if sudo -n test -d \"\$dir\"; then sudo -n rmdir -- \"\$dir\"; fi
                    done" || failed=1
            fi
        else
            echo "cluster identity unavailable during cleanup" >&2
            failed=1
        fi
        if ((upgrade_started)) && owned_vms; then
            for node in "${staged_nodes[@]}"; do
                r "$node" "rm -f -- '$stage'; sudo -n rm -f -- '$guest/kube.$ns'" || failed=1
            done
        fi
    fi
    rmdir -- "$state" || failed=1
    if ((failed)); then echo "cleanup incomplete for namespace and PV prefix $ns" >&2; fi
    exit "$((result == 0 ? failed : result))"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

pod() {
    local name=$1 claim=$2 node=$3 read_only=$4
    k -n "$ns" create -f - <<EOF
apiVersion: v1
kind: Pod
metadata: {name: $name}
spec:
  nodeName: $node
  terminationGracePeriodSeconds: 1
  volumes: [{name: data, persistentVolumeClaim: {claimName: $claim, readOnly: $read_only}}]
  containers:
  - name: app
    image: $image
    command: [sleep, '3600']
    volumeMounts: [{name: data, mountPath: /data, readOnly: $read_only}]
EOF
}

hostpath_pod() {
    k -n "$ns" create -f - <<EOF
apiVersion: v1
kind: Pod
metadata: {name: legacy-hostpath}
spec:
  nodeName: $worker
  terminationGracePeriodSeconds: 1
  securityContext: {runAsUser: 12345, runAsGroup: 12346, fsGroup: 12347}
  volumes: [{name: data, persistentVolumeClaim: {claimName: $external, readOnly: true}}]
  containers:
  - name: app
    image: $image
    command: [sh, -ec, 'while [ ! -f /tmp/restart ]; do sleep 1; done']
    volumeMounts:
    - {name: data, mountPath: /full}
    - {name: data, mountPath: /data, subPath: mount-here}
    - {name: data, mountPath: /file, subPath: mount-here/contents}
EOF
}

volume() {
    local name=$1 selector=$2 source=${3:-"local: {path: $declared}"}
    k -n "$ns" create -f - <<EOF
apiVersion: v1
kind: PersistentVolume
metadata: {name: $name}
spec:
  accessModes: [ReadWriteOnce]
  capacity: {storage: 16Mi}
  claimRef: {namespace: $ns, name: $name}
  $source
  nodeAffinity: {required: {nodeSelectorTerms: [$selector]}}
  persistentVolumeReclaimPolicy: Retain
  storageClassName: ''
---
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: $name}
spec:
  accessModes: [ReadWriteOnce]
  resources: {requests: {storage: 16Mi}}
  storageClassName: ''
  volumeName: $name
EOF
}

ready() {
    if ! k -n "$ns" wait --for=condition=Ready "pod/$1" --timeout=55s; then
        k -n "$ns" describe "pod/$1" >&2 || true
        k -n "$ns" get pvc -o wide >&2 || true
        return 1
    fi
}
pod_digest() { k -n "$ns" exec "$1" -- sha256sum /data/sentinel | awk 'NR == 1 {print $1}'; }
host_digest() { r "$worker" "sudo -n sha256sum -- '$1/sentinel'" | awk 'NR == 1 {print $1}'; }
pv_choice() { k get "pv/$1" -o "go-template={{index .metadata.annotations \"$annotation\"}}"; }
object_uid() { k -n "$ns" get "$1" -o 'jsonpath={.metadata.uid}'; }

check_hostpath() {
    local observations expected_observations
    observations=$(k -n "$ns" exec legacy-hostpath -- sh -ec '
        test ! -e /data/sentinel
        sha256sum /full/sentinel /data/contents /file
        stat -c "%u:%g:%a" /data /data/contents /file
    ')
    expected_observations=$(printf '%s\n' "$control_hash  /full/sentinel" "$subpath_hash  /data/contents" \
        "$subpath_hash  /file" '12345:12346:750' '12345:12346:640' '12345:12346:640')
    expect "$observations" "$expected_observations" "external hostPath contents and ownership"
}

restart_hostpath_container() {
    local before current='' deadline
    before=$(k -n "$ns" get pod legacy-hostpath -o 'jsonpath={.status.containerStatuses[0].containerID}')
    [[ -n "$before" ]] || fail "missing container ID before restart"
    k -n "$ns" exec legacy-hostpath -- touch /tmp/restart
    deadline=$((SECONDS + 75))
    while ((SECONDS < deadline)); do
        if current=$(bounded 8 kubectl --kubeconfig "$KUBECONFIG" --request-timeout=5s -n "$ns" get pod legacy-hostpath \
            -o 'jsonpath={.status.containerStatuses[0].ready}/{.status.containerStatuses[0].containerID}') &&
            [[ "$current" == true/* && "$current" != "true/$before" && "$current" != true/ ]]; then
            return 0
        fi
        sleep 1
    done
    fail "external hostPath container did not restart (last status: $current)"
}

blocked() {
    local pod=$1 expected=$2 deadline=$((SECONDS + 50)) state=''
    while ((SECONDS < deadline)); do
        state=$(bounded 8 kubectl --kubeconfig "$KUBECONFIG" --request-timeout=5s -n "$ns" get "pod/$pod" \
            -o 'jsonpath={.status.phase}/{.status.containerStatuses[0].state.waiting.message}') || return 1
        [[ "$state" != Running/* ]] || fail "$pod mounted before $expected"
        if [[ "$state" == *"$expected"* ]]; then return 0; fi
        sleep 1
    done
    fail "$pod did not report '$expected' (last status: $state)"
}

api_ready() {
    local deadline=$((SECONDS + 50))
    while ((SECONDS < deadline)); do
        if bounded 6 kubectl --kubeconfig "$KUBECONFIG" --request-timeout=4s get --raw=/readyz >/dev/null 2>&1; then
            return 0
        fi
        sleep 1
    done
    fail "the upgraded API did not become ready"
}

echo "Testing $choice upgrade with fixture $ns on $worker"
k create ns "$ns"
owns_resources=1
r "$worker" "sudo -n test ! -e '$runtime' && sudo -n test ! -L '$runtime' &&
    sudo -n test ! -e '$runtime.labels' && sudo -n test ! -L '$runtime.labels' && sudo -n mkdir -m 0755 -- '$declared'"
owns_dirs=1
volume "$pv" "{matchExpressions: [{key: kubernetes.io/hostname, operator: In, values: [$worker]}]}"
pv_uid=$(object_uid "pv/$pv")
pvc_uid=$(object_uid "pvc/$pv")
[[ -n "$pv_uid" && -n "$pvc_uid" ]] || fail "missing persisted object UID"
pod writer "$pv" "$worker" false
ready writer
k -n "$ns" exec writer -- sh -ec 'printf "%s\n" static-upgrade-sentinel > /data/sentinel; sync'
expected=$(pod_digest writer)
[[ "$expected" =~ ^[a-f0-9]{64}$ ]] || fail "invalid writer checksum"
k -n "$ns" delete pod writer --timeout=45s

original=$declared
control=$runtime
if [[ "$choice" == legacy-runtime ]]; then original=$runtime; control=$declared; fi
expect "$(host_digest "$original")" "$expected" "starting backing on $worker"
if [[ "$control" == "$runtime" ]]; then r "$worker" "sudo -n mkdir -- '$runtime'"; fi
r "$worker" "printf '%s\n' static-upgrade-controlx | sudo -n tee '$control/sentinel' >/dev/null &&
    sudo -n chmod 0644 '$control/sentinel'"
control_hash=$(host_digest "$control")
[[ "$control_hash" =~ ^[a-f0-9]{64}$ && "$control_hash" != "$expected" ]] || fail "invalid control checksum"

# The historical API can mount the declared hostPath of a volume bound by
# an external provisioner. Keep both binding identities through the upgrade.
if [[ "$choice" == legacy-runtime ]]; then
    volumes+=("$external")
    volume "$external" "{matchExpressions: [{key: kubernetes.io/hostname, operator: In, values: [$worker]}]}" \
        "hostPath: {path: $declared, type: Directory}"
    external_claim_uid=$(object_uid "pvc/$external")
    external_pv_uid=$(object_uid "pv/$external")
    [[ -n "$external_claim_uid" && -n "$external_pv_uid" ]] || fail "missing external volume or claim UID"
    k patch "pv/$external" --type=merge -p \
        "{\"metadata\":{\"annotations\":{\"pv.kubernetes.io/provisioned-by\":\"rancher.io/local-path\"}},\"spec\":{\"claimRef\":{\"uid\":\"$external_claim_uid\"}}}"
    k patch "pv/$external" --subresource=status --type=merge -p '{"status":{"phase":"Bound"}}'
    k -n "$ns" patch "pvc/$external" --subresource=status --type=merge -p '{"status":{"phase":"Bound"}}'
    r "$worker" "set -eu
        sudo -n mkdir -- '$declared/mount-here'
        printf '%s\n' external-hostpath-subpath | sudo -n tee '$declared/mount-here/contents' >/dev/null
        sudo -n chown 12345:12346 '$declared/mount-here' '$declared/mount-here/contents'
        sudo -n chmod 0750 '$declared/mount-here'
        sudo -n chmod 0640 '$declared/mount-here/contents'"
    subpath_hash=$(r "$worker" "sudo -n sha256sum -- '$declared/mount-here/contents'" | awk 'NR == 1 {print $1}')
    [[ "$subpath_hash" =~ ^[a-f0-9]{64}$ && "$subpath_hash" != "$control_hash" ]] || fail "invalid subPath checksum"
    hostpath_pod
    ready legacy-hostpath
    external_pod_uid=$(object_uid pod/legacy-hostpath)
    [[ -n "$external_pod_uid" ]] || fail "missing external hostPath Pod UID"
    check_hostpath
fi

owned_cluster || fail "cluster identity changed before upgrade"
for node in "${nodes[@]}"; do
    r "$node" "test ! -e '$stage' && test ! -L '$stage'"
    staged_nodes+=("$node")
    upgrade_started=1
    bounded 120 "$vm" scp "$node" "$(realpath "$candidate")" "$stage"
    expect "$(r "$node" "sha256sum -- '$stage'" | awk '{print $1}')" "$candidate_hash" "staged binary on $node"
    r "$node" "chmod 0700 '$stage' && LITEK8S_HOME='$guest/home' '$stage' --version >/dev/null"
done
for node in "${nodes[@]}"; do
    r "$node" "sudo -n install -m 0755 -- '$stage' '$guest/kube.$ns' && sudo -n mv -f -- '$guest/kube.$ns' '$guest/kube'"
    if [[ "$node" == lk1 ]]; then
        bounded 55 "$cluster" server
        api_ready
    else
        bounded 55 "$cluster" agent "$node"
    fi
    expect "$(binary_on "$node")" "$candidate_hash"$'\n'"$candidate_hash" "candidate binary on $node"
done
owned_cluster || fail "cluster identity changed during upgrade"
expect "$(object_uid "pv/$pv")" "$pv_uid" "upgraded PV UID"
expect "$(object_uid "pvc/$pv")" "$pvc_uid" "upgraded claim UID"
if [[ "$choice" == legacy-runtime ]]; then
    expect "$(object_uid "pv/$external")" "$external_pv_uid" "upgraded external volume UID"
    expect "$(object_uid "pvc/$external")" "$external_claim_uid" "upgraded external claim UID"
    ready legacy-hostpath
    check_hostpath
    restart_hostpath_container
    expect "$(object_uid pod/legacy-hostpath)" "$external_pod_uid" "external hostPath Pod UID after restart"
    check_hostpath
    # BusyBox test -w checks ownership and mode bits. Check the kernel's
    # per-mount flags while keeping the source permissions intact.
    k -n "$ns" exec legacy-hostpath -- awk '
        $5 == "/full" || $5 == "/data" || $5 == "/file" {
            print $5, $6
            seen[$5] = 1
            if ($6 !~ /(^|,)ro(,|$)/) writable = 1
        }
        END { exit (writable || !seen["/full"] || !seen["/data"] || !seen["/file"]) }
    ' /proc/self/mountinfo || fail "external hostPath mount ignored PVC readOnly"
    expect "$(r "$worker" "sudo -n stat -c '%u:%g:%a' '$declared/mount-here' '$declared/mount-here/contents'")" \
        $'12345:12346:750\n12345:12346:640' "external host directory and file ownership after restart"
    k delete "pv/$external" --wait=false
    k get "pv/$external" -o json | jq -e '
        .metadata.deletionTimestamp and
        .metadata.annotations["pv.kubernetes.io/provisioned-by"] == "rancher.io/local-path" and
        .metadata.finalizers == ["kubernetes.io/pv-protection"]
    ' >/dev/null || fail "external hostPath volume did not retain binding protection"
    check_hostpath
    k -n "$ns" delete pod legacy-hostpath --timeout=45s
    echo "PASS existing external hostPath full and subPath mounts survived upgrade and container restart"
fi
pod reader "$pv" "$worker" true
blocked reader "needs an explicit $annotation"
k annotate "pv/$pv" "$annotation=$choice"
expect "$(pv_choice "$pv")" "$choice" "selected backing"
ready reader
expect "$(pod_digest reader)" "$expected" "reader checksum after upgrade"
expect "$(host_digest "$control")" "$control_hash" "untouched alternate backing"

wrong_choice='legacy-runtime'
if [[ "$choice" == legacy-runtime ]]; then wrong_choice='declared-path'; fi
if response=$(k annotate "pv/$pv" "$annotation=$wrong_choice" --overwrite 2>&1); then
    fail "the API accepted a backing change for $pv"
fi
[[ "$response" == *"metadata.annotations[$annotation]: a selected local backing is immutable"* ]] ||
    fail "unexpected backing change result: $response"
expect "$(pv_choice "$pv")" "$choice" "immutable backing"
k -n "$ns" delete pod reader --timeout=45s
pod reader "$pv" "$worker" true
ready reader
expect "$(pod_digest reader)" "$expected" "reader checksum after Pod replacement"
k -n "$ns" delete pod reader --timeout=45s

# Two nodes satisfy the same label expression in sequence. Only lk2 may
# mount the PV, and its label is added after the agent's Hello.
labels_set=1
k label node "$other" "$label=on"
volume "$fresh" "{matchExpressions: [{key: $label, operator: In, values: ['on']}], matchFields: [{key: metadata.name, operator: In, values: [$worker]}]}"
expect "$(pv_choice "$fresh")" declared-path "fresh backing default"
pod wrong "$fresh" "$other" true
blocked wrong "cannot be mounted on this node"
k -n "$ns" delete pod wrong --timeout=45s
pod right "$fresh" "$worker" true
blocked right "cannot be mounted on this node"
k label node "$worker" "$label=on"
ready right
declared_hash=$expected
if [[ "$choice" == legacy-runtime ]]; then declared_hash=$control_hash; fi
expect "$(pod_digest right)" "$declared_hash" "fresh declared-path checksum"
echo "PASS $choice upgrade preserved $expected and enforced live node affinity"
