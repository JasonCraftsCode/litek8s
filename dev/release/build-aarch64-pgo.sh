#!/usr/bin/env bash
# Rebuild the qualified Linux ARM64 release from its pinned source and LLVM profile.
set -euo pipefail

if [[ $# != 1 || $(uname -s) != Linux || $(uname -m) != aarch64 ]]; then
    echo "Usage on Linux ARM64: $0 OUTPUT_BINARY" >&2
    exit 2
fi

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
pgo="$root/dev/release/pgo-aarch64"
revision=$(cat "$pgo/revision")
# The qualification report is updated after building. The binary embeds the
# report from the archived source so a score update leaves the binary reproducible.
inputs=(
    Cargo.toml Cargo.lock build.rs rust-toolchain.toml .cargo src proto openapi skills
    docs/{agents,auth,clusters,limitations,dev,observability,ha,networking,gpus,registries,crds,ui,litecd}.md
)
if ! git -C "$root" diff --quiet "$revision" -- "${inputs[@]}"; then
    echo "ARM64 release sources changed since PGO qualification at $revision. Refresh the profile and qualification." >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work"/{source,results,target}
git -C "$root" archive "$revision" | tar -x -C "$work/source"
gzip -dc "$pgo/kubernetes.profdata.gz" >"$work/results/kubernetes.profdata"
(cd "$work/results" && sha256sum -c "$pgo/profile.sha256")

image=docker.io/library/rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26
docker run --rm -v "$work/source:/work:ro" -v "$work/results:/results:ro" -v "$work/target:/cache" -w /work \
    -e CARGO_TARGET_DIR=/cache/pgo-musl -e CARGO_BUILD_JOBS=7 -e CARGO_PROFILE_RELEASE_STRIP=symbols \
    -e BUILD_UID="$(id -u)" -e BUILD_GID="$(id -g)" \
    -e LITEK8S_RELEASE=1 -e LITEK8S_GIT_COMMIT="$revision" \
    -e RUSTFLAGS=-Cprofile-use=/results/kubernetes.profdata \
    "$image" sh -ec '
        trap "chown -R $BUILD_UID:$BUILD_GID /cache" EXIT
        apk add -q musl-dev gcc g++ make perl bash python3 >/dev/null
        cargo build --release --locked --bin litek8s --target aarch64-unknown-linux-musl
    '
built="$work/target/pgo-musl/aarch64-unknown-linux-musl/release"
(cd "$built" && sha256sum -c "$pgo/binary.sha256")
install -D -m 0755 "$built/litek8s" "$1"
