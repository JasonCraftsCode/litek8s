#!/usr/bin/env bash
# Run from the repository root. Set BENCH_WORK to a private working directory
# containing the pinned Ubuntu image in images/ and set the reviewed inputs.
set -euo pipefail
: "${BENCH_WORK:?isolated benchmark directory}"
: "${GATEWAY:?Agentgateway 1.8.1 Linux ARM64 executable}"
: "${NODE_BIN:?Node 24.21.0 Linux ARM64 executable}"
: "${PI_SDK:?self-contained Pi 1.12.0 SDK directory}"
extra=()
if [[ "${1:-}" == --document ]]; then extra+=(--document); shift; fi
if [[ $# -ne 0 ]]; then echo "usage: replay.sh [--document]" >&2; exit 2; fi
out=$(mktemp -d "$BENCH_WORK/review.XXXXXX")
site=extensions/actors/tests/site
"$site/review_pod_build.sh" "$out/build"
COPYFILE_DISABLE=1 tar --exclude='.bin' --exclude='._*' -C "$PI_SDK" -czf "$out/pi.tgz" .
for harness in rig pi; do
    worker=()
    if [[ "$harness" == pi ]]; then worker=(--node "$NODE_BIN" --pi-sdk "$out/pi.tgz"); fi
    python3 -IB "$site/review_pod_stage.py" "${extra[@]}" --artifacts "$out/build" --gateway "$GATEWAY" \
        --shim "$out/build/litek8s-shim" --archive "$out/$harness.tar" "${worker[@]}"
    "$site/review_pod_run.sh" "$out/$harness.tar" "$out/$harness.json"
done
printf 'Results in %s\n' "$out"
