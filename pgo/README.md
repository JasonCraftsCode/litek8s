# Qualified Linux release profiles

ARM64 and AMD64 releases require their checked-in server profiles. The workflow verifies
each profile’s SHA-256 and compares the executable checksum when the build inputs
match the qualification. The macOS release includes the checked Linux
executable in its guest image.

The ARM64 profile was trained at
`bf8ac05827df3c000d6aebf3bda29e7758b7438f` with Rust 1.90.0 and LLVM
20.1.8. The workloads cover the crun shim, worker, Raft follower, single
node, and Raft leader with weights 5:4:3:2:1. The controller workloads also
exercise stable admission policy, in-place container resize, and scale-up
driven by the default HPA controller using Pod memory metrics.
[PGO procedure](../bench/PGO.md) · [Training results](../bench/results/2026-12-04-hpa-pgo-arm64/training/)

For a new qualification, update the compressed profile and its three
SHA-256 files together. Run `bash dev/release/qualification-inputs.sh
<revision>` to record the source digest for the tested revision.
[Qualification status](../docs/specs/13-conformance-status.md)

## Function ordering on Linux

The release workflow uses the server profile twice. Rust optimizes the code
with PGO, then the bundled LLD linker groups frequently executed functions.
This applies to the ARM64 and AMD64 server binaries, including the ARM64
guest shipped on macOS. The standalone monitor and VMM retain their own
builds. Historical binary hashes describe the source inputs recorded with
each profile. Requalify the ordered binaries before using them as performance
baselines.

Local profiled builds need Python 3.9+ and `rustup component add llvm-tools-preview`.
See the [ordering procedure](../bench/PGO.md#function-ordering) for a control
build and a custom profile.

## Linux AMD64

The server uses Alpine Rust 1.90.0 and LLVM 20.1.8. The training inputs
were `94f514c491fb8020c36acd9e342133738e0ce1b24c473fcf8d0df8fea296afff`.
The five server roles are the guest service, worker, follower, single node
and leader with relative priorities 9:8:6:4:2. The measured revision still
included the terminal UI. A changed server build can reuse the profile
but has a different source digest and needs its own performance evidence.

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

[Server measurements](../bench/results/2026-12-15-standalone-pgo/README.md) ·
[VMM measurements](../bench/results/2026-12-15-standalone-pgo/vmm.md) ·
[Shim comparison](../bench/results/2026-12-15-standalone-pgo/shim.md)
