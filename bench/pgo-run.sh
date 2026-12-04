#!/usr/bin/env bash
# Run the core Kubernetes PGO workload on disposable bench/vm.sh guests.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
vm_tool="$here/vm.sh"
# shellcheck source=bundled-vm-defaults.sh
source "$here/bundled-vm-defaults.sh"
: "${BENCH_WORK:?Set BENCH_WORK to a dedicated, absolute scratch directory}"
[[ "$BENCH_WORK" == /* ]] || { echo "BENCH_WORK must be absolute" >&2; exit 2; }
export BENCH_LAN_PORT=${BENCH_LAN_PORT:-47851}
guest=/home/bench/core-pgo
unit=litek8s-core-pgo
nodes=(pgo1 pgo2 pgo3)
topologies=(shim worker follower single leader)

for vm in "${nodes[@]}"; do
    attached="BENCH_HOST_$vm"
    if [[ -n ${!attached:-} || -f "$BENCH_WORK/vms/$vm/target" ]]; then
        echo "The PGO harness requires disposable local VMs." >&2
        exit 2
    fi
done

r() { "$vm_tool" ssh "$@"; }
ip_of() { echo "192.168.77.$((51 + ${1#pgo}))"; }
port_of() { echo "$((22441 + ${1#pgo}))"; }
log() { echo "pgo: $*" >&2; }

up() {
    local vm data_disk=${BENCH_DATA_DISK:-$BUNDLED_VM_DATA_DISK}
    local -a guests=("${nodes[@]}")
    case "${1:-all}" in
        all) ;;
        single) guests=(pgo1) ;;
        *) echo "up expects single or all" >&2; return 2 ;;
    esac
    "$vm_tool" key >/dev/null
    for vm in "${guests[@]}"; do
        BENCH_DISK="${BENCH_DISK:-$BUNDLED_VM_DISK}" BENCH_DATA_DISK="$data_disk" \
            "$vm_tool" up "$vm" "$(port_of "$vm")" "${PGO_VM_MEM:-$BUNDLED_VM_MEM_MIB}" \
            "${PGO_VM_CPUS:-$BUNDLED_VM_CPUS}" "$(ip_of "$vm")"
        if [[ $data_disk != none ]]; then
            r "$vm" "sudo install -d -o bench -g bench /var/lib/litek8s/core-pgo &&
                ln -sfnT /var/lib/litek8s/core-pgo '$guest'"
        fi
        r "$vm" "mkdir -p '$guest' && command -v crun >/dev/null && command -v iptables >/dev/null" ||
            r "$vm" 'sudo apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq crun iptables'
        r "$vm" "cd '$guest' && bash -s -- '$(ip_of "$vm")'" <<'SH'
set -euo pipefail
ip=$1
# bench/vm.sh gives the LAN NIC a MAC derived from its IPv4 address.
printf -v mac '52:54:00:77:4d:%02x' "${ip##*.}"
iface=$(ip -o link | awk -v mac="$mac" '$0 ~ mac {sub(/:$/, "", $2); print $2}')
test -n "$iface"
sudo ip link set "$iface" up
sudo ip address replace "$ip/24" dev "$iface"
# Give the API server the guest's DNS port on every interface. Older
# releases advertise the bridge address to local Pods and the LAN address
# to remote agents, so both addresses need to answer.
if systemctl is-active --quiet systemd-resolved; then
    guest_name=$(hostname)
    if ! getent -s files hosts "$guest_name" >/dev/null; then
        printf '127.0.1.1 %s\n' "$guest_name" | sudo tee -a /etc/hosts >/dev/null
    fi
    sudo install -d -m 0755 /etc/systemd/resolved.conf.d
    printf '[Resolve]\nDNSStubListener=no\n' |
        sudo tee /etc/systemd/resolved.conf.d/litek8s-bench.conf >/dev/null
    if [[ $(readlink -f /etc/resolv.conf) == /run/systemd/resolve/stub-resolv.conf ]]; then
        sudo ln -sfn /run/systemd/resolve/resolv.conf /etc/resolv.conf
    fi
    sudo systemctl restart systemd-resolved
fi
if [[ ! -x kubectl ]]; then
    case "$(uname -m)" in aarch64) arch=arm64 ;; x86_64) arch=amd64 ;; *) exit 2 ;; esac
    url=https://dl.k8s.io/release/v1.33.13/bin/linux/$arch/kubectl
    curl --retry 3 -fsSLo kubectl.tmp "$url"
    printf '%s  kubectl.tmp\n' "$(curl --retry 3 -fsSL "$url.sha256")" | sha256sum --check
    chmod +x kubectl.tmp
    mv kubectl.tmp kubectl
fi
SH
    done
}

stop() {
    for vm in "${active[@]}"; do
        r "$vm" "sudo systemctl stop '$unit' 2>/dev/null || true" || true
    done
}

prepare_lan() {
    if [[ ${BENCH_LAN_MCAST:-0} != 1 ]]; then
        "$vm_tool" lanhub-start
    fi
    # Send from the server first so a new switch learns its port.
    r pgo1 "ping -q -c 2 -W 1 '$(ip_of pgo2)' >/dev/null" || true
    for vm in "${active[@]:1}"; do
        if ! r "$vm" "ping -q -c 2 -W 1 '$(ip_of pgo1)' >/dev/null"; then
            log "$vm cannot reach pgo1 on the private LAN"
            return 1
        fi
    done
}

reset_pod_links() {
    for vm in "${active[@]}"; do
        # A VM may get a different Pod CIDR in the next topology.
        # shellcheck disable=SC2016
        r "$vm" 'set -e; for link in litek8s0 litek8s-wg; do
            if ip link show "$link" >/dev/null 2>&1; then sudo ip link delete "$link"; fi
        done'
    done
}

wait_for_netns_cleanup() {
    for vm in "${active[@]}"; do
        # The loop runs inside the guest.
        # shellcheck disable=SC2016
        r "$vm" 'for _ in $(seq 1 30); do
            if ! sudo sh -c "ls /run/netns/litek8s-* >/dev/null 2>&1"; then exit 0; fi
            sleep 1
        done
        echo "Pod network namespaces remain after cleanup" >&2
        exit 1'
    done
}

start_node() {
    local vm=$1
    r "$vm" "bash -s -- '$case_dir' '$guest' '$unit' '$vm' '$(ip_of "$vm")' '$topology' '$stage' '$measured'" <<'SH'
set -euo pipefail
dir=$1 guest=$2 unit=$3 vm=$4 ip=$5 topology=$6 stage=$7 measured=$8
if ! df -P "$dir" | awk 'NR == 2 { sub(/%/, "", $5); exit !($5 + 0 < 80) }'; then
    echo "$vm needs disk headroom to keep the workload image cached" >&2
    exit 1
fi
args=(apiserver --listen=0.0.0.0:6443 --cluster-dns=0.0.0.0:53 --data-dir="$dir/api" --kubeconfig="$dir/kubeconfig")
join_env=
if [[ "$topology:$vm" == worker:pgo2 ]]; then
    args=(agent --join=https://192.168.77.52:6443)
elif [[ "$topology" == leader || "$topology" == follower ]]; then
    if [[ "$vm" == pgo1 ]]; then
        args+=(--cluster-init)
    else
        args+=(--server=https://192.168.77.52:6443)
    fi
fi
if [[ "$vm" != pgo1 ]]; then
    join_env="EnvironmentFile=$dir/join.env"
fi
profile=
if [[ "$stage" == train && "$vm" == "$measured" ]]; then
    mkdir "$dir/raw"
    if [[ "$topology" == shim ]]; then
        # The launcher and detached shim inherit the same filename across fork.
        # LLVM's online merge keeps both processes' counters in that file.
        profile="Environment=LLVM_PROFILE_FILE=$dir/raw/shim-%%p-%%m.profraw"
    else
        profile="Environment=LLVM_PROFILE_FILE=$dir/raw/$topology-%%p.profraw"
    fi
fi
sudo tee "/etc/systemd/system/$unit.service" >/dev/null <<UNIT
[Service]
Environment=LITEK8S_HOME=$dir/home
$join_env
$profile
ExecStart=$dir/litek8s ${args[*]} --runtime=crun --node-name=$vm --node-ip=$ip --node-dir=$dir/node
Delegate=yes
KillMode=process
UNIT
sudo systemctl daemon-reload
sudo systemctl start "$unit"
if [[ "${args[0]}" == agent ]]; then
    # The workload waits for the worker Node's Ready condition.
    exit 0
fi
polls=120
poll_interval=1
if [[ "$stage" =~ ^(base|head)$ ]]; then
    polls=600
    poll_interval=0.2
fi
for _ in $(seq 1 "$polls"); do
    if [[ -f "$dir/kubeconfig" ]]; then
        sudo install -m 0600 -o bench -g bench "$dir/kubeconfig" "$dir/client.kubeconfig"
        if "$guest/kubectl" --kubeconfig="$dir/client.kubeconfig" --request-timeout=1s get --raw /readyz >/dev/null 2>&1; then
            if [[ "$topology" == single && "$stage" =~ ^(base|head)$ ]]; then
                api=$(python3 -c 'import time; print(time.monotonic_ns() // 1000)')
                started=$(systemctl show "$unit" -p ExecMainStartTimestampMonotonic --value)
                for _ in $(seq 1 600); do
                    if [[ $("$guest/kubectl" --kubeconfig="$dir/client.kubeconfig" --request-timeout=1s get node "$vm" -o 'jsonpath={.status.conditions[?(@.type=="Ready")].status}' 2>/dev/null) == True ]]; then
                        node=$(python3 -c 'import time; print(time.monotonic_ns() // 1000)')
                        printf '%s %s\n' "$((api - started))" "$((node - started))" >"$dir/startup-us"
                        exit 0
                    fi
                    sleep 0.2
                done
                echo "$vm API is ready but its Node never became Ready" >&2
                exit 1
            fi
            exit 0
        fi
    fi
    sudo systemctl is-active --quiet "$unit" || break
    sleep "$poll_interval"
done
echo "$vm failed to become ready" >&2
exit 1
SH
}

stage_binary() {
    local vm=$1 source=$2 digest path
    digest=$(shasum -a 256 "$source")
    digest=${digest%% *}
    path="$guest/bin/$digest"
    r "$vm" "mkdir -p '$guest/bin'"
    if ! r "$vm" "test -x '$path'"; then
        "$vm_tool" scp "$vm" "$source" "$path.tmp"
        r "$vm" "printf '%s  %s\n' '$digest' '$path.tmp' | sha256sum -c >/dev/null && chmod 0755 '$path.tmp' && mv '$path.tmp' '$path'"
    fi
    r "$vm" "ln -s '$path' '$case_dir/litek8s'"
}

capture_shim_profiles() (
    local vm=$1 main_pid=$2 output=$3 tag=$4 profiles file count=0 pending
    pending=$(mktemp -d "$output/.shim-profiles.XXXXXXXX")
    trap 'rm -rf "$pending"' EXIT
    profiles=$(r "$vm" "sudo find '$case_dir/raw' -maxdepth 1 -type f -size +0c -name 'shim-*.profraw' ! -name 'shim-$main_pid-*' -printf '%f\n'")
    while IFS= read -r file; do
        [[ "$file" =~ ^shim-[0-9]+-[0-9]+_[0-9]+\.profraw$ ]] || return 1
        r "$vm" "sudo cat '$case_dir/raw/$file'" </dev/null > "$pending/shim-$tag-${file#shim-}"
        test -s "$pending/shim-$tag-${file#shim-}"
        count=$((count + 1))
    done <<< "$profiles"
    if (( count < 8 )); then
        log "expected at least eight shim profiles, got $count"
        return 1
    fi
    mv "$pending"/*.profraw "$output/raw/"
    log "captured $count shim profiles from $vm"
)

run_case() (
    [[ $# -eq 4 ]] || { echo "usage: $0 run BUILD_DIR STAGE TOPOLOGY TAG" >&2; exit 2; }
    local build stage=$2 topology=$3 tag=$4 vm binary profile_pid profile rc=0
    local measured=pgo1 join_token=join-token
    local -a active=(pgo1)
    [[ $tag =~ ^[a-zA-Z0-9_-]+$ ]] || { echo "Invalid tag" >&2; exit 2; }
    case "$topology" in
        worker) active=(pgo1 pgo2); measured=pgo2; join_token=agent-token ;;
        single|shim) ;;
        leader) active=("${nodes[@]}") ;;
        follower) active=("${nodes[@]}"); measured=pgo2 ;;
        *) echo "Expected shim, worker, follower, single, or leader" >&2; exit 2 ;;
    esac
    case "$stage" in
        warm|stock|train|optimize|optimize-core|optimize-shim|base|head) ;;
        *) echo "Invalid stage" >&2; exit 2 ;;
    esac
    build=$(cd "$1" && pwd)
    local case_dir="$guest/$tag"
    mkdir -p "$build/results" "$build/raw"
    mkdir "$BENCH_WORK/pgo.lock" || { log "another case is running in $BENCH_WORK"; exit 1; }
    trap 'stop; rmdir "$BENCH_WORK/pgo.lock"' EXIT
    log "$tag ($stage, $topology)"
    wait_for_netns_cleanup
    reset_pod_links
    if (( ${#active[@]} > 1 )); then prepare_lan; fi
    for vm in "${active[@]}"; do
        r "$vm" "umask 077; mkdir -p '$guest/images'; mkdir '$case_dir' && mkdir -p '$case_dir/node/crun' && ln -s '$guest/images' '$case_dir/node/crun/images'"
        binary=$stage
        if [[ $stage == warm || ( $stage == train && $vm != "$measured" ) ]]; then
            binary=stock
        fi
        stage_binary "$vm" "$build/$binary"
        if [[ $vm != pgo1 ]]; then
            r pgo1 "sudo awk '{print \"LITEK8S_TOKEN=\" \$0}' '$case_dir/api/$join_token'" |
                r "$vm" "umask 077; cat > '$case_dir/join.env'"
        fi
        start_node "$vm"
    done
    if [[ $topology == worker ]]; then
        r pgo1 "cat '$case_dir/client.kubeconfig'" |
            r "$measured" "umask 077; cat > '$case_dir/client.kubeconfig'"
    fi
    "$vm_tool" scp "$measured" "$here/node/pgo_workload.py" "$case_dir/workload.py"
    profile_pid=$(r "$measured" "systemctl show -p MainPID --value '$unit'")
    r "$measured" "python3 '$case_dir/workload.py' '$case_dir' '$guest/kubectl' '$unit' '$stage' '$topology' '$tag'" |
        tee "$build/results/$tag.tmp" || rc=$?
    if [[ $rc != 0 ]]; then return "$rc"; fi
    wait_for_netns_cleanup
    if [[ "$topology" == shim && "$stage" != warm ]]; then
        # The loop reads the guest's cgroup.
        # shellcheck disable=SC2016
        r "$measured" 'for _ in $(seq 1 30); do
            pids=$(sudo cat /sys/fs/cgroup/litek8s/shims/cgroup.procs) || exit 1
            test -n "$pids" || exit 0
            sleep 1
        done
        echo "Container shims remain after cleanup" >&2
        exit 1'
    fi
    if [[ $stage == train ]]; then
        r "$measured" "sudo systemctl stop '$unit'"
        if [[ "$topology" == shim ]]; then
            capture_shim_profiles "$measured" "$profile_pid" "$build" "$tag"
        else
            profile="$build/raw/$topology-$tag-$profile_pid.profraw"
            r "$measured" "sudo test -s '$case_dir/raw/$topology-$profile_pid.profraw' && sudo cat '$case_dir/raw/$topology-$profile_pid.profraw'" > "$profile.tmp"
            mv "$profile.tmp" "$profile"
            log "captured $topology profile from $measured PID $profile_pid"
        fi
        r "$measured" "sudo rm -rf '$case_dir/raw'"
    fi
    mv "$build/results/$tag.tmp" "$build/results/$tag.json"
)

compare_cases() {
    local build=$1 tag=$2 before=$3 after=$4 topology stage index
    shift 4
    for topology in "$@"; do
        index=0
        for stage in "$before" "$after" "$after" "$before" "$before" "$after"; do
            index=$((index+1))
            run_case "$build" "$stage" "$topology" "$tag-$topology-$index"
        done
    done
}

compare() {
    [[ $# -eq 2 ]] || { echo "usage: $0 compare BUILD_DIR TAG" >&2; exit 2; }
    compare_cases "$1" "$2" stock optimize "${topologies[@]}"
}

pair() {
    [[ $# -eq 2 ]] || { echo "usage: $0 pair BUILD_DIR TAG" >&2; exit 2; }
    compare_cases "$1" "$2" base head single
}

pair_all() {
    [[ $# -eq 2 ]] || { echo "usage: $0 pair-all BUILD_DIR TAG" >&2; exit 2; }
    compare_cases "$1" "$2" base head "${topologies[@]}"
}

compare_shim() {
    [[ $# -eq 2 ]] || { echo "usage: $0 compare-shim BUILD_DIR TAG" >&2; exit 2; }
    compare_cases "$1" "$2" optimize-core optimize shim
}

train() {
    [[ $# -eq 2 ]] || { echo "usage: $0 train BUILD_DIR TAG" >&2; exit 2; }
    local topology
    for topology in "${topologies[@]}"; do
        run_case "$1" train "$topology" "$2-$topology"
    done
}

warm() {
    [[ $# -eq 2 ]] || { echo "usage: $0 warm BUILD_DIR TAG" >&2; exit 2; }
    # Warm every guest under the same co-located server and worker layout.
    # run_case reuses the cached image when a later scenario changes roles.
    run_case "$1" warm leader "$2-leader"
}

case "${1:-}" in
    up) shift; up "$@" ;;
    run) shift; run_case "$@" ;;
    train) shift; train "$@" ;;
    warm) shift; warm "$@" ;;
    compare) shift; compare "$@" ;;
    compare-shim) shift; compare_shim "$@" ;;
    pair) shift; pair "$@" ;;
    pair-all) shift; pair_all "$@" ;;
    down)
        for vm in "${nodes[@]}"; do "$vm_tool" down "$vm"; done
        "$vm_tool" lanhub-stop
        ;;
    *) echo "usage: $0 up [single|all] | run BUILD_DIR STAGE TOPOLOGY TAG | warm BUILD_DIR TAG | train BUILD_DIR TAG | compare BUILD_DIR TAG | compare-shim BUILD_DIR TAG | pair BUILD_DIR TAG | pair-all BUILD_DIR TAG | down" >&2; exit 2 ;;
esac
