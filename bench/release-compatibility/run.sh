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
CARGO_TARGET_DIR="$work/target" LITEK8S_RELEASE=1 CARGO_PROFILE_DEV_DEBUG=0 \
  dev/cargo build --locked --manifest-path "$work/Cargo.toml" --bin litek8s --example legacy-worker
dev/cargo build --locked --bin litek8s
target=${CARGO_TARGET_DIR:-target}
if [[ -n $(dev/cargo --print-target) ]]; then target="$target/$(dev/cargo --print-target)"; fi
python3 bench/release-compatibility/drill.py "$work/target/debug" "$target/debug/litek8s"
