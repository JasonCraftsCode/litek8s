#!/usr/bin/env bash
# Apple Silicon host, rustup ARM64 Linux musl target, Zig 0.15 and Bash 5.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
out=${1:?new absolute output directory}
[[ "$out" == /* && ! -e "$out" ]]
mkdir -m 700 "$out"
cat > "$out/cc" <<'CC'
#!/usr/bin/env bash
args=()
for arg in "$@"; do
    if [[ "$arg" != "--target=aarch64-unknown-linux-musl" ]]; then args+=("$arg"); fi
done
exec zig cc -target aarch64-linux-musl "${args[@]}"
CC
printf '%s\n' '#!/usr/bin/env bash' 'exec zig ar "$@"' > "$out/ar"
chmod 700 "$out/cc" "$out/ar"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CFLAGS_aarch64_unknown_linux_musl=-fno-sanitize=undefined
export CC_aarch64_unknown_linux_musl="$out/cc" AR_aarch64_unknown_linux_musl="$out/ar"
export CARGO_BUILD_TARGET=aarch64-unknown-linux-musl LITEK8S_PGO_ORDER=off CARGO_TARGET_DIR="$out/target"
unset LITEK8S_PGO_PROFILE RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
build() {
    dev/cargo build --release --locked --manifest-path "extensions/actors/$2" --bin "$3" \
        --message-format=json > "$out/$1-release.jsonl"
    cp "$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/release/$3" "$out/$3"
}
case "${2:-rig}" in
    rig) build sdk src/harness/rig/Cargo.toml actors-rig-worker ;;
    goose-managed) build goose src/harness/goose/Cargo.toml actors-goose-worker ;;
    *) echo 'expected rig or goose-managed' >&2; exit 2 ;;
esac
build actors Cargo.toml litek8s-actors
gzip -dc "pgo/$CARGO_BUILD_TARGET.profdata.gz" > "$out/server.profdata"
export LITEK8S_PGO_PROFILE="$out/server.profdata"
build server site-server/Cargo.toml litek8s
cp "$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/shim/litek8s-shim" "$out/litek8s-shim"
