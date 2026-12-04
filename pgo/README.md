# Qualified Linux release profiles

The release workflow unpacks the profile for its target and verifies its
SHA-256. The ARM64 profile uses the same static musl settings as the
release job. The macOS release includes that Linux executable in its
guest image. The binary SHA-256 records the exact executable tested for
this qualification.

The ARM64 profile was trained at
`ba5fb2c5614ddfaffe49a532d78638f7ccb4fc39` with Rust 1.90.0 and LLVM
20.1.8. The workloads cover the crun shim, worker, Raft follower, single
node, and Raft leader with weights 5:4:3:2:1. The controller workloads also
exercise stable admission policy and in-place container resize.
[PGO procedure](../bench/PGO.md)

To qualify a new profile, update the compressed profile and both SHA-256
files together. [Qualification status](../docs/specs/13-conformance-status.md)
