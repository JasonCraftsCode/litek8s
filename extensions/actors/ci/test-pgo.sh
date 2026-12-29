#!/usr/bin/env bash
# Exercise the release wrapper with both server and actor profiles present.
set -euo pipefail
cd "$(dirname "$0")/../../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
actors=extensions/actors
mkdir -p "$tmp/dev" "$tmp/pgo" "$tmp/$actors/site-server"
cp dev/cargo "$tmp/dev/"
cp pgo/litek8s-actors-{x86_64,aarch64}-unknown-linux-musl.profdata.{gz,sha256} "$tmp/pgo/"
cd "$tmp"
mkdir -p "$actors/src/harness/"{rig,goose}
touch "$actors/src/harness/"{rig,goose}/Cargo.toml
touch Cargo.toml "$actors/Cargo.toml" "$actors/site-server/Cargo.toml"
export CARGO_TARGET_DIR="$tmp/target" LITEK8S_PGO_ORDER=off
unset LITEK8S_PGO_PROFILE CARGO_ENCODED_RUSTFLAGS RUSTFLAGS LITEK8S_SHIM_PROFILE
# Capture the flags at the Cargo boundary, without building or running a guest.
cat >cargo <<'EOF'
#!/usr/bin/env bash
set -eu
if [[ " $* " == *" --profile shim "* ]]; then
  [[ -z ${CARGO_ENCODED_RUSTFLAGS:-} ]]
  dir="$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/shim"
  mkdir -p "$dir"
  touch "$dir/litek8s-shim"
else
  printf '%s' "${CARGO_ENCODED_RUSTFLAGS:-}${RUSTFLAGS:-}"
fi
EOF
chmod +x cargo
export PATH="$tmp:$PATH"
check() {
  local expected=$1 actual
  shift
  actual=$("$tmp/dev/cargo" "$@")
  [[ $actual == "$expected" ]] || { echo "Unexpected flags for $*: $actual" >&2; exit 1; }
}

for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
  export CARGO_BUILD_TARGET=$target
  profile="pgo/litek8s-actors-$target.profdata"
  echo server > "pgo/$target.profdata"
  actor="-Cprofile-use=$tmp/target/pgo-profiles/$(cut -d' ' -f1 "$profile.sha256").profdata"
  server="-Cprofile-use=$tmp/target/pgo-profiles/$(sha256sum "pgo/$target.profdata" | cut -d' ' -f1).profdata"
  check "$actor" build --release --manifest-path "$actors/Cargo.toml" --bin litek8s-actors
  (cd "$actors" && check "$actor" build --release --bins)
  check "$actor" build -r --manifest-path "$actors/Cargo.toml"
  check "$actor" install --path "$actors"
  check "$actor" test --profile=release --manifest-path="$actors/Cargo.toml"
  LITEK8S_PGO_PROFILE="pgo/$target.profdata" check "$server" build --release --manifest-path "$actors/Cargo.toml"
  for sdk in rig goose; do
    check '' build --release --manifest-path "$actors/src/harness/$sdk/Cargo.toml"
    (cd "$actors/src/harness/$sdk" && check '' test --release)
    LITEK8S_PGO_PROFILE="pgo/$target.profdata" check "$server" build -r --manifest-path "$actors/src/harness/$sdk/Cargo.toml"
  done
  check '' build --manifest-path "$actors/Cargo.toml"
  RUSTFLAGS=-Cprofile-generate=/training check -Cprofile-generate=/training build --release --manifest-path "$actors/Cargo.toml"
  if [[ $(uname -s) == Linux ]]; then
    check "$server" build --release
    check "$server" build --release --manifest-path "$actors/site-server/Cargo.toml"
  fi
  echo 'invalid' | gzip > "$profile.gz"
  if dev/cargo build --release --manifest-path "$actors/Cargo.toml" 2>err; then
    echo "Accepted invalid actor profile" >&2
    exit 1
  fi
  grep -q 'PGO checksum mismatch' err
done
