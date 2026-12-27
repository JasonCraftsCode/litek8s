# Qualified Linux release profiles

ARM64 and AMD64 releases require their checked-in server profiles. The workflow verifies
each profile’s SHA-256 and compares the executable checksum when the build inputs
match the qualification. The macOS release includes the checked Linux
executable in its guest image.

## Linux ARM64

The [ARM64 measurements](../bench/results/2026-12-26-native-pgo/arm64/README.md)
use Rust 1.100.1 and LLVM 23.1.5. The [rollout comparison build](../bench/results/2026-12-26-spec16-arm64/qualification/receipt.json)
uses snapshot `fe9723ca1ee161cd34f0a9caa1eff42a7b0b0810`. The training
snapshot preceded the HA lease shutdown fix. The server profile weights the worker, Raft follower,
single node and Raft leader in the ratio 4:3:2:1. Training verifies
admission policy mutation, in-place container resize and HPA scale-up
using Pod memory metrics. The eight monitor profiles merge separately.
The standalone shim ships unprofiled.

The qualified server uses optimization level 3. Retrain before changing the
level. Substituting this profile at `s` gave [negligible overlap](../bench/results/2026-12-26-native-pgo/arm64/overlap.txt)
on ARM64. Use the source digest to compare the build inputs of a subsequent
commit with this snapshot.

For a new qualification, update the compressed profile and its three
SHA-256 files together. Run `bash dev/release/qualification-inputs.sh
<revision>` to record the source digest for the tested revision.
[Qualification status](../docs/specs/13-conformance-status.md)

## Function ordering on Linux

The release workflow uses the server profile twice. Rust optimizes the code
with PGO, then the bundled LLD linker groups frequently executed functions.
This applies to the ARM64 and AMD64 server binaries, including the ARM64
guest shipped on macOS. The standalone monitor and VMM retain their own
builds. Requalify the ordered binaries after changing build inputs.
The ARM64 server profile also selects a small list of functions observed
in a three-voter write workload. The list is tied to the compiler profile
digest and only changes linker placement. Use `LITEK8S_PGO_ORDER=profile`
to compare against the original ordering with the same compiler profile.
See the [PGO procedure](../bench/PGO.md) for training and verification.

Local profiled builds need Python 3.9+ and `rustup component add llvm-tools-preview`.
See the [ordering procedure](../bench/PGO.md#function-ordering) for a control
build and a custom profile.

## Linux AMD64

The [AMD64 measurements](../bench/results/2026-12-26-native-pgo/amd64/README.md)
use the same server toolchain and release inputs as ARM64. The
[rollout comparison build](../bench/results/2026-12-26-spec16-amd64/qualification/receipt.json)
uses snapshot `fe9723ca1ee161cd34f0a9caa1eff42a7b0b0810` and the native
level 3 profile trained before the lease shutdown fix. The guest
service, worker, follower, single node and leader have relative priorities
9:8:6:4:2. The guest service runs inside a dedicated KVM Pod during training.

Dragonball uses Rust 1.97.1 and LLVM 22.1.6. Its independent profile covers
two dedicated VMs and one shared VM. Use
`bash dev/release/qualification-inputs.sh HEAD litek8s-microvm-vmm` for
the helper digest. The standalone crun monitor ships without PGO because
its trained build used more memory.

For local Linux release builds, decompress and check both profiles first.
The release workflow performs these steps automatically.

```sh
(
  set -e
  cd pgo
  for profile in x86_64-unknown-linux-musl.profdata litek8s-microvm-vmm-x86_64-unknown-linux-musl.profdata; do
    gzip -dc "$profile.gz" > "$profile"
    sha256sum --check "$profile.sha256"
  done
)
```

[Server measurements](../bench/results/2026-12-26-native-pgo/README.md) ·
[VMM measurements](../bench/results/2026-12-15-standalone-pgo/vmm.md) ·
[Shim comparison](../bench/results/2026-12-15-standalone-pgo/shim.md)
