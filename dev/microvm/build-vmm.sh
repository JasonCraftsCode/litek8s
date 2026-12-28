#!/usr/bin/env bash
# Build the bundled Linux amd64 launcher in Kata's original locked workspace.
# Use a Linux build environment with a musl toolchain and CMake.
# Usage: dev/microvm/build-vmm.sh <output> [<local Kata Git repository>]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
revision=f9cbda4d235b345340bf461e4aaba8c89e841d8d
repository=${2:-https://github.com/kata-containers/kata-containers.git}
target=x86_64-unknown-linux-musl
output=${1:?usage: build-vmm.sh OUTPUT [KATA_REPOSITORY]}
mkdir -p "$(dirname "$output")"
output=$(cd "$(dirname "$output")" && pwd)/$(basename "$output")
if [[ $# -eq 2 ]]; then
    repository=$(cd "$repository" && pwd)
fi

stage=$(mktemp -d)
partial=$(mktemp "$(dirname "$output")/.litek8s-microvm-vmm.XXXXXX")
trap 'rm -rf "$stage"; rm -f "$partial"' EXIT
source_dir=$stage/kata
git init -q "$source_dir"
git -C "$source_dir" fetch --quiet --depth 1 "$repository" "$revision"
git -C "$source_dir" checkout --quiet --detach "$revision"
test "$(git -C "$source_dir" rev-parse HEAD)" = "$revision"
git -C "$source_dir" apply "$here/vmm/kata-tgkill.patch"

bin_source=$source_dir/src/dragonball/src/bin/litek8s-microvm-vmm
mkdir -p "$bin_source"
cp "$here/vmm/"*.rs "$bin_source/"
if [[ -n ${CARGO_TARGET_DIR:-} ]]; then
    mkdir -p "$CARGO_TARGET_DIR"
    CARGO_TARGET_DIR=$(cd "$CARGO_TARGET_DIR" && pwd)
else
    CARGO_TARGET_DIR=$stage/target
fi
export CARGO_TARGET_DIR
# Vendored OpenSSL embeds the build date in its version information.
export SOURCE_DATE_EPOCH=0
# Dragonball has its own workspace and LLVM toolchain. Never reuse the
# server or monitor counters. A digest path invalidates the Cargo cache.
profile=${LITEK8S_VMM_PROFILE:-$here/../../pgo/litek8s-microvm-vmm-$target.profdata}
if [[ $profile != off && ( -f $profile || -n ${LITEK8S_VMM_PROFILE:-} ) ]]; then
    case "${CARGO_ENCODED_RUSTFLAGS:-}${RUSTFLAGS:-}" in
        *profile-use=*|*profile-generate*|*instrument-coverage*) ;;
        *)
            digest=$(sha256sum "$profile")
            selected="$CARGO_TARGET_DIR/${digest%% *}.profdata"
            cp "$profile" "$stage/vmm.profdata"
            mv -f "$stage/vmm.profdata" "$selected"
            if [[ ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
                export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$'\037'}-Cprofile-use=$selected"
            else
                export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Cprofile-use=$selected"
            fi
            echo "Using VMM PGO profile ${digest%% *}" >&2
            ;;
    esac
fi
export LITEK8S_DRAGONBALL_REVISION=$revision
# Kata's workspace does not inherit our Cargo.toml. Match the server's
# release defaults for both instrumentation and profile use.
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1}
export CARGO_PROFILE_RELEASE_OPT_LEVEL=${CARGO_PROFILE_RELEASE_OPT_LEVEL:-s}
export CARGO_PROFILE_RELEASE_STRIP=${CARGO_PROFILE_RELEASE_STRIP:-symbols}
(
    cd "$source_dir"
    cargo build --locked --release -p dragonball --bin litek8s-microvm-vmm \
        --no-default-features --features virtio-blk,virtio-vsock,virtio-net,virtio-fs,host-device,hotplug,dbs-upcall \
        --target "$target"
)
git -C "$source_dir" diff --exit-code -- Cargo.lock
install -m 755 "$CARGO_TARGET_DIR/$target/release/litek8s-microvm-vmm" "$partial"
mv -f "$partial" "$output"
printf '%s\n' "$output"
