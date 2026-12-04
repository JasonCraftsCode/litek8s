# shellcheck shell=bash
# Shared scratch-directory ownership for the bundled and upstream fixtures.

spec12_claim() {
    local work=$1 profile=$2 entry
    mkdir -p "$work" || return
    for entry in "$work"/vms/* "$work"/lanhub-*.pid "$work"/spec12-profile \
        "$work"/spec12-cluster.uid "$work"/spec12-upstream \
        "$work"/spec12.kubeconfig "$work"/spec12-tunnel.sock "$work"/spec12-tunnel-dir; do
        if [[ -e "$entry" || -L "$entry" ]]; then
            echo "Fixture state exists at $entry. Use a fresh BENCH_WORK." >&2
            return 1
        fi
    done
    (set -o noclobber; printf '%s\n' "$profile" > "$work/spec12-profile")
}

spec12_owns() {
    local marker="$1/spec12-profile"
    [[ -f "$marker" && ! -L "$marker" && "$(cat "$marker")" == "$2" ]]
}

spec12_litek8s_profile() {
    local profile
    for profile in bundled etcd containerd csi delegated; do
        if spec12_owns "$1" "$profile"; then
            printf '%s\n' "$profile"
            return 0
        fi
    done
    return 1
}

spec12_cluster_uid() {
    kubectl --kubeconfig "$1" --request-timeout=5s get namespace kube-system -o 'jsonpath={.metadata.uid}'
}

spec12_save_uid() {
    local uid
    uid=$(spec12_cluster_uid "$2") || return
    [[ -n "$uid" ]] || return 1
    printf '%s\n' "$uid" > "$1/spec12-cluster.uid"
}

spec12_check_uid() {
    local expected actual
    [[ -s "$1/spec12-cluster.uid" ]] || return 1
    expected=$(cat "$1/spec12-cluster.uid") || return
    actual=$(spec12_cluster_uid "$2") || return
    [[ -n "$expected" && "$actual" == "$expected" ]]
}

spec12_stop_tunnel() {
    local state=$1 dir socket
    [[ -f "$state" ]] || return 0
    dir=$(cat "$state") || return
    [[ "$dir" =~ ^/tmp/spec12-ssh\.[A-Za-z0-9]{6}$ && ! -L "$dir" ]] || return 1
    socket="$dir/tunnel.sock"
    if [[ -S "$socket" ]]; then
        if ! ssh -F /dev/null -S "$socket" -O exit bench@127.0.0.1 >/dev/null 2>&1; then
            # Only discard a socket that has no listening master.
            python3 - "$socket" <<'PY' || return
import errno
import socket
import sys

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
    client.settimeout(1)
    try:
        client.connect(sys.argv[1])
    except OSError as error:
        sys.exit(error.errno not in (errno.ENOENT, errno.ECONNREFUSED))
sys.exit(1)
PY
        fi
        rm -f "$socket" || return
    fi
    if [[ -e "$dir" ]]; then
        rmdir "$dir" || return
    fi
    rm -f "$state"
}
