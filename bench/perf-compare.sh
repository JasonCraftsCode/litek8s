#!/usr/bin/env bash
# Compare the API server's speed of this checkout with a base commit, on this
# machine: bench/perf-baseline.json comes from another machine, so a pull
# request is measured against its base on the same runner, in the same job.
#
#   bench/perf-compare.sh [--pairs N] [BASE_REF]      (default base: main)
#
# The base is checked out in a git worktree and runs its own
# `dev/cargo bench --bench api_load -- --save-baseline` into a temporary file
# (PERF_BASELINE); this checkout then runs against that file and fails on a
# regression beyond PERF_TOLERANCE. Runners are noisy, so a regression is
# measured again (base, then this checkout) and the job fails only when the
# same scenario regressed in every attempt.
# With --pairs N (N >= 3), run all N pairs and save measurements and a report
# under PERF_WORK. The regression check still uses the intersection of pairs.
# Both builds share CARGO_TARGET_DIR, so dependencies compile once.
#
# Env: PERF_TOLERANCE=0.20 PERF_ATTEMPTS=2, the api_load knobs (PERF_SECS,
# PERF_RUNS, PERF_CONC, ...), PERF_WORK=<dir> (default: a temporary one).
# Exit: 0 no persistent regression, 1 persistent regression. Failed benchmarks
# exit nonzero. An unsupported base is skipped when --pairs is absent.
# In GitHub Actions the tables go to the job summary.
set -euo pipefail

usage() { echo "Usage: $0 [--pairs N] [BASE_REF] (N >= 3, default base: main)"; }

PAIRS=""
case "${1:-}" in
  -h|--help) usage; exit 0 ;;
  --pairs)
    PAIRS="${2:-}"
    if ! [[ "$PAIRS" =~ ^([3-9]|[1-9][0-9]+)$ ]]; then
      usage >&2
      exit 2
    fi
    shift 2
    ;;
esac
if [ "$#" -gt 1 ] || [[ "${1:-}" == -* ]]; then
  usage >&2
  exit 2
fi

ROOT="$(git rev-parse --show-toplevel)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cargo="$ROOT/dev/cargo"
BASE_REF="${1:-main}"
WORK="${PERF_WORK:-$(mktemp -d)}"
mkdir -p "$WORK"
WORK="$(cd "$WORK" && pwd -P)"
if [ -n "$PAIRS" ]; then
  command -v python3 >/dev/null || { echo "perf-compare: --pairs requires python3" >&2; exit 1; }
  if [ -n "${PERF_WORK:-}" ]; then
    WORK="$(mktemp -d "$WORK/api-pairs.XXXXXX")"
  fi
  echo "perf-compare: saving $PAIRS pairs to $WORK"
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
export PERF_TOLERANCE="${PERF_TOLERANCE:-0.20}"
export PERF_BASELINE="$WORK/base.json"
ATTEMPTS="${PAIRS:-${PERF_ATTEMPTS:-2}}"
BASE="$WORK/base"

summary() {
  [ -n "${GITHUB_STEP_SUMMARY:-}" ] && printf '%s\n' "$@" >>"$GITHUB_STEP_SUMMARY"
  return 0
}

run_bench() (
  cd "$1" || exit
  side="$2"
  output="$WORK/$side-$3.txt"
  shift 3
  if [ -n "$PAIRS" ]; then
    "$WORK/api-load-$side" --bench "$@" 2>&1 | tee "$output"
  else
    if [ "$#" -gt 0 ]; then
      "$cargo" bench --bench api_load -- "$@" >"$output"
    else
      "$cargo" bench --bench api_load >"$output"
    fi
  fi
)

build_bench() (
  cd "$1" || exit
  side="$2"
  log="$WORK/build-$side.jsonl"
  # The benchmark writes next to its compile-time manifest. Include the
  # checkout path in its compiler arguments so Cargo can share dependencies
  # without reusing a benchmark compiled in the other checkout.
  "$cargo" rustc --profile bench --bench api_load --message-format=json -- \
    "--remap-path-prefix=$PWD=$PWD" >"$log"
  executable="$(python3 - "$log" <<'PY'
import json
import sys

with open(sys.argv[1]) as log:
    artifacts = []
    for line in log:
        event = json.loads(line)
        if event["reason"] == "compiler-artifact" and event["executable"]:
            target = event["target"]
            if target["name"] == "api_load" and "bench" in target["kind"]:
                artifacts.append(event["executable"])
if len(artifacts) != 1:
    sys.exit(f"Expected one api_load benchmark executable, found {artifacts}")
print(artifacts[0])
PY
)"
  cp "$executable" "$WORK/api-load-$side"
)

tool_versions() (
  cd "$2"
  printf '%s_cargo=%s\n' "$1" "$(cargo --version || echo unavailable)"
  printf '%s_rustc=%s\n' "$1" "$("${RUSTC:-rustc}" --version || echo unavailable)"
)

cleanup() { git -C "$ROOT" worktree remove --force "$BASE" >/dev/null 2>&1 || true; }
trap cleanup EXIT
cleanup
git -C "$ROOT" worktree add --detach "$BASE" "$BASE_REF" >/dev/null
base_sha="$(git -C "$BASE" rev-parse --short HEAD)"
head_sha="$(git -C "$ROOT" rev-parse --short HEAD)"

# A base from before the comparison existed has nothing to measure.
if ! grep -q PERF_BASELINE "$BASE/benches/api_load.rs" 2>/dev/null; then
  echo "perf-compare: $BASE_REF ($base_sha) has no comparable benches/api_load.rs; nothing to compare"
  summary "### API server speed" "" "Base \`$base_sha\` has no comparable benchmark: nothing to compare."
  if [ -n "$PAIRS" ]; then
    exit 1
  fi
  exit 0
fi

if [ -n "$PAIRS" ]; then
  head_dirty=no
  if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
    head_dirty=yes
  fi
  {
    printf '%s\n' "base_ref=$BASE_REF" "base_sha=$(git -C "$BASE" rev-parse HEAD)" \
      "head_sha=$(git -C "$ROOT" rev-parse HEAD)" "head_dirty=$head_dirty" \
      "host=$(uname -srm)" "pairs=$PAIRS" "CARGO_TARGET_DIR=$CARGO_TARGET_DIR" \
      "target=$("$cargo" --print-target)" \
      "PERF_SECS=${PERF_SECS-3}" "PERF_RUNS=${PERF_RUNS-3}" "PERF_CONC=${PERF_CONC-32}" \
      "PERF_OBJECTS=${PERF_OBJECTS-1000}" "PERF_REPLICAS=${PERF_REPLICAS-100}" \
      "PERF_MEMORY=${PERF_MEMORY-0}" "PERF_TOLERANCE=$PERF_TOLERANCE" \
      'build_command=dev/cargo rustc --profile bench --bench api_load --message-format=json -- --remap-path-prefix=CHECKOUT=CHECKOUT' \
      'base_command=api-load-base --bench --save-baseline' \
      'head_command=api-load-head --bench'
    tool_versions base "$BASE"
    tool_versions head "$ROOT"
  } >"$WORK/metadata.txt"
fi

echo "perf-compare: building $BASE_REF ($base_sha) and this checkout ($head_sha)"
if [ -n "$PAIRS" ]; then
  build_bench "$BASE" base
  build_bench "$ROOT" head
else
  (cd "$BASE" && "$cargo" bench --bench api_load --no-run)
  (cd "$ROOT" && "$cargo" bench --bench api_load --no-run)
fi

summary "### API server speed: \`$head_sha\` vs base \`$base_sha\`" ""
for attempt in $(seq 1 "$ATTEMPTS"); do
  echo "perf-compare: attempt $attempt/$ATTEMPTS: base $base_sha"
  if [ -n "$PAIRS" ]; then
    PERF_BASELINE="$WORK/base-$attempt.json"
  fi
  rm -f "$PERF_BASELINE"
  run_bench "$BASE" base "$attempt" --save-baseline
  if [ -n "$PAIRS" ]; then
    python3 "$SCRIPT_DIR/perf-report.py" --validate "$PERF_BASELINE"
  fi
  echo "perf-compare: attempt $attempt/$ATTEMPTS: this checkout $head_sha"
  regressions="$WORK/regressed-$attempt"
  rm -f "$regressions"
  status=0
  PERF_REGRESSIONS="$regressions" run_bench "$ROOT" head "$attempt" || status=$?
  if [ -z "$PAIRS" ]; then
    cat "$WORK/head-$attempt.txt"
  fi
  summary "Attempt $attempt:" '```' "$(cat "$WORK/head-$attempt.txt")" '```'
  if [ ! -f "$regressions" ]; then
    echo "perf-compare: api_load failed (exit $status) before comparing"
    exit 1
  fi
  if [ -n "$PAIRS" ]; then
    # api_load writes latest.json in its checkout before reporting regressions.
    cp "$ROOT/target/perf/latest.json" "$WORK/head-$attempt.json"
  fi
  # Only scenarios that regressed in every attempt so far still count.
  if [ "$attempt" -eq 1 ]; then
    sort -u "$regressions" >"$WORK/still"
  else
    sort -u "$regressions" | comm -12 "$WORK/still" - >"$WORK/still.new"
    mv "$WORK/still.new" "$WORK/still"
  fi
  if [ -s "$WORK/still" ]; then
    echo "perf-compare: attempt $attempt: still regressed: $(tr '\n' ' ' <"$WORK/still")"
  elif [ -z "$PAIRS" ]; then
    break
  fi
done

if [ -n "$PAIRS" ]; then
  report="$(python3 "$SCRIPT_DIR/perf-report.py" "$WORK" "$PAIRS")" || exit 1
  printf '%s\n' "$report" | tee "$WORK/report.md"
  summary "$report"
fi
if [ -f "$WORK/still" ] && [ ! -s "$WORK/still" ]; then
  echo "perf-compare: no scenario regressed in every attempt (tolerance $(awk "BEGIN{print $PERF_TOLERANCE*100}") %)"
  summary "No scenario regressed in every attempt."
  exit 0
fi
summary "**Regressed in all $ATTEMPTS attempts: $(tr '\n' ' ' <"$WORK/still")**"
exit 1
