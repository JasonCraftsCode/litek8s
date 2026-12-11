#!/usr/bin/env bash
# Run from the repository root after all five training captures have finished.
set -euo pipefail
repo=$PWD
study=$repo/bench/results/2026-12-05-public-pgo
w=$repo/target/public-pgo
build=$study/raw/build/public-pgo
original=$repo/bench/results/2026-12-04-verified-release-resource
revision=d4c8481a9f5dd483adb37564b5638974f0b67d79
builder=/home/bench/verified/public-v026-pgo
export BENCH_WORK=$repo/target/verified-release-resource/builder
vm() { "$repo/bench/vm.sh" "$@"; }
guest() { vm ssh pgobuilder "$@"; }
put() { vm scp pgobuilder "$1" "$2"; }

mkdir -p "$w/bin/public-pgo" "$build"
(cd "$w/roles" && shasum -a 256 -c "$study/raw/training/profiles.sha256")
git archive --format=tar.gz bf8ac05827df3c000d6aebf3bda29e7758b7438f bench/pgo-build.sh dev/cargo > "$w/merge-tools.tar.gz"
guest "mkdir -p '$builder/results' '$builder/merge-tools'"
put "$w/source.tar.gz" "$builder/source.tar.gz"
put "$w/roles/fresh-profiles.tar.gz" "$builder/profiles.tar.gz"
put "$w/merge-tools.tar.gz" "$builder/merge-tools.tar.gz"
put "$original/native-pgo.sh" "$builder/native-pgo.sh"
put "$original/pgo-diagnostics.py" "$builder/../pgo-diagnostics.py"
put "$study/raw/training/profiles.sha256" "$builder/results/profiles.sha256"
guest "bash -s -- '$builder'" > "$build/merge.log" 2>&1 <<'GUEST'
set -euo pipefail
cd "$1"
tar -xzf profiles.tar.gz -C results
(cd results && sha256sum -c profiles.sha256)
tar -xzf merge-tools.tar.gz -C merge-tools
image=docker.io/library/rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26
sudo docker run --rm --platform=linux/arm64 -v "$PWD/merge-tools:/work:ro" -v "$PWD/results:/results" -w /work "$image" sh -ec '
    apk add -q bash python3
    rustup component add llvm-tools-preview
    PGO_TARGET=aarch64-unknown-linux-musl bash bench/pgo-build.sh merge /results
    sha256sum /results/*.profdata'
GUEST
guest "tar -cf - -C '$builder/results' shim.profdata worker.profdata follower.profdata single.profdata leader.profdata kubernetes.profdata" | tar -xf - -C "$w/roles"
for mode in optimize diagnose; do
    guest "bash '$builder/native-pgo.sh' '$builder' '$revision' historic '$mode'" > "$w/$mode-build.log" 2>&1
done
# Copy both executables separately from the permanent compiler evidence.
guest "tar --exclude='litek8s-*' -cf - -C '$builder/evidence' ." | tar -xf - -C "$build"
for mode in optimize diagnose; do
    guest "cat '$builder/evidence/litek8s-$mode'" > "$w/bin/public-pgo/litek8s-$mode.tmp"
    chmod 0555 "$w/bin/public-pgo/litek8s-$mode.tmp"
    mv "$w/bin/public-pgo/litek8s-$mode.tmp" "$w/bin/public-pgo/litek8s-$mode"
done
cmp "$w/bin/public-pgo/litek8s-optimize" "$w/bin/public-pgo/litek8s-diagnose"
sed -n '1,/  \/results\/kubernetes.profdata$/p' "$w/diagnose-build.log" > "$build/toolchain.txt"
pid=$(cat "$BENCH_WORK/vms/pgobuilder/qemu.pid")
guest 'sudo sync && sudo systemctl poweroff' || true
for _ in $(seq 1 60); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 1
done
if kill -0 "$pid" 2>/dev/null; then echo "Builder did not stop" >&2; exit 1; fi
install -m 0555 "$w/bin/public-pgo/litek8s-optimize" "$w/bin/public-pgo/litek8s.tmp"
mv "$w/bin/public-pgo/litek8s.tmp" "$w/bin/public-pgo/litek8s"
shasum -a 256 "$w/bin/public-pgo/litek8s"
