# Qualified Linux release profiles

ARM64 releases require the checked-in profile. The workflow verifies
its SHA-256 and compares the executable checksum when the build inputs
match the qualification. The macOS release includes the checked Linux
executable in its guest image.

The ARM64 profile was trained at
`ba5fb2c5614ddfaffe49a532d78638f7ccb4fc39` with Rust 1.90.0 and LLVM
20.1.8. The workloads cover the crun shim, worker, Raft follower, single
node, and Raft leader with weights 5:4:3:2:1. The controller workloads also
exercise stable admission policy and in-place container resize.
[PGO procedure](../bench/PGO.md)

For a new qualification, update the compressed profile and its three
SHA-256 files together. Run `bash dev/release/qualification-inputs.sh
<revision>` to record the source digest for the tested revision.
[Qualification status](../docs/specs/13-conformance-status.md)
