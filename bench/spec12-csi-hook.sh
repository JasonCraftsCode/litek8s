#!/usr/bin/env bash
# CSI restart and mount checks on disposable Spec 12 VMs.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
: "${BENCH_WORK:?Set BENCH_WORK to the running Spec 12 fixture directory}"
: "${KUBECONFIG:?Set KUBECONFIG to the running Spec 12 cluster}"
export BENCH_WORK
if spec12_owns "$BENCH_WORK" bundled; then
    profile=bundled
    unit=spec12-kube
elif spec12_owns "$BENCH_WORK" reference; then
    profile=reference
    unit=kubelet
else
    echo 'CSI hooks require a running disposable Spec 12 fixture' >&2
    exit 2
fi
if ! spec12_check_uid "$BENCH_WORK" "$KUBECONFIG"; then
    echo 'CSI hooks require the provisioned API identity' >&2
    exit 2
fi
for node in lk1 lk2 lk3; do
    attached="BENCH_HOST_$node"
    if [[ -n ${!attached:-} || -f "$BENCH_WORK/vms/$node/target" ]]; then
        echo 'CSI hooks only operate disposable local VMs' >&2
        exit 2
    fi
done
vm="$here/vm.sh"
case "${1:-}:${2:-}:${3:-}" in
    agent:stop:lk2|agent:start:lk2|agent:stop:lk3|agent:start:lk3)
        [[ $# == 3 ]]
        "$vm" ssh "$3" "sudo systemctl $2 $unit"
        ;;
    mounts:count:lk2|mounts:count:lk3)
        [[ $# == 4 && "$4" =~ ^[a-z0-9-]+$ ]]
        "$vm" ssh "$3" "awk -v pod=/var/lib/kubelet/pods/$4/ '
            index(\$5, pod \"volume-subpaths/\") == 1 { subpaths++ }
            index(\$5, pod \"volumes/kubernetes.io~csi/\") == 1 { published++ }
            END { print subpaths+0, published+0 }
        ' /proc/self/mountinfo"
        ;;
    expansion:*:lk2|expansion:*:lk3)
        action=$2
        node=$3
        case "$action" in
            setup)
                [[ $# == 4 && -f "$4" ]]
                upload=$("$vm" ssh "$node" 'mktemp /tmp/spec12-csi-expansion.XXXXXXXX')
                [[ "$upload" =~ ^/tmp/spec12-csi-expansion\.[a-zA-Z0-9]+$ ]]
                trap '"$vm" ssh "$node" "rm -f $upload"' EXIT
                "$vm" scp "$node" "$4" "$upload"
                "$vm" ssh "$node" "sudo bash -s -- setup $upload" < "$here/csi-expansion-host.sh"
                ;;
            held|interrupted|grown|release|diagnostics|cleanup)
                [[ $# == 3 ]]
                "$vm" ssh "$node" "sudo bash -s -- $action" < "$here/csi-expansion-host.sh"
                ;;
            *) exit 2 ;;
        esac
        ;;
    local:enabled:|local:disabled:)
        [[ $# == 2 && "$profile" == bundled ]]
        "$vm" ssh lk1 "sudo bash -s -- '$2'" <<'GUEST'
set -euo pipefail
unit=/etc/systemd/system/spec12-kube.service
sed -Ei "s/[[:space:]]+--local-provisioner=(enabled|disabled)//g; /^ExecStart=/s/\$/ --local-provisioner=$1/" "$unit"
systemctl daemon-reload
systemctl restart spec12-kube
GUEST
        for _ in {1..45}; do
            if spec12_check_uid "$BENCH_WORK" "$KUBECONFIG" 2>/dev/null; then
                exit 0
            fi
            sleep 1
        done
        echo 'Bundled API did not return with its original identity' >&2
        exit 1
        ;;
    *)
        echo 'usage: spec12-csi-hook.sh local enabled|disabled, agent stop|start NODE, mounts count NODE POD_UID, or expansion ACTION NODE [PROXY]' >&2
        exit 2
        ;;
esac
