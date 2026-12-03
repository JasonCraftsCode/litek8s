#!/usr/bin/env bash
# Prepare the mounted data disk and leave the resource measurement to Python.
set -euo pipefail
umask 077
cpus=$1 sha=$2 kubectl_sha=$3 floor=$4 idle=$5 cycles=$6
device=/dev/disk/by-id/virtio-litek8s-spec13
data=/var/lib/litek8s
unit=litek8s.service

collect() {
    local status=$?
    # Join tokens appear in the server's startup log.
    journalctl --no-pager -o short-monotonic -u "$unit" | sed -E 's/K10[[:xdigit:]]+::[^[:space:]]+/[redacted]/g' >evidence/journal.txt
    journalctl --no-pager -k -o short-monotonic >evidence/kernel.txt
    exit "$status"
}
trap collect EXIT

printf '%s  litek8s\n%s  kubectl\n' "$sha" "$kubectl_sha" | sha256sum -c
chmod 0755 litek8s kubectl
[[ $(nproc) == "$cpus" && -f /sys/fs/cgroup/cgroup.controllers ]]
# This harness's VM is configured with exactly 512 MiB. The Linux guest has
# somewhat less visible in /proc/meminfo because of boot/kernel reservations.
awk '/^MemTotal:/ { found=1; if ($2 < 393216 || $2 > 524288) exit 1 } END { if (!found) exit 1 }' /proc/meminfo
test "$(wc -l </proc/swaps)" -eq 1
udevadm settle --timeout=15
test -b "$device"
test -z "$(lsblk -nro MOUNTPOINT "$device")"
test -z "$(lsblk -nro FSTYPE "$device")"
mkfs.ext4 -q -E lazy_itable_init=0,lazy_journal_init=0 "$device"
mkdir -p "$data"
test -z "$(ls -A "$data")"
mount "$device" "$data"
test "$(findmnt -n -o MAJ:MIN --mountpoint "$data")" = "$(lsblk -ndo MAJ:MIN "$device")"

if ! command -v crun >/dev/null || ! command -v iptables >/dev/null; then
    export DEBIAN_FRONTEND=noninteractive
    timeout 300 apt-get update -qq
    timeout 300 apt-get install --no-install-recommends -y -qq crun iptables
fi
install -m 0755 litek8s /usr/local/bin/spec13-litek8s
cat >/etc/systemd/system/litek8s.service <<'EOF'
[Unit]
RequiresMountsFor=/var/lib/litek8s

[Service]
Environment=LITEK8S_HOME=/var/lib/litek8s/home
ExecStart=/usr/local/bin/spec13-litek8s apiserver --runtime=crun --data-dir=/var/lib/litek8s/apiserver --kubeconfig=/var/lib/litek8s/kubeconfig
KillMode=process
Delegate=yes
CPUAccounting=yes
MemoryAccounting=yes
EOF
systemctl daemon-reload
{
    uname -smr
    cat /etc/os-release
    dpkg-query -W crun iptables
    crun --version
    iptables --version
    ./kubectl version --client
    printf 'kubectl sha256 %s\n' "$kubectl_sha"
    lsblk -dbo NAME,SIZE,MODEL,SERIAL,ROTA
    findmnt -no SOURCE,FSTYPE,OPTIONS --mountpoint "$data"
    cat /proc/swaps
    cat /etc/systemd/system/litek8s.service
} >evidence/guest-profile.txt
version=$(LITEK8S_HOME="$data/home" ./litek8s --version)
if [[ $version == *' DEV '* ]]; then
    echo 'Spec 13 trials require a release build' >&2
    exit 1
fi
{
    wc -c <litek8s
    sha256sum litek8s
    printf '%s\n' "$version"
} >evidence/binary.txt

python3 spec13-footprint-workload.py "$floor" "$idle" "$cycles" "$cpus"
