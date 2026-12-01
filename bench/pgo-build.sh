#!/usr/bin/env bash
# Build stock, training, or PGO litek8s on Linux from the same checkout/toolchain.
set -euo pipefail

[[ $# -eq 2 ]] || { echo "usage: $0 stock|train|optimize OUTPUT_DIR" >&2; exit 2; }
[[ $(uname -s) == Linux ]] || { echo "Build and train on the Linux release target under test." >&2; exit 2; }
mode=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
cd "$(dirname "$0")/.."
host=$(rustc -vV | awk '/^host:/ {print $2}')
target=${PGO_TARGET:-$host}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$out/target"}
export LITEK8S_RELEASE=1
[[ -z ${CARGO_ENCODED_RUSTFLAGS:-} ]] || { echo "Use RUSTFLAGS consistently across the three builds." >&2; exit 2; }
flags=${RUSTFLAGS:-}

case "$mode" in
    stock) ;;
    train)
        mkdir -p "$out/raw"
        flags+=" --cfg litek8s_pgo_training -Cprofile-generate=$out/raw"
        ;;
    optimize)
        profdata="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata"
        [[ -x "$profdata" ]] || { echo "Install the matching llvm-tools-preview component." >&2; exit 2; }
        workloads=(worker single leader)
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
        # Fit integer multipliers to a 3:2:1 ratio of total counts across roles.
        weight_line=$(python3 - "${counts[@]}" <<'PY'
from fractions import Fraction
import sys

ratios = [Fraction(priority, int(count)) for priority, count in zip((3, 2, 1), sys.argv[1:])]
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
        "$profdata" merge -o "$out/kubernetes.profdata" "${inputs[@]}"
        flags+=" -Cprofile-use=$out/kubernetes.profdata"
        ;;
    *) echo "unknown build mode: $mode" >&2; exit 2 ;;
esac
RUSTFLAGS="$flags" cargo build --release --locked --bin litek8s --target "$target"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/litek8s" "$out/$mode"
