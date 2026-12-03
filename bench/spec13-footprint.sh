#!/usr/bin/env bash
# Disposable 512 MiB Linux guests for the Spec 13 footprint gate.
set -euo pipefail
umask 077

here=$(cd "$(dirname "$0")" && pwd)
vm="$here/vm.sh"
name=spec13
guest=/home/bench/spec13

usage() {
    cat <<'EOF'
Usage:
  bench/spec13-footprint.sh run  1|2 OUT BINARY REVISION BUILD_INFO
  bench/spec13-footprint.sh pair 1|2 OUT BASE BASE_REV HEAD HEAD_REV BUILD_INFO

Required environment:
  BENCH_WORK            absolute directory for the VM image cache and scratch space
  BENCH_IMAGE_SHA256    pinned SHA-256 of the Ubuntu image used by bench/vm.sh
  SPEC13_KUBECTL       executable Linux kubectl for the guest architecture
  SPEC13_MEM_FLOOR_MIB positive whole-MiB floor for guest MemAvailable

Optional: SPEC13_SSH_PORT (22453), SPEC13_IDLE_SECS (120),
SPEC13_CYCLES (2 or more), BENCH_DISK_CACHE (none), BENCH_VM_ARCH (amd64/arm64).
OUT must be new. BUILD_INFO records release build settings for the supplied artifacts.
EOF
}

die() { printf 'spec13: %s\n' "$*" >&2; exit 2; }
digest() { shasum -a 256 < "$1" | cut -d ' ' -f 1; }

case ${1:-} in
    -h|--help) usage; exit 0 ;;
    run) [[ $# == 6 ]] || die 'run expects 5 arguments'; build_info=$6 ;;
    pair) [[ $# == 8 ]] || die 'pair expects 7 arguments'; build_info=$8 ;;
    *) usage >&2; exit 2 ;;
esac
mode=$1 cpus=$2 out=$3 base=$4 base_rev=$5
[[ $cpus == 1 || $cpus == 2 ]] || die 'expected 1 or 2 vCPUs'
[[ -x $base && -f $base && $base_rev =~ ^[a-f0-9]{40}$ ]] || die 'supply an executable and its full Git revision'
if [[ $mode == pair ]]; then
    head=$6 head_rev=$7
    [[ -x $head && -f $head && $head_rev =~ ^[a-f0-9]{40}$ ]] || die 'supply an executable and full Git revision for head'
fi
[[ -s $build_info && -f $build_info ]] || die 'BUILD_INFO must be a nonempty file'
[[ ${BENCH_WORK:-} == /* && $BENCH_WORK != *[[:space:],]* ]] || die 'BENCH_WORK must be absolute and contain no whitespace or commas'
[[ ${BENCH_IMAGE_SHA256:-} =~ ^[a-f0-9]{64}$ ]] || die 'set BENCH_IMAGE_SHA256 to a pinned lowercase SHA-256'
[[ -f ${SPEC13_KUBECTL:-} && -x $SPEC13_KUBECTL ]] || die 'set SPEC13_KUBECTL to an executable Linux client'
[[ ${SPEC13_MEM_FLOOR_MIB:-} =~ ^[1-9][0-9]{0,2}$ ]] || die 'set a positive SPEC13_MEM_FLOOR_MIB'
(( SPEC13_MEM_FLOOR_MIB < 512 )) || die 'the floor must be below 512 MiB'
idle=${SPEC13_IDLE_SECS:-120} cycles=${SPEC13_CYCLES:-2} port=${SPEC13_SSH_PORT:-22453}
[[ $idle =~ ^[1-9][0-9]{0,3}$ && $idle -ge 10 ]] || die 'idle window must be at least 10 seconds'
[[ $cycles =~ ^[1-9][0-9]?$ && $cycles -ge 2 ]] || die 'at least two lifecycle cycles are required'
[[ $port =~ ^[1-9][0-9]{0,4}$ && $port -le 65535 ]] || die 'invalid SSH port'
[[ -z ${BENCH_HOST_spec13:-} && ${BENCH_VM_FUNCTIONAL_TCG:-0} != 1 ]] || die 'requires a disposable, hardware-accelerated local VM'
export BENCH_VM_ARCH=${BENCH_VM_ARCH:-$([[ $(uname -m) == x86_64 ]] && echo amd64 || echo arm64)}
export BENCH_DISK_CACHE=${BENCH_DISK_CACHE:-none}
case $BENCH_DISK_CACHE in
    none|writeback|writethrough|directsync) ;;
    *) die 'invalid BENCH_DISK_CACHE' ;;
esac
case "$BENCH_VM_ARCH:$(uname -s):$(uname -m)" in
    amd64:Linux:x86_64)
        qemu='qemu-system-x86_64'
        [[ -r /dev/kvm && -w /dev/kvm ]] || die 'amd64 trials require access to /dev/kvm'
        ;;
    arm64:Darwin:arm64) qemu='qemu-system-aarch64' ;;
    *) die 'supported hosts are amd64 Linux/KVM and Apple silicon macOS/HVF' ;;
esac
actual_qemu=$(command -v "$qemu") || die "$qemu is required"
command -v qemu-img >/dev/null || die 'qemu-img is required'

# Stage fixed inputs before running any lanes. vm.sh verifies the cloud image
# and uses its usual user, cloud-init, SSH transport and OS disk overlay.
mkdir -- "$out"
out=$(cd "$out" && pwd)
cp "$build_info" "$out/build-info.txt"
base_sha=$(digest "$base")
kubectl_sha=$(digest "$SPEC13_KUBECTL")
if [[ $mode == pair ]]; then
    head_sha=$(digest "$head")
fi
(
    uname -a
    "$actual_qemu" --version
    if [[ $(uname -s) == Linux ]]; then lscpu; else sysctl -n machdep.cpu.brand_string; fi
    git -C "$here/.." rev-parse HEAD
    cd "$here"
    shasum -a 256 spec13-footprint.sh spec13-footprint-report.py vm.sh node/spec13-footprint-* node/probe.py
) >"$out/host.txt"
work=$BENCH_WORK
BENCH_WORK="$work" "$vm" key >/dev/null

run_case() (
    local label=$1 binary=$2 rev=$3 sha=$4 dest=$5 scratch
    [[ $mode == pair ]] && mkdir -- "$dest"
    scratch=$(mktemp -d "$work/spec13.XXXXXX")
    export BENCH_WORK="$scratch"
    # shellcheck disable=SC2329  # called by the EXIT trap
    finish() {
        local status=$?
        trap - EXIT
        if (( status != 0 )) && [[ -f $scratch/vms/$name/serial.log ]]; then
            cp "$scratch/vms/$name/serial.log" "$dest/serial.log"
        fi
        if [[ -f $scratch/vms/$name/port ]]; then
            if ! "$vm" down "$name" >>"$dest/vm.log" 2>&1; then
                printf 'spec13: could not clean up %s\n' "$scratch" >&2
                exit 1
            fi
        fi
        rm -rf -- "$scratch"
        exit "$status"
    }
    trap finish EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    ln -s "$work/images" "$scratch/images"
    mkdir -p "$scratch/qemu/bin"
    # Scope the extra virtio disk to this launch. vm.sh also locates arm64
    # firmware relative to the launcher, so keep that lookup equivalent.
    ln -s "$(dirname "$actual_qemu")/../share" "$scratch/qemu/share"
    ln -s "$here/node/spec13-footprint-qemu" "$scratch/qemu/bin/$qemu"
    qemu-img create -q -f qcow2 "$scratch/data.qcow2" 8G
    export SPEC13_QEMU="$actual_qemu" SPEC13_DISK="$scratch/data.qcow2"
    printf '%s\n' "$label $rev" >&2
    uptime >"$dest/host-load.before.txt"
    PATH="$scratch/qemu/bin:$PATH" BENCH_DISK=12G "$vm" up "$name" "$port" 512 "$cpus" >"$dest/vm.log" 2>&1
    "$vm" ssh "$name" "mkdir '$guest' '$guest/evidence'"
    "$vm" scp "$name" "$binary" "$guest/litek8s"
    "$vm" scp "$name" "$SPEC13_KUBECTL" "$guest/kubectl"
    for script in spec13-footprint-guest.sh spec13-footprint-workload.py probe.py; do
        "$vm" scp "$name" "$here/node/$script" "$guest/$script"
    done

    local rc=0
    "$vm" ssh "$name" "cd '$guest' && sudo bash spec13-footprint-guest.sh '$cpus' '$sha' '$kubectl_sha' '$SPEC13_MEM_FLOOR_MIB' '$idle' '$cycles'" \
        >"$dest/workload.log" 2>&1 || rc=$?
    "$vm" ssh "$name" "cd '$guest' && sudo tar -czf - -C evidence ." >"$dest/guest-evidence.tar.gz"
    tar --no-same-owner -xzf "$dest/guest-evidence.tar.gz" -C "$dest"
    uptime >"$dest/host-load.after.txt"
    printf '%s\n' "$label" >"$dest/lane.txt"
    printf '%s\n' "$rev" >"$dest/revision.txt"
    printf '%s\n' "$sha" >"$dest/binary-sha256.txt"
    printf '%s\n' "$BENCH_IMAGE_SHA256 $BENCH_VM_ARCH $BENCH_DISK_CACHE" >"$dest/vm-profile.txt"
    if (( rc != 0 )); then
        printf 'spec13: trial failed, see %s/workload.log\n' "$dest" >&2
    fi
    exit "$rc"
)

if [[ $mode == run ]]; then
    run_case single "$base" "$base_rev" "$base_sha" "$out"
else
    for order in 1 2 3; do
        if [[ $order == 2 ]]; then
            run_case head "$head" "$head_rev" "$head_sha" "$out/$order-head"
            run_case base "$base" "$base_rev" "$base_sha" "$out/$order-base"
        else
            run_case base "$base" "$base_rev" "$base_sha" "$out/$order-base"
            run_case head "$head" "$head_rev" "$head_sha" "$out/$order-head"
        fi
    done
    python3 "$here/spec13-footprint-report.py" "$out" | tee "$out/comparison.md"
fi
