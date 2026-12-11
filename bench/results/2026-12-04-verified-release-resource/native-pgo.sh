#!/usr/bin/env bash
# Run inside an ARM64 Linux builder with Docker. Inputs are an unmodified
# git archive and the revision's retained merged training profile.
set -euo pipefail
[[ $(uname -sm) == "Linux aarch64" ]]
work=$1
revision=$2
recipe=$3
mode=$4
image=docker.io/library/rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26
mkdir -p "$work/source" "$work/results" "$work/evidence" "$work/target" "$work/../registry"
sudo docker image inspect "$image" --format 'image_id={{.Id}} repo_digests={{json .RepoDigests}} architecture={{.Architecture}}'
sha256sum "$work/source.tar.gz"
if [[ ! -e $work/source/Cargo.toml ]]; then
    tar -xzf "$work/source.tar.gz" -C "$work/source"
fi
sha256sum "$work/source/Cargo.lock"

source_env=()
target_dir=/cache/pgo-musl
jobs=7
if [[ $recipe == retail ]]; then
    jobs=10
    target_dir=/work/target/musl
    if [[ $mode == optimize || $mode == diagnose ]]; then
        install -m 0444 "$work/results/kubernetes.profdata" "$work/source/pgo/aarch64-unknown-linux-musl.profdata"
    fi
else
    source_env=(-e "LITEK8S_GIT_COMMIT=$revision")
fi
wrapper=()
if [[ $mode == diagnose ]]; then
    wrapper=(-e RUSTC_WRAPPER=/pgo-diagnostics.py -v "$work/../pgo-diagnostics.py:/pgo-diagnostics.py:ro")
fi

sudo docker run --rm --platform=linux/arm64 -v "$work/source:/work" -v "$work/results:/results" \
    -v "$work/target:/cache" -v "$work/evidence:/evidence" -v "$work/../registry:/usr/local/cargo/registry" \
    -w /work -e "CARGO_TARGET_DIR=$target_dir" -e "CARGO_BUILD_JOBS=$jobs" \
    -e LITEK8S_RELEASE=1 -e CARGO_PROFILE_RELEASE_STRIP=symbols "${source_env[@]}" "${wrapper[@]}" \
    "$image" sh -ec '
        apk add -q musl-dev gcc g++ make perl bash python3 >/dev/null
        apk info -v | sort
        rustc -vV
        cargo -V
        cc --version
        ld --version | head -n 1
        recipe=$1 mode=$2
        case "$mode" in
            train|stock)
                PGO_TARGET=aarch64-unknown-linux-musl bash bench/pgo-build.sh "$mode" /results
                exit
                ;;
            train-release)
                rustup component add llvm-tools-preview
                PGO_TARGET=aarch64-unknown-linux-musl bash bench/pgo-build.sh optimize /results
                sha256sum /results/kubernetes.profdata /results/optimize
                exit
                ;;
            diagnose|optimize) sha256sum /results/kubernetes.profdata ;;
            *) exit 2 ;;
        esac
        if [ "$mode" = diagnose ]; then
            cargo clean --release --target aarch64-unknown-linux-musl -p litek8s
        fi
        if [ "$recipe" = retail ]; then
            dev/cargo build --release --locked -vv
        else
            RUSTFLAGS=-Cprofile-use=/results/kubernetes.profdata \
                cargo build --release --locked --bin litek8s --target aarch64-unknown-linux-musl -vv
        fi
        install -m 0555 "$CARGO_TARGET_DIR/aarch64-unknown-linux-musl/release/litek8s" "/evidence/litek8s-$mode"
        sha256sum "/evidence/litek8s-$mode"
    ' sh "$recipe" "$mode"
