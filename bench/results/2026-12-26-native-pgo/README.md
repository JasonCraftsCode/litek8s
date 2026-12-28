# Native PGO qualification, December 26, 2026

[ARM64 experiments](arm64/README.md) · [Fedora x86_64 experiments](amd64/README.md) · [Reproduction guide](../../PGO.md) · [Spec 16 scope](../../../docs/spec16-qualification.md)

**Keep optimization level 3 for general releases.** Train a separate instrumentation profile for each target and optimization level. Keep the bundled crun monitor on its existing standalone size-oriented build with no PGO. The independently built VMM is outside this server profile change.

## Results after the HA shutdown fix

Both native Linux level 3 releases matched their diagnostic replays byte for byte. Each reused the newly trained profile for its own architecture. Median results below cover three forced leader losses per architecture. Ordinary probe counts include the roles retested on each platform.

| Target | Leader idle PSS | Idle CPU, one core | Recovery to write | Ordinary errors | Loss and rejoin errors |
|---|---:|---:|---:|---:|---:|
| [ARM64](arm64/final/paired.md) | 28.74 MiB | 0.257% | 5.41 s | 0 / 2,125 | 2 / 298 |
| [x86_64](amd64/final/overview.json) | 35.77 MiB | 0.423% | 5.57 s | 0 / 589 | 6 / 399 |

No acknowledged write was lost and all watches resumed. The proposed 30 MiB idle ceiling remains open on x86_64. Its single node used 31.45 MiB in the earlier comparison. Only the leader was retested on that platform. A [longer ARM64 follower test](arm64/README.md#longer-follower-check) found overlapping LIST p99 ranges and substantial CPU variation. All 2,688 additional Service probes passed.

## Compiler tradeoffs before the shutdown fix

With fresh training at each level, switching from 3 to `s` cut server bytes by **11.37% on ARM64** and **14.13% on x86_64**. On Fedora, idle PSS fell 6.0–11.1% in the four core roles, but CPU for deployment, rollout, scaling and replacement rose 3.2–26.7%. The largest increase was on the worker. The size build also increased memory inside both types of microVM. See the [Fedora role breakdown](amd64/README.md#compiler-comparison-before-the-lease-change).

## Profile compatibility

The [Rust instrumentation guide](https://doc.rust-lang.org/rustc/profile-guided-optimization.html) recommends matching code generation options. LLVM [looks up functions and checks their control flow](https://llvm.org/doxygen/PGOInstrumentation_8cpp_source.html). A profile file can load successfully while individual counters are unusable. [Cargo's profile guide](https://doc.rust-lang.org/cargo/reference/profiles.html#opt-level) recommends measuring each optimization level.

On this codebase, compiling at `s` with the newly trained ARM64 level 3 profile produced the smallest file but did poorly in memory and CPU tests. Only one function matched the freshly trained `s` profile. Both application probes were empty. Training at `s` reduced the single-node idle footprint from 31.84 to 23.11 MiB and CPU per LIST from 52.94 to 41.63 µs against that reused-profile build. See the [LLVM overlap](arm64/overlap.txt) and [role trials](arm64/size.md).

The [Fedora overlap check](amd64/initial/overlap-release-sizes.txt) also found just one matching function. Both platforms reported 0.000% edge overlap between the optimization levels.

The size build deserves consideration for a memory-constrained deployment with a known workload. Compared with fresh level 3 it saved 14.51 MiB across six ARM64 nodes under light traffic and 2.14 MiB on one node with 20 sleeping Pods. Its follower spent 12.5% more CPU per LIST and the single-node result depended on the number of Pods returned. Small sample sizes and host scheduling limit precision. The [role tables](arm64/README.md#cpu-tradeoff-by-role) include the less favorable results.

## Scope and identity

- The controlled comparison used snapshot `992f4ff91f5567b9cefd72309518f158361aa5ad` on `c743f3fe`. The release-input SHA-256 was `d5a813f7d1d1edcec7e1f9f904c8e3ac5f9853aa4cee7d65928264ac38d0567c`. All four variants on each target used the same sources, pinned Rust 1.100.1, LLVM 23.1.5 and ordered musl links.
- A subsequent test exposed a shutdown race. Lease renewal could return from a Raft write after the timer driver stopped. The corrected server joins that task before its runtime exits. The [release check](../../release-compatibility/run.sh) now rejects a panic even when the test runner returns success. Five dedicated repeats and the ten-test HA suite passed after the fix. The default ARM64 suite passed 1,621 tests with five existing ignores.
- The corrected source snapshot is `43941cf7efbf7a15beeb1dc2962fb810ee1fbe42`. Its release-input SHA-256 is `7e574425ffe13e8605dba529a88abe93a907af100aa6e6f0f6855d86f963d169`. The compiler configuration and workload stayed fixed. For this small source change, recheck profile use, ordered binary identity and the affected roles. The size experiments remain identified by their original inputs.
- Both snapshots are local build identities. No branch, release tag or published package is implied. To compare the inputs of a commit, run `bash dev/release/qualification-inputs.sh <commit>`. The digest excludes the profiles, reports and test scripts. Use the target-specific receipt and hashes together.
- Memory is proportional set size (PSS) unless labeled otherwise. Single-role measurements count the named process. Combined measurements count litek8s processes and their bundled monitors. Registry, secrets store, agent gateway, controllers from other projects, application containers, guest OS and test drivers are excluded. The additional work they cause inside litek8s is included.
