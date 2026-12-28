# shellcheck shell=bash
# Older benchmark baselines contain their own monitor. An explicit override,
# however, must always resolve to a real artifact.
bench_shim_path() {
    local shim="${LITEK8S_SHIM:-$(dirname "$1")/litek8s-shim}"
    if [[ -f "$shim" ]]; then
        printf '%s\n' "$shim"
    elif [[ -n ${LITEK8S_SHIM:-} || -e "$shim" || -L "$shim" ]]; then
        echo "Invalid litek8s shim: $shim" >&2
        return 1
    fi
}

bench_stage_shim() {
    local tool=$1 node=$2 binary=$3 dest=${4:-/usr/local/bin} shim
    shim=$(bench_shim_path "$binary") || return 1
    [[ -n "$shim" ]] || return 0
    "$tool" scp "$node" "$shim" /tmp/litek8s-shim.new &&
        "$tool" ssh "$node" "sudo install -m 0755 /tmp/litek8s-shim.new '$dest/litek8s-shim' && rm /tmp/litek8s-shim.new"
}

bench_package_shim() {
    local shim
    shim=$(bench_shim_path "$1") || return 1
    [[ -n "$shim" ]] || return 0
    install -m 0755 "$shim" "$2/litek8s-shim"
}
