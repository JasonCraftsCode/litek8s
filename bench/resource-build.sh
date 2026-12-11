#!/usr/bin/env bash
# Build a diagnostic ELF and a stripped copy from the same optimized link.
# Use the checksum-verified release artifact to measure the shipping footprint.
set -euo pipefail
[[ $# == 4 ]] || { echo "usage: $0 SOURCE REVISION PROFILE OUTPUT" >&2; exit 2; }
source_dir=$1 revision=$2 profile=$(realpath "$3") out=$(realpath -m "$4")
target=aarch64-unknown-linux-musl
mkdir -p "$out"
cd "$source_dir"
export LITEK8S_RELEASE=1 LITEK8S_GIT_COMMIT="$revision"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_DEBUG=2 CARGO_PROFILE_RELEASE_STRIP=none
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc CC_aarch64_unknown_linux_musl=musl-gcc
export RUSTFLAGS="-Cprofile-use=$profile"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$out/target}"
rustc -vV
cargo -V
musl-gcc --version
ld --version | head -n1
sha256sum "$profile"
cargo build --release --locked --target "$target" --bin litek8s
install -m 0755 "$CARGO_TARGET_DIR/$target/release/litek8s" "$out/litek8s.debug"
strip --strip-all -o "$out/litek8s" "$out/litek8s.debug"
readelf -hSWlWd "$out/litek8s" > "$out/elf.txt"
readelf -SW "$out/litek8s.debug" > "$out/debug-sections.txt"
grep -q 'Machine:.*AArch64' "$out/elf.txt"
grep -q '\.debug_info ' "$out/debug-sections.txt"
! grep -Eq 'INTERP|\(NEEDED\)|\.debug_info | \.symtab ' "$out/elf.txt"
sha256sum "$out"/litek8s{,.debug}
wc -c "$out"/litek8s{,.debug}
