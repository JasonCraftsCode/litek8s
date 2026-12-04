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

git ls-tree -r "$revision" -- Cargo.toml Cargo.lock build.rs .cargo src proto openapi \
    dev/cargo .github/workflows/release.yml "${embedded_docs[@]}" | shasum -a 256 | cut -d ' ' -f 1
