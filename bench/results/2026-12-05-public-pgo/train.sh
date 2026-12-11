#!/usr/bin/env bash
# Capture five Public v0.2.26 PGO roles on disposable ARM64 guests.
set -euo pipefail
results=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$results/../../.." && pwd)
scratch=${1:?absolute path to prepared scratch directory}
fixture_source=${2:?absolute path to the extracted Spec 14 fixture}
stage=${3:-all}
case "$stage" in
    provision|historical|matched|gather|all) ;;
    *) echo "Expected provision, historical, matched, gather or all" >&2; exit 2 ;;
esac
historical="$results/raw/training/historical"
mkdir -p "$historical" "$scratch/roles/raw"
for node in pgo1 pgo2 pgo3 kubecrun lk1 lk2 lk3 lk4 lk5 lk6; do
    attached="BENCH_HOST_$node"
    [[ -z ${!attached:-} ]] || { echo "Training requires fresh disposable guests ($node)." >&2; exit 1; }
done
export LITEK8S_HOME="$scratch/home" BENCH_VM_ARCH=arm64
export PGO_VM_CPUS=1 PGO_VM_MEM=512 BENCH_DISK=8G BENCH_DATA_DISK=8G
export BENCH_WORK="$scratch/historical" BENCH_LAN_PORT=58514
unset BENCH_VM_FUNCTIONAL_TCG BENCH_LAN_MCAST
BENCH_IMAGE_SHA256=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["guest_image_sha256"])' "$results/raw/fixture.json")
export BENCH_IMAGE_SHA256
tag=$(date -u +%Y%m%dT%H%M%SZ)
pgo="$fixture_source/bench/pgo-run.sh"
if [[ "$stage" == provision || "$stage" == all ]]; then
    "$pgo" up </dev/null > "$historical/provision-$tag.log" 2>&1
fi
if [[ "$stage" == provision ]]; then exit; fi
(cd "$scratch/roles" && shasum -a 256 -c "$results/raw/build/training-inputs.sha256")
if [[ "$stage" == historical || "$stage" == all ]]; then
    (
        trap '"$pgo" down </dev/null >> "$historical/teardown.log" 2>&1' EXIT
        for role in shim worker follower; do
            echo "$(date -u +%FT%TZ) training $role"
            for mode in warm train; do
                "$pgo" run "$scratch/roles" "$mode" "$role" "$mode-$role-$tag" </dev/null >> "$historical/roles-$tag.log" 2>&1
            done
            cp "$scratch/roles/results/train-$role-$tag.json" "$historical/"
        done
    )
fi
if [[ "$stage" == matched || "$stage" == all ]]; then
    python3 "$results/../2026-12-04-spec14-leader-pgo/train-matched.py" "$scratch" --results "$results"
fi
if [[ "$stage" == gather || "$stage" == all ]]; then
    (
        cd "$scratch/roles"
        shopt -s nullglob
        for role in shim worker follower single leader; do
            files=(raw/"$role"-*.profraw)
            if [[ "$role" == shim ]]; then (( ${#files[@]} >= 8 )); else (( ${#files[@]} == 1 )); fi
            for profile in "${files[@]}"; do test -s "$profile"; done
        done
        shasum -a 256 raw/*.profraw >"$results/raw/training/profiles.sha256"
        COPYFILE_DISABLE=1 tar czf fresh-profiles.tar.gz.tmp raw/*.profraw
        mv fresh-profiles.tar.gz.tmp fresh-profiles.tar.gz
    )
fi
