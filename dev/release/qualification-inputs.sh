#!/usr/bin/env bash
# Identify the source and build configuration of a qualified Linux executable.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"
revision=${1:-HEAD}
embedded_docs=(
    compat/CONFORMANCE.md skills
    docs/agents.md docs/auth.md docs/clusters.md docs/limitations.md
    docs/dev.md docs/docker.md docs/observability.md docs/ha.md
    docs/networking.md docs/gpus.md docs/registries.md docs/crds.md
    docs/ui.md docs/litecd.md
)

case ${2:-litek8s} in
    litek8s) inputs=(Cargo.toml Cargo.lock build.rs .cargo src proto openapi shim
        dev/cargo dev/pgo/order.py dev/pgo/coverage dev/pgo/roles dev/pgo/rust-lld dev/release/rust-musl-image .github/workflows/release.yml "${embedded_docs[@]}") ;;
    litek8s-shim) inputs=(Cargo.toml Cargo.lock .cargo shim dev/cargo
        src/kube/agent/crun/{standalone,shim,shim_io,shim_sys,logs,log_policy,log_writer}.rs) ;;
    litek8s-microvm-vmm) inputs=(dev/microvm/build-vmm.sh dev/microvm/vmm) ;;
    *) echo "Unknown qualification binary" >&2; exit 2 ;;
esac
git ls-tree -r "$revision" -- "${inputs[@]}" | shasum -a 256 | cut -d ' ' -f 1
