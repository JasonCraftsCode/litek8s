#!/usr/bin/env bash
# Provision a disposable three-node litek8s cluster for Spec 12 and 13.
# BENCH_WORK is dedicated to this cluster. Only the restart hook uses KUBECONFIG.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
vm="$here/vm.sh"
# shellcheck source=stage-shim.sh
source "$here/stage-shim.sh"
# shellcheck source=spec12-vm-state.sh
source "$here/spec12-vm-state.sh"
# shellcheck source=bundled-vm-defaults.sh
source "$here/bundled-vm-defaults.sh"
: "${BENCH_WORK:?Set BENCH_WORK to a dedicated scratch directory}"
[[ "$BENCH_WORK" == /* ]] || { echo "BENCH_WORK must be absolute" >&2; exit 2; }
export BENCH_WORK
work="$BENCH_WORK"
port=${SPEC12_API_PORT:-26453}
ssh_base=${SPEC12_SSH_BASE:-2450}
export BENCH_LAN_PORT=${BENCH_LAN_PORT:-47860}
config="$work/spec12.kubeconfig"
tunnel_state="$work/spec12-tunnel-dir"
guest=/var/lib/spec12
profile=${SPEC12_PROFILE:-bundled}

r() { "$vm" ssh "$@"; }
node_ip() { echo "192.168.77.$((80 + $1))"; }
server_ip=$(node_ip 1)
pod_cidr() { echo "10.42.$(($1 - 1)).0/24"; }
uses_csi() { [[ $profile == csi || $profile == delegated ]]; }

for name in lk1 lk2 lk3; do
    attached="BENCH_HOST_$name"
    if [[ -n ${!attached:-} || -f "$work/vms/$name/target" ]]; then
        echo "Spec 12 requires disposable local VMs" >&2
        exit 2
    fi
done

boot() {
    local data_disk=${BENCH_DATA_DISK:-$BUNDLED_VM_DATA_DISK}
    local mem=$BUNDLED_VM_MEM_MIB cpus=$BUNDLED_VM_CPUS
    if [[ $profile != bundled ]]; then mem=4096 cpus=2; fi
    BENCH_DISK="${BENCH_DISK:-$BUNDLED_VM_DISK}" BENCH_DATA_DISK="$data_disk" \
        "$vm" up "lk$1" "$((ssh_base + $1))" "${SPEC12_VM_MEM:-$mem}" \
        "${SPEC12_VM_CPUS:-$cpus}" "$(node_ip "$1")"
    r "lk$1" "bash -s -- '$(node_ip "$1")'" <<'SH'
set -euo pipefail
ip=$1
# Keep the fixture paths used by the upgrade and restart checks.
if mountpoint -q /var/lib/litek8s; then
    sudo install -d -m 0700 /var/lib/litek8s/spec12
    sudo ln -sT /var/lib/litek8s/spec12 /var/lib/spec12
fi
printf -v mac '52:54:00:77:4d:%02x' "${ip##*.}"
iface=$(ip -o link | awk -v mac="$mac" '$0 ~ mac {sub(/:$/, "", $2); print $2}')
test -n "$iface"
sudo ip link set "$iface" up
sudo ip address replace "$ip/24" dev "$iface"
SH
}

prepare_containerd() {
    local i=$1 peer name=lk$1 manifest="$here/integrations-network-node.sh"
    r "$name" 'if mountpoint -q /var/lib/litek8s; then
        sudo install -d -m 0755 /var/lib/litek8s/spec12/containerd-fixture &&
        sudo ln -sT /var/lib/litek8s/spec12/containerd-fixture /var/lib/litek8s-external-network-fixture
    fi'
    r "$name" "sudo bash -se -- cri '$(pod_cidr "$i")'" < "$manifest"
    for peer in 1 2 3; do
        if [[ $peer != "$i" ]]; then
            r "$name" "sudo ip route replace '$(pod_cidr "$peer")' via '$(node_ip "$peer")'"
        fi
    done
}

start_node() {
    local i=$1 name="lk$1" ip unit args kubeconfig token_path token_file=join-token
    ip=$(node_ip "$i")
    unit=spec12-kube
    if [[ $profile == containerd || $profile == delegated ]]; then
        prepare_containerd "$i"
    else
        r "$name" 'command -v crun >/dev/null && command -v iptables >/dev/null ||
            { sudo apt-get update -qq && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq crun iptables; }'
    fi
    kubeconfig="$guest/kubeconfig"
    if [[ $profile == etcd || $profile == delegated ]]; then token_file=agent-token; fi
    token_path="$guest/api/$token_file"
    if [[ $i == 1 || ( $profile == bundled && ${SPEC12_BUNDLED_HA:-0} == 1 ) ]]; then
        args="apiserver --listen=0.0.0.0:6443 --cluster-dns=$ip:53 --data-dir=$guest/api --kubeconfig=$kubeconfig ${SPEC12_BUNDLED_OPTIONS:-}"
        if [[ $profile == bundled && ${SPEC12_BUNDLED_HA:-0} == 1 ]]; then
            if [[ $i == 1 ]]; then args+=" --cluster-init"; else args+=" --server=https://$server_ip:6443"; fi
        elif [[ $profile == etcd || $profile == delegated ]]; then
            args+=" --storage-backend=etcd --etcd-prefix=/spec12 --etcd-endpoints=https://$(node_ip 1):2379,https://$(node_ip 2):2379,https://$(node_ip 3):2379"
            args+=" --etcd-ca-file=$guest/etcd/ca.crt --etcd-cert-file=$guest/etcd/client.crt --etcd-key-file=$guest/etcd/client.key"
        fi
    else
        args="agent --join=https://$server_ip:6443 ${SPEC12_BUNDLED_AGENT_OPTIONS:-}"
    fi
    if [[ $profile == containerd || $profile == delegated ]]; then
        args+=" --runtime=cri --pod-network=runtime --policy-provider=none"
        args+=" --cri-endpoint=unix:///run/litek8s-external-network-fixture/containerd.sock"
    else
        args+=" --runtime=crun"
    fi
    # The default path exercises late registration without enable flags.
    # Use explicit settings for a matched pre-policy binary.
    if [[ ${SPEC12_REQUIRE_PLUGINS:-0} == 1 ]]; then
        args+=" --enable-csi --enable-dra --enable-device-plugins"
    elif [[ ${SPEC12_ENABLE_DRA:-0} == 1 ]]; then
        args+=" --enable-dra"
    fi
    if [[ $profile == delegated && $i == 1 ]]; then args+=" --enable-rollout-policy"; fi
    args+=" --node-name=$name --node-ip=$ip --node-dir=$guest/node"

    "$vm" scp "$name" "$LITEK8S_BIN" /tmp/spec12-kube
    r "$name" "sudo install -d -m 0700 '$guest' && sudo install -m 0755 /tmp/spec12-kube '$guest/kube' && rm /tmp/spec12-kube"
    bench_stage_shim "$vm" "$name" "$LITEK8S_BIN" "$guest"
    local env_file=""
    if [[ "$i" != 1 ]]; then
        r lk1 "sudo awk '{print \"LITEK8S_TOKEN=\" \$0}' '$token_path'" |
            r "$name" "sudo sh -c 'umask 077; cat > $guest/join.env'"
        env_file="EnvironmentFile=$guest/join.env"
    fi
    cat <<UNIT | r "$name" "sudo tee /etc/systemd/system/$unit.service >/dev/null && sudo systemctl daemon-reload && sudo systemctl enable --now --no-block '$unit'"
[Unit]
Wants=network-online.target
After=network-online.target

[Service]
Environment=LITEK8S_HOME=$guest/home
$env_file
ExecStart=$guest/kube $args
Delegate=yes
KillMode=process

[Install]
WantedBy=multi-user.target
UNIT
    if [[ "$i" == 1 ]]; then
        for _ in $(seq 1 120); do
            if r "$name" "sudo test -s '$kubeconfig' && sudo test -s '$token_path'"; then break; fi
            sleep 1
        done
        r "$name" "sudo cat '$kubeconfig'" |
            sed -E "s#server: https?://[^/[:space:]]+:6443#server: https://127.0.0.1:$port#" >"$config"
        local tunnel_dir
        # OpenSSH appends a suffix to this path when binding the socket.
        tunnel_dir=$(mktemp -d /tmp/spec12-ssh.XXXXXX)
        printf '%s\n' "$tunnel_dir" >"$tunnel_state"
        ssh -F /dev/null -i "$("$vm" key)" -o BatchMode=yes -o IdentitiesOnly=yes \
            -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
            -o ExitOnForwardFailure=yes -o ConnectTimeout=5 -p "$((ssh_base + 1))" \
            -M -S "$tunnel_dir/tunnel.sock" -fNT -L "127.0.0.1:$port:127.0.0.1:6443" bench@127.0.0.1
    fi
}

rollback_up() {
    local status=$?
    echo "Startup failed; tearing down the bundled cluster" >&2
    down || echo "Cleanup incomplete; run $0 down to retry" >&2
    return "$status"
}

up() {
    [[ -x "${LITEK8S_BIN:-}" ]] || { echo "set LITEK8S_BIN to the Linux binary" >&2; return 2; }
    case "$profile" in
        bundled|etcd|containerd|csi|delegated) ;;
        *) echo 'SPEC12_PROFILE must be bundled, etcd, containerd, csi, or delegated' >&2; return 2 ;;
    esac
    if uses_csi; then command -v jq >/dev/null; fi
    spec12_claim "$work" "$profile"
    trap rollback_up EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    # Finish each guest startup before advancing so rollback cannot race it.
    local i
    for i in 1 2 3; do boot "$i"; done
    for name in lk2 lk3; do
        r "$name" "ping -q -c 3 -W 1 '$server_ip' >/dev/null"
    done
    if [[ $profile == etcd || $profile == delegated ]]; then
        bash "$here/spec12-etcd.sh"
    fi
    for i in 1 2 3; do start_node "$i"; done
    local nodes
    for _ in $(seq 1 120); do
        nodes=$(kubectl --kubeconfig "$config" --request-timeout=3s get nodes --no-headers 2>/dev/null |
            awk '$2 == "Ready" { print $1 }') || true
        if [[ $(wc -w <<<"$nodes" | tr -d ' ') == 3 ]]; then
            if uses_csi; then
                CSI_DRIVER_NODE=lk2 CSI_DRIVER_DATA="$guest/csi-data" \
                    "$here/csi-integration-e2e.sh" "$config" --setup-only
                if [[ ${SPEC12_CSI_DEFAULT:-0} == 1 ]]; then
                    kubectl --kubeconfig "$config" annotate storageclass local-path storageclass.kubernetes.io/is-default-class=false --overwrite
                    kubectl --kubeconfig "$config" annotate storageclass spec11-csi-delete storageclass.kubernetes.io/is-default-class=true --overwrite
                fi
            fi
            spec12_save_uid "$work" "$config"
            kubectl --kubeconfig "$config" get nodes -o wide
            trap - EXIT INT TERM
            return 0
        fi
        sleep 2
    done
    kubectl --kubeconfig "$config" get nodes -o wide >&2 || true
    return 1
}

restart() {
    if ! spec12_litek8s_profile "$work" >/dev/null || [[ ! -f "${KUBECONFIG:-}" ]] ||
        ! spec12_check_uid "$work" "$KUBECONFIG"; then
        echo "restart requires this cluster's kubeconfig and BENCH_WORK" >&2; return 2;
    fi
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
    spec12_litek8s_profile "$work" >/dev/null || return 0
    local i failed=0
    spec12_stop_tunnel "$tunnel_state" || failed=1
    for i in 1 2 3; do "$vm" down "lk$i" || failed=1; done
    "$vm" lanhub-stop || failed=1
    ((failed == 0)) || return "$failed"
    rm -f "$config" "$work/spec12-cluster.uid" "$work/spec12-profile"
}

case "${1:-}" in
    up) up ;;
    down) down ;;
    agent|server) restart "$@" ;;
    *) echo "usage: $0 up, down, or restart hook agent NODE|server" >&2; exit 2 ;;
esac
