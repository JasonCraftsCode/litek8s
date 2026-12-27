#!/usr/bin/env bash
# Build the old API server and an isolated wire client using that release's
# join and frame implementations. No Docker daemon or real cluster required.
set -euo pipefail
cd "$(dirname "$0")/../.."
old=c6e4b89d06515fb1d97d0f2a10d95854c2fca552
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git archive "$old" -- src dev build.rs Cargo.toml Cargo.lock proto openapi skills docs \
  compat/CONFORMANCE.md README.md LICENSE NOTICE THIRD-PARTY.md CONTRIBUTING.md \
  CHANGELOG.md SECURITY.md tests benches examples | tar -xf - -C "$work"
cp bench/release-compatibility/worker.rs "$work/examples/legacy-worker.rs"
# dev/cargo selects an explicit musl target on Linux for both builds.
target_triple=$(dev/cargo --print-target)
old_target="$work/target"
CARGO_TARGET_DIR="$old_target" LITEK8S_RELEASE=1 CARGO_PROFILE_DEV_DEBUG=0 \
  dev/cargo build --locked --manifest-path "$work/Cargo.toml" --bin litek8s --example legacy-worker
dev/cargo build --locked --bin litek8s
target=${CARGO_TARGET_DIR:-target}
if [[ -n $target_triple ]]; then
    target="$target/$target_triple"
    old_target="$old_target/$target_triple"
fi
python3 bench/release-compatibility/drill.py "$old_target/debug" "$target/debug/litek8s"
python3 bench/release-compatibility/recovery.py "$target/debug/litek8s"

# A detached worker can panic during shutdown even if libtest reports that
# every assertion passed. Check the complete output, including late stderr.
log="$work/ha.log"
if ! dev/cargo test --locked --test ha -- --nocapture --color never >"$log" 2>&1; then
    cat "$log" >&2
    exit 1
fi
if grep -q 'panicked at' "$log" ||
    ! grep -Eq '^test result: ok\. [1-9][0-9]+ passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;' "$log" ||
    ! grep -q 'test failover_keeps_acknowledged_writes_and_watches_resume .*ok' "$log"; then
    cat "$log" >&2
    echo 'HA qualification needs the full suite, acknowledged writes and no worker panics.' >&2
    exit 1
fi
grep '^test result:' "$log"
