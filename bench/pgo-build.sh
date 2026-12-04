#!/usr/bin/env bash
# Build a stock, instrumented, or PGO binary on Linux.
set -euo pipefail

[[ $# -eq 2 ]] || { echo "usage: $0 stock|coverage|train|merge|optimize|optimize-core|optimize-shim OUTPUT_DIR" >&2; exit 2; }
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

case "$mode" in
    stock) ;;
    coverage)
        flags+=" --cfg litek8s_pgo_training -Cinstrument-coverage"
        ;;
    train)
        mkdir -p "$out/raw"
        flags+=" --cfg litek8s_pgo_training -Cprofile-generate=$out/raw"
        ;;
    merge|optimize|optimize-core|optimize-shim)
        profdata="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata"
        [[ -x "$profdata" ]] || { echo "Install the matching llvm-tools-preview component." >&2; exit 2; }
        workloads=(shim worker follower single leader)
        priorities=(5 4 3 2 1)
        profile=kubernetes.profdata
        if [[ "$mode" == optimize-core ]]; then
            workloads=(worker follower single leader)
            priorities=(4 3 2 1)
            profile=kubernetes-core.profdata
        elif [[ "$mode" == optimize-shim ]]; then
            profile=kubernetes-shim.profdata
        fi
        counts=()
        shopt -s nullglob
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
        if [[ "$mode" == merge ]]; then exit 0; fi
        flags+=" -Cprofile-use=$out/$profile"
        ;;
    *) echo "unknown build mode: $mode" >&2; exit 2 ;;
esac
RUSTFLAGS="$flags" dev/cargo build --release --locked --bin litek8s
install -m 0755 "$CARGO_TARGET_DIR/$target/release/litek8s" "$out/$mode"
