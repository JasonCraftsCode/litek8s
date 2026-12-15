#!/usr/bin/env bash
# Build a stock, instrumented, or PGO binary on Linux.
set -euo pipefail

[[ $# -eq 2 ]] || { echo "usage: $0 stock|coverage|train|merge|merge-microvm|optimize|optimize-core|optimize-shim|optimize-microvm OUTPUT_DIR" >&2; exit 2; }
[[ $(uname -s) == Linux ]] || { echo "Build and train on the Linux release target under test." >&2; exit 2; }
mode=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
cd "$(dirname "$0")/.."
host=$(rustc -vV | awk '/^host:/ {print $2}')
export CARGO_BUILD_TARGET=${PGO_TARGET:-${CARGO_BUILD_TARGET:-}}
target=$(dev/cargo --print-target)
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$out/target"}
export LITEK8S_RELEASE=1
[[ -z ${CARGO_ENCODED_RUSTFLAGS:-} ]] || { echo "Use RUSTFLAGS consistently across the three builds." >&2; exit 2; }
flags=${RUSTFLAGS:-}

export LITEK8S_SHIM_RUSTFLAGS=$flags LITEK8S_SHIM_PROFILE=off
case "$mode" in
    stock) ;;
    coverage)
        flags+=" --cfg litek8s_pgo_training -Cinstrument-coverage"
        ;;
    train)
        mkdir -p "$out/raw"
        LITEK8S_SHIM_RUSTFLAGS+=" -Cprofile-generate=$out/raw"
        flags+=" --cfg litek8s_pgo_training -Cprofile-generate=$out/raw"
        ;;
    merge|merge-microvm|optimize|optimize-core|optimize-shim|optimize-microvm)
        profdata="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata"
        [[ -x "$profdata" ]] || { echo "Install the matching llvm-tools-preview component." >&2; exit 2; }
        workloads=(worker follower single leader)
        priorities=(4 3 2 1)
        profile=kubernetes.profdata
        if [[ "$mode" == optimize-core ]]; then
            workloads=(worker follower single leader)
            priorities=(4 3 2 1)
            profile=kubernetes-core.profdata
        elif [[ "$mode" == optimize-shim ]]; then
            profile=kubernetes-shim.profdata
        elif [[ "$mode" == *-microvm ]]; then
            [[ $target == x86_64-unknown-linux-musl ]] || { echo "MicroVM guest PGO requires the Linux amd64 musl target." >&2; exit 2; }
            workloads=(microvm worker follower single leader)
            priorities=(9 8 6 4 2)
            profile=kubernetes-microvm.profdata
        fi
        counts=()
        shopt -s nullglob
        if [[ $mode != optimize-core ]]; then
            shims=("$out"/raw/shim-*.profraw)
            (( ${#shims[@]} )) || { echo "Missing standalone shim profiles." >&2; exit 1; }
            "$profdata" merge -o "$out/shim.profdata" "${shims[@]}"
            count=$("$profdata" show --counts "$out/shim.profdata" | awk '/^Total count: / {print $3}')
            [[ $count =~ ^[1-9][0-9]*$ ]] || { echo "Missing shim execution counts." >&2; exit 1; }
            echo "Independent shim PGO: $count counts"
            LITEK8S_SHIM_PROFILE=$out/shim.profdata
        fi
        for workload in "${workloads[@]}"; do
            profiles=("$out"/raw/"$workload"-*.profraw)
            (( ${#profiles[@]} > 0 )) || { echo "Missing $workload profiles in $out/raw." >&2; exit 1; }
            "$profdata" merge -o "$out/$workload.profdata" "${profiles[@]}"
            count=$("$profdata" show --counts "$out/$workload.profdata" | awk '/^Total count: / {print $3}')
            [[ $count =~ ^[1-9][0-9]*$ ]] || { echo "Missing execution counts for $workload." >&2; exit 1; }
            counts+=("$count")
        done
        # Normalize the totals so longer or busier scenarios cannot dominate.
        weight_line=$(python3 - "${priorities[*]}" "${counts[@]}" <<'PY'
from fractions import Fraction
import sys

ratios = [Fraction(int(priority), int(count))
          for priority, count in zip(sys.argv[1].split(), sys.argv[2:], strict=True)]
scale = 10 / min(ratios)
print(*(round(ratio * scale) for ratio in ratios))
PY
        )
        read -r -a weights <<< "$weight_line"
        inputs=()
        for i in "${!workloads[@]}"; do
            workload=${workloads[$i]}
            echo "PGO $workload: ${counts[$i]} counts × ${weights[$i]}"
            inputs+=("--weighted-input=${weights[$i]},$out/$workload.profdata")
        done
        "$profdata" merge -o "$out/$profile" "${inputs[@]}"
        if [[ "$mode" == merge || "$mode" == merge-microvm ]]; then exit 0; fi
        # Cargo fingerprints the profile path in RUSTFLAGS, not the merged
        # file's contents. Use the digest as an input so a retrain recompiles.
        digest=$(sha256sum "$out/$profile")
        mkdir -p "$out/profile-use"
        selected="$out/profile-use/${digest%% *}.profdata"
        if [[ ! -f "$selected" ]]; then
            temporary=$(mktemp "$out/profile-use/.profile.XXXXXXXX")
            trap 'rm -f "$temporary"' EXIT
            cp "$out/$profile" "$temporary"
            mv "$temporary" "$selected"
            trap - EXIT
        fi
        echo "PGO input ${digest%% *} for $mode"
        flags+=" -Cprofile-use=$selected"
        ;;
    *) echo "unknown build mode: $mode" >&2; exit 2 ;;
esac
RUSTFLAGS="$flags" dev/cargo build --release --locked --bin litek8s
install -m 0755 "$CARGO_TARGET_DIR/$target/release/litek8s" "$out/$mode"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/litek8s-shim" "$out/$mode.shim"
