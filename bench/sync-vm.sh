#!/usr/bin/env bash
# Copy this checkout's sources into a bench VM and build them there
# (natively with a musl toolchain): bench/sync-vm.sh <vm> [cargo args...]
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"; ROOT="$(cd "$HERE/.." && pwd)"
VM="$1"; shift
WORK="${BENCH_WORK:-$HERE/.work}"
port="$(cat "$WORK/vms/$VM/port")"
rsync -az --delete --exclude target --exclude .git --exclude bench/.work --exclude compat/.work --exclude compat/results \
  -e "ssh -i $WORK/id_ed25519 -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -p $port" \
  "$ROOT/" bench@127.0.0.1:litek8s-src/
cargo_args=()
for arg in "$@"; do
  printf -v quoted '%q' "$arg"
  cargo_args+=("$quoted")
done
"$HERE/vm.sh" ssh "$VM" "cd litek8s-src && export PATH=\"\$HOME/.cargo/bin:\$PATH\" && dev/cargo build --release ${cargo_args[*]} && cp \"target/\$(dev/cargo --print-target)/release/\"{litek8s,litek8s-shim} ~/ && ls -la ~/litek8s*"
