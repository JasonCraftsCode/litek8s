#!/usr/bin/env bash
# Provision a disposable three-node cluster for the Spec 12 workflow corpus.
# BENCH_WORK is dedicated to this cluster. Only the restart hook uses KUBECONFIG.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
vm="$here/vm.sh"
: "${BENCH_WORK:?Set BENCH_WORK to a dedicated scratch directory}"
[[ "$BENCH_WORK" == /* ]] || { echo "BENCH_WORK must be absolute" >&2; exit 2; }
export BENCH_WORK
work="$BENCH_WORK"
port=${SPEC12_API_PORT:-26453}
ssh_base=${SPEC12_SSH_BASE:-2450}
export BENCH_LAN_PORT=${BENCH_LAN_PORT:-47860}
state="$work/spec12-profile"
config="$work/spec12.kubeconfig"
socket="$work/spec12-tunnel.sock"
guest=/var/lib/spec12

r() { "$vm" ssh "$@"; }
node_ip() { echo "192.168.77.$((80 + $1))"; }
server_ip=$(node_ip 1)

for name in lk1 lk2 lk3; do
    attached="BENCH_HOST_$name"
    if [[ -n ${!attached:-} || -f "$work/vms/$name/target" ]]; then
        echo "Spec 12 requires disposable local VMs" >&2
        exit 2
    fi
done

stop_tunnel() {
    if [[ -S "$socket" ]]; then
        ssh -S "$socket" -O exit bench@127.0.0.1 >/dev/null 2>&1 || true
    fi
}

boot() {
    "$vm" up "lk$1" "$((ssh_base + $1))" "${SPEC12_VM_MEM:-3072}" "${SPEC12_VM_CPUS:-2}" "$(node_ip "$1")"
    r "lk$1" "bash -s -- '$(node_ip "$1")'" <<'SH'
set -euo pipefail
ip=$1
printf -v mac '52:54:00:77:4d:%02x' "${ip##*.}"
iface=$(ip -o link | awk -v mac="$mac" '$0 ~ mac {sub(/:$/, "", $2); print $2}')
test -n "$iface"
sudo ip link set "$iface" up
sudo ip address replace "$ip/24" dev "$iface"
SH
}

wait_pair() {
    local failed=0
    wait "$1" || failed=$?
    wait "$2" || failed=$?
    return "$failed"
}

start_node() {
    local i=$1 name="lk$1" ip unit binary args kubeconfig token_dir
    ip=$(node_ip "$i")
    unit=spec12-kube
    if [[ "$profile" == bundled ]]; then
        binary="$LITEK8S_BIN"
        r "$name" 'command -v crun >/dev/null && command -v iptables >/dev/null ||
            { sudo apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq crun iptables; }'
        kubeconfig="$guest/kubeconfig"
        token_dir="$guest/api"
        if [[ "$i" == 1 ]]; then
            args="apiserver --listen=0.0.0.0:6443 --cluster-dns=$ip:53 --data-dir=$guest/api --kubeconfig=$kubeconfig ${SPEC12_BUNDLED_OPTIONS:-}"
        else
            args="agent --join=https://$server_ip:6443"
        fi
        args+=" --runtime=crun --node-name=$name --node-ip=$ip --node-dir=$guest/node"
    else
        binary="$SPEC12_K3S_BIN"
        kubeconfig="$guest/kubeconfig"
        token_dir="$guest/data/server"
        local iface
        iface=$(r "$name" "ip -o -4 addr show | awk '\$4 == \"$ip/24\" {print \$2}'")
        [[ -n "$iface" ]]
        if [[ "$i" == 1 ]]; then
            args="server --advertise-address=$ip --disable=traefik,servicelb --write-kubeconfig=$kubeconfig"
        else
            args="agent --server=https://$server_ip:6443"
        fi
        args+=" --node-name=$name --node-ip=$ip --flannel-iface=$iface --data-dir=$guest/data"
    fi

    "$vm" scp "$name" "$binary" /tmp/spec12-kube
    r "$name" "sudo install -d -m 0700 '$guest' && sudo install -m 0755 /tmp/spec12-kube '$guest/kube' && rm /tmp/spec12-kube"
    if [[ "$profile" == reference ]]; then
        r "$name" "sudo '$guest/kube' --version | head -1 | grep -F ' v1.33.13+k3s1 '"
    fi
    local env_file=""
    if [[ "$i" != 1 ]]; then
        local token_key=LITEK8S_TOKEN token_path="$token_dir/join-token"
        if [[ "$profile" == reference ]]; then token_key=K3S_TOKEN; token_path="$token_dir/node-token"; fi
        r lk1 "sudo awk '{print \"$token_key=\" \$0}' '$token_path'" |
            r "$name" "sudo sh -c 'umask 077; cat > $guest/join.env'"
        env_file="EnvironmentFile=$guest/join.env"
    fi
    cat <<UNIT | r "$name" "sudo tee /etc/systemd/system/$unit.service >/dev/null && sudo systemctl daemon-reload && sudo systemctl start --no-block '$unit'"
[Service]
Environment=LITEK8S_HOME=$guest/home
$env_file
ExecStart=$guest/kube $args
Delegate=yes
KillMode=process
UNIT
    if [[ "$i" == 1 ]]; then
        for _ in $(seq 1 120); do
            if r "$name" "sudo test -s '$kubeconfig' && sudo test -d '$token_dir'"; then break; fi
            sleep 1
        done
        r "$name" "sudo cat '$kubeconfig'" |
            sed -E "s#server: https?://[^/[:space:]]+:6443#server: https://127.0.0.1:$port#" >"$config"
        ssh -i "$("$vm" key)" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
            -o ExitOnForwardFailure=yes -o LogLevel=ERROR -p "$((ssh_base + 1))" \
            -M -S "$socket" -fNT -L "127.0.0.1:$port:127.0.0.1:6443" bench@127.0.0.1
    fi
}

up() {
    profile=${1:-}
    case "$profile" in
        bundled) [[ -x "${LITEK8S_BIN:-}" ]] || { echo "set LITEK8S_BIN to the Linux binary" >&2; return 2; } ;;
        reference) [[ -x "${SPEC12_K3S_BIN:-}" ]] || { echo "set SPEC12_K3S_BIN to the pinned Linux k3s binary" >&2; return 2; } ;;
        *) return 2 ;;
    esac
    mkdir -p "$work"
    if ! (set -o noclobber; printf '%s\n' "$profile" >"$state"); then
        echo "use a fresh BENCH_WORK or run down for this cluster first" >&2
        return 2
    fi
    boot 1
    boot 2 & local boot2=$!
    boot 3 & local boot3=$!
    wait_pair "$boot2" "$boot3"
    for name in lk2 lk3; do
        r "$name" "ping -q -c 3 -W 1 '$server_ip' >/dev/null"
    done
    start_node 1
    start_node 2 & local node2=$!
    start_node 3 & local node3=$!
    wait_pair "$node2" "$node3"
    local nodes
    for _ in $(seq 1 120); do
        nodes=$(kubectl --kubeconfig "$config" --request-timeout=3s get nodes --no-headers 2>/dev/null |
            awk '$2 == "Ready" { print $1 }') || true
        if [[ $(wc -w <<<"$nodes" | tr -d ' ') == 3 ]]; then
            kubectl --kubeconfig "$config" get nodes -o wide
            return 0
        fi
        sleep 2
    done
    kubectl --kubeconfig "$config" get nodes -o wide >&2 || true
    return 1
}

restart() {
    [[ -f "$state" && "${KUBECONFIG:-}" -ef "$config" ]] || {
        echo "restart requires this cluster's kubeconfig and BENCH_WORK" >&2; return 2;
    }
    local node
    case "$*" in
        'agent lk2'|'agent lk3') node=$2 ;;
        server) node=lk1 ;;
        *) return 2 ;;
    esac
    # shellcheck disable=SC2016
    r "$node" 'set -eu
        unit=spec12-kube
        before=$(systemctl show "$unit" -p MainPID --value)
        test "$before" -gt 0
        sudo systemctl restart "$unit"
        after=$(systemctl show "$unit" -p MainPID --value)
        test "$after" -gt 0 && test "$before" != "$after"'
}

down() {
    [[ -f "$state" ]] || return 0
    stop_tunnel
    for i in 1 2 3; do "$vm" down "lk$i"; done
    "$vm" lanhub-stop
    rm -f "$state" "$config"
}

case "${1:-}" in
    up) shift; up "$@" ;;
    down) down ;;
    agent|server) restart "$@" ;;
    *) echo "usage: $0 up bundled|reference, down, or restart hook agent NODE|server" >&2; exit 2 ;;
esac
