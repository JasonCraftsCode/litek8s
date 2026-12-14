#!/bin/busybox sh
bb=/bin/busybox

fail() {
    echo "litek8s microVM: $*" >&2
    $bb poweroff -f
    while true; do $bb sleep 60; done
}

$bb mount -t devtmpfs devtmpfs /dev || fail "mount devtmpfs"
$bb mount -t proc proc /proc || fail "mount proc"
$bb mount -t sysfs sysfs /sys || fail "mount sysfs"
$bb mount -t cgroup2 cgroup2 /sys/fs/cgroup || fail "mount cgroup v2"

for module in /lib/modules/*.ko; do
    $bb insmod "$module" || fail "load $module"
done

disk=/dev/vda
for option in $($bb cat /proc/cmdline); do
    case "$option" in litek8s.root=/dev/*) disk="${option#litek8s.root=}" ;; esac
done

attempt=0
while [ ! -b "$disk" ] && [ "$attempt" -lt 200 ]; do
    $bb usleep 10000
    attempt=$((attempt + 1))
done
$bb mount -t romfs -o ro "$disk" /lower || fail "mount root disk $disk"
# ROMFS faults otherwise issue synchronous small reads through virtio-blk.
# Read sequentially while the device is mounted so its reclaimable block
# cache can serve the executable and shared-library faults during startup.
$bb dd if="$disk" of=/dev/null bs=128k || fail "read guest root disk"
$bb mount -t tmpfs -o mode=755 tmpfs /rw || fail "mount root overlay tmpfs"
$bb mkdir -p /rw/upper /rw/work || fail "create root overlay directories"
$bb mount -t overlay -o lowerdir=/lower,upperdir=/rw/upper,workdir=/rw/work overlay /root \
    || fail "mount root overlay"

for mountpoint in proc sys dev; do
    $bb mount --move "/$mountpoint" "/root/$mountpoint" || fail "move /$mountpoint into the root filesystem"
done
exec $bb switch_root /root /sbin/litek8s microvm-guest
