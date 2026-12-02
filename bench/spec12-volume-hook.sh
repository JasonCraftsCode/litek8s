#!/usr/bin/env bash
# Node operations for compat/cases/W1-z-local-volume.sh on the Spec 12 VM profiles.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
: "${BENCH_WORK:?Set BENCH_WORK to the scratch directory for the running Spec 12 cluster}"
: "${KUBECONFIG:?Set KUBECONFIG to the kubeconfig for the running Spec 12 cluster}"
export BENCH_WORK

config="$BENCH_WORK/spec12.kubeconfig"
if [[ ! "$KUBECONFIG" -ef "$config" ]] || ! spec12_check_uid "$BENCH_WORK" "$config"; then
    echo "local PVC hooks require the Spec 12 cluster's kubeconfig and identity" >&2
    exit 2
fi
if spec12_owns "$BENCH_WORK" bundled; then
    unit=spec12-kube
elif spec12_owns "$BENCH_WORK" upstream; then
    unit=kubelet
else
    echo "local PVC hooks require a running disposable Spec 12 cluster" >&2
    exit 2
fi

action=${1:-}
node=${2:-}
case "$node" in lk2|lk3) ;; *) echo "expected a Spec 12 worker (lk2 or lk3)" >&2; exit 2 ;; esac
attached="BENCH_HOST_$node"
if [[ -n ${!attached:-} || -f "$BENCH_WORK/vms/$node/target" ]]; then
    echo "local PVC hooks require disposable local VMs" >&2
    exit 2
fi

vm="$here/vm.sh"
case "$action" in
    check)
        kubectl --kubeconfig "$config" --request-timeout=5s get node "$node" -o name >/dev/null
        ;;
    stop|start)
        "$vm" ssh "$node" "sudo systemctl $action $unit"
        ;;
    lose)
        "$vm" down "$node"
        ;;
    checksum|absent)
        pv=${3:-}
        [[ "$pv" =~ ^[a-z0-9][a-z0-9.-]*$ ]] || exit 2
        if [[ "$unit" == spec12-kube ]]; then
            dir="/var/lib/spec12/node/crun/volumes/litek8s-pv-$pv"
        else
            dir=${4:-}
            [[ "$dir" =~ ^/opt/local-path-provisioner/[a-zA-Z0-9_.-]+$ && "$dir" != */. && "$dir" != */.. ]] || exit 2
        fi
        if [[ "$action" == checksum ]]; then
            "$vm" ssh "$node" "cd / && sudo sh -ec 'cd \"$dir\"; sha256sum sentinel'"
        else
            "$vm" ssh "$node" "sudo test ! -e '$dir' && sudo test ! -e '$dir.labels'"
        fi
        ;;
    *) echo "usage: $0 check|stop|start|lose|checksum|absent NODE [PV PATH]" >&2; exit 2 ;;
esac
