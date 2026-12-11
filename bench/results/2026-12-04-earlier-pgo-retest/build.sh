#!/usr/bin/env bash
# Compile and replay one freshly trained release in the native ARM64 builder.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
key=$1
scratch=$2
builder=$3
fixture_source=$4
results="$here/$key"
original="$here/../2026-12-04-verified-release-resource"
case "$key" in
    pre|spec12|spec13) ;;
    *) exit 2 ;;
esac
receipt="$results/raw/build/$key-refresh"
mkdir -p "$receipt" "$scratch/bin/$key-refresh"
control="$original/raw/build/$key"
revision=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["revision"])' "$control/provenance.json")
source_sha=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_archive_sha256"])' "$control/provenance.json")
source="$repo/target/verified-release-resource/source/$key.tar.gz"
printf '%s  %s\n' "$source_sha" "$source" | shasum -a 256 -c -
(cd "$scratch/roles" && shasum -a 256 -c "$results/raw/training/profiles.sha256")
(
    cd "$scratch/roles/raw"
    shopt -s nullglob
    for role in worker follower single leader; do
        profiles=("$role"-*.profraw)
        [[ ${#profiles[@]} == 1 && -s ${profiles[0]} ]] || { echo "Expected one successful $role capture" >&2; exit 1; }
    done
    profiles=(shim-*.profraw)
    (( ${#profiles[@]} >= 8 )) || { echo "Expected at least eight shim profiles" >&2; exit 1; }
)
tar -czf "$scratch/fresh-profiles.tar.gz" -C "$scratch/roles" raw

builder_vm=pgobuilder
capture_sha=$(shasum -a 256 <"$results/raw/training/profiles.sha256" | cut -c1-16)
# A new profile needs a fresh target directory, since Cargo only fingerprints
# the profile path used by this release recipe.
remote="/home/bench/verified/fresh-$key-$capture_sha"
vm() { BENCH_WORK="$builder" "$repo/bench/vm.sh" "$@"; }
guest() { vm ssh "$builder_vm" "$@"; }
put() { vm scp "$builder_vm" "$1" "$2"; }

vm start "$builder_vm"
stop_builder() {
    local pid
    pid=$(cat "$builder/vms/$builder_vm/qemu.pid")
    guest "sudo sync && sudo systemctl poweroff" >/dev/null 2>&1 || true
    for _ in $(seq 1 45); do
        if ! kill -0 "$pid" 2>/dev/null; then return 0; fi
        sleep 1
    done
    echo "Builder VM did not stop" >&2
    return 1
}
trap stop_builder EXIT
guest "mkdir -p '$remote'/results '$remote'/merge-source '$remote'/evidence"
put "$source" "$remote/source.tar.gz"
put "$scratch/fresh-profiles.tar.gz" "$remote/fresh-profiles.tar.gz"
put "$original/native-pgo.sh" "$remote/native-pgo.sh"
put "$original/pgo-diagnostics.py" "/home/bench/verified/pgo-diagnostics.py"
tar -czf "$scratch/merge-source.tar.gz" -C "$fixture_source" bench/pgo-build.sh dev/cargo
put "$scratch/merge-source.tar.gz" "$remote/merge-source.tar.gz"

guest "bash -s -- '$remote' '$source_sha'" > "$receipt/merge.log" 2>&1 <<'GUEST'
set -euo pipefail
work=$1 source_sha=$2
cd "$work"
printf '%s  source.tar.gz\n' "$source_sha" | sha256sum -c -
tar -xzf merge-source.tar.gz -C merge-source
tar -xzf fresh-profiles.tar.gz -C results
image=docker.io/library/rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26
sudo docker run --rm --platform=linux/arm64 -w /work -e PGO_TARGET=aarch64-unknown-linux-musl \
    -v "$work/merge-source:/work:ro" -v "$work/results:/results" "$image" sh -ec '
    apk add -q bash python3 >/dev/null
    rustup component add llvm-tools-preview
    bash bench/pgo-build.sh merge /results
    sha256sum /results/*.profdata
    '
GUEST
for mode in optimize diagnose; do
    printf '%s %s %s\n' "$(date -u +%FT%TZ)" "$key" "$mode"
    guest "bash '$remote/native-pgo.sh' '$remote' '$revision' historic '$mode'" >"$scratch/$mode-build.log" 2>&1
done
guest "tar -cf - -C '$remote/results' shim.profdata worker.profdata follower.profdata single.profdata leader.profdata kubernetes.profdata" |
    tar -xf - -C "$scratch/roles"
guest "tar -cf - -C '$remote/evidence' ." | tar -xf - -C "$receipt"
for mode in optimize diagnose; do
    mv "$receipt/litek8s-$mode" "$scratch/bin/$key-refresh/"
done
install -m 0555 "$scratch/bin/$key-refresh/litek8s-optimize" "$scratch/bin/$key-refresh/litek8s"
trap - EXIT
stop_builder
