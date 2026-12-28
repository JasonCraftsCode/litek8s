#!/usr/bin/env bash
# Pack a release archive: dist/litek8s-<version>-<target>.tar.gz holding
#   litek8s-<version>-<target>/bin/{litek8s,litek8s-ui}
#   litek8s-<version>-<target>/bin/litek8s-shim    (Linux, built alongside BINARY)
#   litek8s-<version>-<target>/share/litek8s/vm/   (with --vm: the macOS dev VM's guest)
#   litek8s-<version>-<target>/{bin/litek8s-microvm-vmm,share/litek8s/microvm/}
#   litek8s-<version>-<target>/{LICENSE,NOTICE,THIRD-PARTY.md,README.md}
# The layout is what install.sh copies and what `litek8s dev up` looks for
# (src/dev/mod.rs vm_assets_dir): the guest in ../share/litek8s/vm from the binary.
#
# Usage: dev/release/package.sh VERSION TARGET BINARY [--vm DIR | --microvm DIR HELPER]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
version="$1" target="$2" binary="$3"
shift 3
vm=""
microvm="" helper=""
case "${1:-}" in
  "") ;;
  --vm) [[ $# == 2 ]]; vm="$2" ;;
  --microvm) [[ $# == 3 && $target == linux-x86_64 ]]; microvm="$2"; helper="$3" ;;
  *) echo "package.sh: unknown argument $1" >&2; exit 2 ;;
esac
name="litek8s-$version-$target"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name/bin"
cp "$binary" "$stage/$name/bin/litek8s"
chmod 755 "$stage/$name/bin/litek8s"
ui="$(dirname "$binary")/litek8s-ui"
[[ -x "$ui" && -s "$ui" ]] || { echo "package.sh: missing UI executable $ui" >&2; exit 1; }
install -m 755 "$ui" "$stage/$name/bin/litek8s-ui"
if [[ "$target" == linux-* ]]; then
  shim="$(dirname "$binary")/litek8s-shim"
  [[ -f "$shim" && -s "$shim" ]] || { echo "package.sh: $shim missing or empty" >&2; exit 1; }
  install -m 755 "$shim" "$stage/$name/bin/litek8s-shim"
fi
cp "$ROOT"/{LICENSE,NOTICE,THIRD-PARTY.md,README.md} "$stage/$name/"
install -m 644 "$ROOT/docs/release-compatibility.md" "$stage/$name/COMPATIBILITY.md"
if [[ -n "$vm" ]]; then
  mkdir -p "$stage/$name/share/litek8s/vm"
  for f in Image root.img initrd.gz PACKAGES.txt; do
    [[ -f "$vm/$f" ]] || { echo "package.sh: $vm/$f missing" >&2; exit 1; }
    cp "$vm/$f" "$stage/$name/share/litek8s/vm/"
  done
fi
if [[ -n "$microvm" ]]; then
  release=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
  python3 "$ROOT/dev/microvm/guest-assets.py" verify "$microvm" --release "$release" --litek8s "$stage/$name/bin/litek8s" >&2
  install -m 755 "$helper" "$stage/$name/bin/litek8s-microvm-vmm"
  mkdir -m 755 -p "$stage/$name/share/litek8s/microvm"
  for f in vmlinux initrd.gz root.img PACKAGES.txt manifest.json; do
    install -m 644 "$microvm/$f" "$stage/$name/share/litek8s/microvm/$f"
  done
fi
mkdir -p "$ROOT/dist"
# Reproducible-ish: fixed owner, sorted entries where tar supports it.
if tar --version 2>/dev/null | grep -q GNU; then
  tar -C "$stage" --owner=0 --group=0 --sort=name -czf "$ROOT/dist/$name.tar.gz" "$name"
else
  tar -C "$stage" --uid 0 --gid 0 -czf "$ROOT/dist/$name.tar.gz" "$name"
fi
echo "$ROOT/dist/$name.tar.gz"
