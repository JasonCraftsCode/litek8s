#!/usr/bin/env bash
# Build the static (musl) linux/arm64 litek8s that runs as PID 1 of the macOS
# dev VM, in a rust:alpine container. Prints the binary's path.
# Usage: dev/vm/build-guest-binary.sh [cargo build options]
#
# Any Docker API does: OrbStack, Docker Desktop, or litek8s's own
# (DOCKER_HOST=unix://$HOME/.litek8s/docker.sock, docs/develop-without-docker.md).
#   LITEK8S_BUILD_VOLUME=<name>  keep cargo's target dir and registry in that
#       Docker volume instead of target/ in the bind-mounted checkout; only the
#       agent and shim are copied out (to the same paths).
#   CARGO_BUILD_JOBS=<n>         passed to cargo in the container.
#   LITEK8S_RELEASE=1            a release build (`--version` without DEV <commit>).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TARGET_DIR="target/guest-musl-arm64"
args=(--rm --platform linux/arm64 -e CARGO_PROFILE_RELEASE_STRIP=symbols -v "${ROOT}:/work" -w /work)
[[ -n "${CARGO_BUILD_JOBS:-}" ]] && args+=(-e "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}")
[[ -n "${LITEK8S_RELEASE:-}" ]] && args+=(-e "LITEK8S_RELEASE=${LITEK8S_RELEASE}")
# The container has the sources but not the repository (build.rs: DEV <commit>).
COMMIT="${LITEK8S_GIT_COMMIT:-$(git -C "$ROOT" rev-parse --short=12 HEAD 2>/dev/null || true)}"
[[ -n "$COMMIT" ]] && args+=(-e "LITEK8S_GIT_COMMIT=${COMMIT}")
OUT="/work/$TARGET_DIR/release"
mkdir -p "$ROOT/$TARGET_DIR/release"
if [[ -n "${LITEK8S_BUILD_VOLUME:-}" ]]; then
  args+=(-v "${LITEK8S_BUILD_VOLUME}:/cache" -e CARGO_TARGET_DIR=/cache/target -e CARGO_HOME=/cache/cargo-home)
else
  args+=(-e "CARGO_TARGET_DIR=/work/$TARGET_DIR" -e CARGO_HOME=/work/target/guest-cargo-home)
fi
docker run "${args[@]}" "$(cat "$ROOT/dev/release/rust-musl-image")" sh -ec '
  owner=$1 out=$2
  shift 2
  if [ "$CARGO_TARGET_DIR" != /cache/target ]; then
    trap '\''chown -R "$owner" "$out/.." "$CARGO_HOME"'\'' EXIT
  fi
  apk add -q bash musl-dev gcc g++ make perl >/dev/null
  if [ -f "pgo/$(dev/cargo --print-target).profdata" ]; then
    apk add -q python3 >/dev/null
    rustup component add llvm-tools-preview
  fi
  dev/cargo build --release --bin litek8s "$@"
  release="$CARGO_TARGET_DIR/$(dev/cargo --print-target)/release"
  for binary in litek8s litek8s-shim; do
    cp "$release/$binary" "$out/$binary.tmp"
    chown "$owner" "$out/$binary.tmp"
  done
' sh "$(id -u):$(id -g)" "$OUT" "$@" >&2
mv "$ROOT/$TARGET_DIR/release/litek8s-shim.tmp" "$ROOT/$TARGET_DIR/release/litek8s-shim"
mv "$ROOT/$TARGET_DIR/release/litek8s.tmp" "$ROOT/$TARGET_DIR/release/litek8s"
echo "${ROOT}/${TARGET_DIR}/release/litek8s"
