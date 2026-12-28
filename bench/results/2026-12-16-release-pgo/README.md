# Rust 1.100.1 release profiles

[ARM64 measurements](arm64.md) · [AMD64 and KVM measurements](amd64/README.md) ·
[Reproduction guide](../../PGO.md)

Both Linux server releases use separately trained profiles and verified
function ordering. The previous control used Rust 1.90.0 with its
checked-in profile on the same application sources and ordered linker.
The candidate used Rust 1.100.1 with a fresh profile. Each value below
is the median of three runs of the corresponding build. Compare within
an architecture because the hosts and virtualization differ.

| Peak process PSS in MiB | ARM64 previous | ARM64 new | AMD64 previous | AMD64 new |
|---|---:|---:|---:|---:|
| Worker | 28.65 | 17.16 | 32.52 | 22.60 |
| Raft follower | 40.14 | 25.71 | 47.05 | 32.47 |
| Single node | 42.55 | 29.18 | 45.80 | 35.93 |
| Raft leader | 46.60 | 32.74 | 53.84 | 40.25 |

The largest gain in the three-way ARM64 comparison came from retraining.
A second comparison against freshly trained Rust 1.90.0 showed an
additional 5.0–6.3% peak PSS reduction with the newer toolchain.
The AMD64 comparison combines both changes.

The new builds served 3,998 normal probes without an error. Forced
leader crashes still interrupted some requests. AMD64 recorded six
failures in 411 probes during failover and rejoin, up from zero in 301.
ARM64 recorded five in 367, compared with five in 380. Every trial
preserved the acknowledged write and resumed the watch.

Memory use depends on the metric. The median shared-KVM rollout peak
working set rose 13.18 MiB. Fresh ARM64 guests had nearly unchanged
available memory despite lower process PSS. Dedicated KVM rollout
capacity remains unverified because a second VM did not fit on the
512 MiB node. See the individual reports for ranges and CPU results.

## Build identity

Release inputs at `9ebdf6568cf34ffb8278af53d316d5a6f89ed405`
have digest `5a6aea4358b85a37b62b5d3ae938e465e155c7166645761ab3885da4d7b9cb8f`.
Both builds used the [pinned Alpine image](../../../dev/release/rust-musl-image)
at `/work` with LLVM 23.1.5, Python 3 and the matching LLVM tools.

```sh
export LITEK8S_RELEASE=1 CARGO_TARGET_DIR=/work/target/musl
export CARGO_PROFILE_RELEASE_STRIP=symbols
target=$(dev/cargo --print-target)
gzip -dc "pgo/$target.profdata.gz" > "pgo/$target.profdata"
(cd pgo && sha256sum --check "$target.profdata.sha256")
dev/cargo build --release --locked --bin litek8s
sha256sum --check "pgo/$target.binary.sha256"
```

Both diagnostic rebuilds reproduced the release hashes. The standalone
monitor ships without PGO. The separately qualified Dragonball helper
retains its existing Rust 1.97.1 toolchain and profile.
