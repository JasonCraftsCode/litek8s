# Native server PGO with one codegen unit and size optimization

Both platforms used the [pinned musl toolchain](../../../dev/release/rust-musl-image)
with Rust 1.100.1 and LLVM 23.1.5. The training source snapshot
`df4bedf1b22d52a05faf072cb06cd3d75024dc15` is based on
`6524ecf1dc68635fbc8d5d74c65fd371bd8aaa8a` with the release changes to
`Cargo.toml`, `dev/cargo`, `dev/release/qualification-inputs.sh` and
`.github/workflows/release.yml`. The qualified source digest includes both
generated role maps. To check it from a revision containing the maps, compare
`bash dev/release/qualification-inputs.sh HEAD` with the two server
`.source.sha256` files in [pgo](../../../pgo).

The [training procedure](../../PGO.md) used `opt-level = "s"` and
`codegen-units = 1` for instrumentation and application. Each native build
used its own counters, merged profile and role map. The release command
was `dev/cargo build --release --locked --bin litek8s` with
`LITEK8S_RELEASE=1` and `CARGO_PROFILE_RELEASE_STRIP=symbols`.
The shim stayed unprofiled. The server runs preceded the separate
[Dragonball qualification](#dragonball-launcher).

## ARM64

The four server workloads completed 2,068 Service requests with zero errors.
The [merge log](arm64/provenance.txt) gives execution totals and normalized
weights. The eight shim profiles were collected separately. The
[receipt](arm64/receipt.json) binds the static release to a byte-identical
diagnostic replay. LLVM accepted nonzero counts in the
[agent](arm64/diagnostic-bin.json) and [store](arm64/diagnostic-lib.json).
The [one rejected function](arm64/mismatch.txt) was `main`, which has a
[training-only shutdown path](../../../src/main.rs#L50) to flush counters.

### Six-node check

Each of the [three trials](arm64/six-node.json) ran the verified release
on six fresh ARM64 Linux VMs, each with one vCPU, 512 MiB of memory,
two 8 GiB disks and no swap. Three voters and three workers each ran
one resident Pod. After 15 seconds of settling, the runner measured
15 seconds idle and 24 seconds with six extra Pods and 720 HTTP requests.
All three trials passed workload and teardown checks.

The cluster's median PSS was **91.02 MiB idle** (90.48–91.09) and
**97.17 MiB during traffic** (96.52–97.22). Each value is the median
of three trial medians. Each one-second sample sums all six main processes
and every live shim. The earlier compiler comparison used a different
revision. These runs establish the footprint of the current ARM64 release
without isolating the impact of the compiler settings.

## AMD64

The native Fedora [training run](amd64/method.txt) included a dedicated
KVM Pod. The first export timed out. A fresh run provided all five profiles,
raising the guest CPU allowance from 0.25 to 1 CPU only for the final
counter export after the workload. The four Kubernetes roles completed
1,886 Service requests with zero errors. The [release record](amd64/provenance.txt)
includes profile weights, role map and link order checks.

The [receipt](amd64/receipt.json) verifies a byte-identical replay.
[LLVM diagnostics](amd64/counts.txt) show nonzero counts in the server,
agent, controller and microVM code with zero missing-function diagnostics.
There were [eight control-flow mismatches](amd64/mismatches.txt), including
the node agent, server cleanup and several [training-specific paths](amd64/training-branches.txt).
LLVM discarded the affected counters. The bounds in the diagnostics are
not measurements of how often those paths ran.

The cold smoke run timed out because the cached image lacked the requested
tag. The [warmed smoke test](amd64/smoke.txt) passed on a fresh 512 MiB KVM
guest with 178 successful Service probes. The six-node memory results above
apply only to ARM64.

## Dragonball launcher

The AMD64 launcher and Dragonball used `codegen-units = 1` and
`opt-level = "s"` for both [training and release](vmm/verification.txt).
The [native KVM run](vmm/provenance.txt) used the server and shim from
`21ebbb52` with the updated launcher wrapper, Rust 1.97.1 and LLVM 22.1.6.
LLVM merged two dedicated VM profiles and one shared VM profile.
The optimized IR showed nonzero entry counts in both
[Dragonball](vmm/dragonball-probe.txt) and the
[launcher](vmm/litek8s_microvm_vmm-probe.txt). There were no profile hash
mismatch warnings. The release, diagnostic build and recompilation produced
the same 12,989,568-byte static executable.

The release passed one warm rollout in each mode. All 82 dedicated and
49 shared Service requests succeeded, and all three helpers exited cleanly.
These smoke tests establish functionality. Measuring memory savings would
require a paired run with the previous launcher on the same fixture.
