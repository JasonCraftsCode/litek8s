# Qualified Linux release profiles

ARM64 and AMD64 releases require their checked-in server profiles. The workflow verifies
each profile’s SHA-256 and compares the executable checksum when the build inputs
match the qualification. The macOS release includes the checked Linux
executable in its guest image.

## Server builds

The [native training and verification records](../bench/results/2026-12-27-cgu-pgo/README.md)
cover ARM64 and AMD64 with Rust 1.100.1 and LLVM 23.1.5. Both training
and release builds use `opt-level = "s"` and `codegen-units = 1` from
[Cargo.toml](../Cargo.toml). Retrain on each target when these settings or
the compiler change.

Each profile has a [role map](../dev/pgo/roles) named after its uncompressed
SHA-256. Rust uses the profile to optimize code. LLD uses execution counts
and the matching role map to group hot functions. The release wrapper selects
the map automatically. Use `LITEK8S_PGO_ROLES=off` to disable grouping by role.
Local profiled builds need Python 3.9+ and `rustup component add llvm-tools-preview`.

For a refresh, follow the [PGO procedure](../bench/PGO.md#build-and-measure-releases).
Update the compressed profile, its three SHA-256 files and the role map
together. Install both maps before running
`bash dev/release/qualification-inputs.sh <revision>` to record the source
digest. Verify each release executable against its native LLVM replay.

## Linux ARM64

The [ARM64 profile](../bench/results/2026-12-27-cgu-pgo/arm64/receipt.json)
weights the worker, Raft follower, single node and Raft leader in the ratio
4:3:2:1. The monitor profiles merge separately.

## Linux AMD64

The [AMD64 profile](../bench/results/2026-12-27-cgu-pgo/amd64/receipt.json)
weights the guest service, worker, follower, single node and leader in the ratio
9:8:6:4:2. The guest service runs inside a dedicated KVM Pod during training.

Dragonball uses Rust 1.97.1 and LLVM 22.1.6. Its independent profile covers
two dedicated VMs and one shared VM. Use
`bash dev/release/qualification-inputs.sh HEAD litek8s-microvm-vmm` for
the helper digest. The standalone crun monitor ships without PGO because
its trained build used more memory.

For local Linux builds, decompress and check the server profile for your
target. AMD64 also needs the VMM profile when building Dragonball.
The release workflow performs these steps automatically.

```sh
(
  set -e
  cd pgo
  set -- "$(uname -m)-unknown-linux-musl.profdata"
  if [ "$(uname -m)" = x86_64 ]; then set -- "$1" "litek8s-microvm-vmm-$1"; fi
  for profile do
    gzip -dc "$profile.gz" > "$profile"
    sha256sum --check "$profile.sha256"
  done
)
```

## Actor releases on ARM64 and AMD64

For Linux musl releases of the actor workspace, `dev/cargo` verifies and
applies the [ARM64](litek8s-actors-aarch64-unknown-linux-musl.profdata.gz)
or [AMD64](litek8s-actors-x86_64-unknown-linux-musl.profdata.gz) profile
for the selected target. Each profile comes from a separate trusted HTTP
trial running the coordinator, inventory service and worker on that
architecture with Rust 1.99.0 and LLVM 23.1.1. The site server retains
the server profile and linker role map.

See the [training record](../bench/results/2026-12-28-spec17-actor-pgo/README.md)
and [deployment guide](../extensions/actors/deploy/README.md#actor-pgo).
Retrain on each architecture when the workload, compiler or release
settings change.

[Earlier server measurements](../bench/results/2026-12-26-native-pgo/README.md) ·
[VMM measurements](../bench/results/2026-12-15-standalone-pgo/vmm.md) ·
[Shim comparison](../bench/results/2026-12-15-standalone-pgo/shim.md)
