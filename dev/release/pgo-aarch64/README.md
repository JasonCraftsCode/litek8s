# Linux ARM64 release profile

The release workflow uses this LLVM profile to reproduce the qualified static
musl executable. It checks the decompressed profile and the built executable
against the SHA-256 files here. The macOS release packages the same Linux
executable as the guest's PID 1.

The source revision is recorded in [revision](revision). The build uses Rust
1.90.0, LLVM 20.1.8, GCC 14.2.0, and GNU ld 2.44 in the pinned Alpine image.
The raw profiles were collected on Ubuntu 24.04 ARM64 VMs with the
[five-role workload](../../../bench/PGO.md), including admission and resize
during training. The merge weights prioritize the crun shim, worker, Raft
follower, single node, and Raft leader in a 5:4:3:2:1 ratio.

When compiled inputs or the toolchain change, train new profiles and repeat
qualification. Update the revision and both checksums together. The
[qualification report](../../../docs/specs/13-conformance-status.md) links
the Linux evidence.
