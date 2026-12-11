#!/usr/bin/env bash
# Run the five-role training on freshly provisioned ARM64 guests.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
key=$1
scratch=$2
fixture_source=$3
stage=${4:-all}
case "$stage" in all|historical|matched) ;; *) exit 2 ;; esac
results="$here/$key"
original="$here/../2026-12-04-verified-release-resource"
spec14="$here/../2026-12-04-spec14-leader-pgo"
for node in pgo1 pgo2 pgo3 kubecrun lk1 lk2 lk3 lk4 lk5 lk6; do
    attached="BENCH_HOST_$node"
    [[ -z ${!attached:-} ]] || { echo "Training requires fresh local guests ($node)." >&2; exit 1; }
done
case "$key" in
    pre) train="$repo/target/verified-release-resource/training/pre/train"
         checksum="$original/raw/build/pre/training.sha256"
         build_log="$repo/target/verified-release-resource/pre-train-build.log" ;;
    spec12) train="$repo/target/spec13/pgo-pre13-five-role-arm64.bJBFkQ/train"
            checksum="${train%/*}/SHA256SUMS"
            build_log="${train%/*}/train-build.log" ;;
    spec13) train="$repo/target/spec13/pgo-five-role-arm64.K7VfiG/train"
            checksum="${train%/*}/SHA256SUMS"
            build_log="$repo/target/spec13/pgo-arm64.Ctx44i/train-build.log" ;;
    *) exit 2 ;;
esac
stock="$repo/target/verified-release-resource/bin/$key/litek8s"
cache="$repo/target/verified-release-resource/trials"
mkdir -p "$results/raw/build" "$results/raw/training/historical" "$scratch/roles" \
    "$scratch/historical/images" "$scratch/trials/images"
cp "$original/raw/fixture.json" "$results/raw/fixture.json"
cp "$checksum" "$results/raw/build/retained-training-inputs.sha256"
cp "$build_log" "$results/raw/build/training-build.log"
{
    awk '{print $1, " stock"}' "$original/raw/build/$key/expected.sha256"
    awk '$2 == "train" {print $1, " train"}' "$checksum"
} >"$results/raw/build/training-inputs.sha256"
[[ $(wc -l <"$results/raw/build/training-inputs.sha256") -eq 2 ]]
install -m 0555 "$train" "$scratch/roles/train"
install -m 0555 "$stock" "$scratch/roles/stock"
(cd "$scratch/roles" && shasum -a 256 -c "$results/raw/build/training-inputs.sha256")
for work in historical trials; do
    ln -sfn "$cache/images/ubuntu-24.04-server-cloudimg-arm64.img" "$scratch/$work/images/ubuntu-24.04-server-cloudimg-arm64.img"
done
for file in resource-images.tar.gz runtime-debs.tar.gz; do
    ln -sfn "$cache/$file" "$scratch/trials/$file"
done
capture_historical() (
    historical="$results/raw/training/historical"
    unset BENCH_VM_FUNCTIONAL_TCG
    export BENCH_WORK="$scratch/historical" BENCH_VM_ARCH=arm64 PGO_VM_CPUS=1 PGO_VM_MEM=512
    export BENCH_DISK=8G BENCH_DATA_DISK=8G BENCH_LAN_PORT=58512 LITEK8S_HOME="$scratch/home"
    BENCH_IMAGE_SHA256=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["guest_image_sha256"])' "$results/raw/fixture.json")
    export BENCH_IMAGE_SHA256
    pgo="$fixture_source/bench/pgo-run.sh"
    trap '"$pgo" down </dev/null >> "$historical/teardown.log" 2>&1' EXIT
    tag=$(date -u +%Y%m%dT%H%M%SZ)
    "$pgo" up </dev/null > "$historical/provision-$tag.log" 2>&1
    for role in shim worker follower; do
        printf '%s historical %s\n' "$(date -u +%FT%TZ)" "$role"
        "$pgo" run "$scratch/roles" warm "$role" "warm-$role-$tag" </dev/null >> "$historical/roles-$tag.log" 2>&1
        "$pgo" run "$scratch/roles" train "$role" "train-$role-$tag" </dev/null >> "$historical/roles-$tag.log" 2>&1
        cp "$scratch/roles/results/train-$role-$tag.json" "$historical/"
    done
)

if [[ $stage != matched ]]; then
    capture_historical
fi
if [[ $stage != historical ]]; then
    python3 "$spec14/train-matched.py" "$scratch" --results "$results"
fi
(cd "$scratch/roles" && shasum -a 256 raw/*.profraw) >"$results/raw/training/profiles.sha256"
