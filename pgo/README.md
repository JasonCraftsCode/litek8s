# Qualified Linux release profiles

ARM64 releases require the checked-in profile. The workflow verifies
its SHA-256 and compares the executable checksum when the build inputs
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

The AMD64 profile uses the native Alpine Rust 1.90.0 toolchain and LLVM
20.1.8. Training and release builds used source inputs
`799d421be59f100bbc12b0bbba5f817fd07ca1a18db001ba47b59545dd7ad1b6`.
The 13 raw profiles cover the crun shim, microVM guest, worker, follower,
single node and leader with normalized priorities 10:9:8:6:4:2. The guest
ran on KVM and the helper exited cleanly. The release workflow decompresses
the profile before building and checks the binary on matching inputs.
[AMD64 measurements and compiler diagnostics](../bench/results/2026-12-14-spec15-amd64/README.md#exact-source-amd64-release)
