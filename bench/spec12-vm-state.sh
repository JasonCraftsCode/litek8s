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
