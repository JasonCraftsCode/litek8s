#!/usr/bin/env bash
# Run as root on a disposable Spec 12 worker via spec12-csi-hook.sh.
set -euo pipefail
root=/var/lib/litek8s-spec12-csi-expansion
plugins=/var/lib/kubelet/plugins/hostpath.csi.k8s.io
unit=spec12-csi-expansion
cleanup() {
    [[ -d "$root" ]] || return 0
    systemctl stop "$unit" || true
    if mountpoint -q "$root/data"; then umount "$root/data" || return; fi
    if [[ -s "$root/device" ]]; then
        local device
        device=$(cat "$root/device")
        if [[ $(losetup -j "$root/disk.img" -n -O NAME) == "$device" ]]; then
            losetup -d "$device" || return
        fi
    fi
    rm -f "$plugins/csi.sock" "$plugins/hostpath.sock"
    rm -rf "$root"
}
case "${1:-}" in
    setup)
        [[ $# == 2 && ! -e "$root" && ! -e "$plugins/csi.sock" && ! -e "$plugins/hostpath.sock" ]]
        for tool in losetup mkfs.ext4 resize2fs; do command -v "$tool" >/dev/null; done
        install -d -m 0700 "$root" "$root/data" "$root/control"
        trap cleanup ERR
        install -m 0700 "$2" "$root/proxy"
        install -d "$plugins"
        truncate -s 64M "$root/disk.img"
        device=$(losetup --find --show "$root/disk.img")
        printf '%s\n' "$device" >"$root/device"
        mkfs.ext4 -q "$device"
        mount "$device" "$root/data"
        systemd-run --collect --unit="$unit" --property=Type=exec "$root/proxy" \
            --listen "$plugins/csi.sock" --backend "$plugins/hostpath.sock" \
            --control "$root/control" --image "$root/disk.img" --device "$device"
        ;;
    held|interrupted|grown)
        test -f "$root/control/$1"
        ;;
    release)
        touch "$root/control/release"
        ;;
    diagnostics)
        journalctl --unit "$unit" --no-pager -n 60
        ;;
    cleanup)
        cleanup
        ;;
    *) exit 2 ;;
esac
