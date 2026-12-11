# PGO profile checks

**The initial GNU-host builds use a different Rust symbol namespace from the training build.** This affects interpretation of their PSS results even for unmodified source. The profile covers five workloads and contains 130,299 function records. In the linked full-feature GNU-host binary, zero of 4,524 retained Rust text symbols whose mangled names refer to litek8s occur by exact name in that profile. Across all 49,635 retained Rust text symbols, 84 occur by exact name. This comparison uses the defined text symbols in the unstripped ELF and handles the compilation-unit prefix on local profile records. LLVM also requires a compatible control-flow hash to accept a matching name. Inlining and dead-code elimination mean the linked-symbol inventory alone cannot give a percentage of applied execution counts. [Control identities and section hashes](build/control-identity.json)

The three full-feature GNU-host controls are byte-identical and have SHA-256 `dd1e6f1f4e2bdb719619b61c4b61b69751b02b74604ec2b5ba37c14759daa492`. The older matched-resource control has SHA-256 `c16c99ca81c8a104929f62b05d245c57b50c6a72ae35570f3ff584f00e4b4a96`. All allocated ELF sections of those two builds have the same sizes and addresses. Five sections differ in content, including machine code and read-only data. The archived five-role retail Spec 14 binary has SHA-256 `21f79f2ad53cccbafdc69382114dd0fe20f5a1cdc451c3e1dd7fb5ff74e8f1bf` and is 46,621,632 bytes. The GNU-host control is 51,602,376 bytes. [Archived retail provenance](../2026-12-04-hpa-pgo-arm64/release-provenance.txt) · [Historical GNU-host build](../2026-12-04-matched-resource/raw/build/spec14/provenance.json)

The retail training job used a pinned native ARM64 musl Rust container, the normal release optimization profile and link-time symbol stripping. The first ablation job used an Ubuntu ARM64 GNU-host Rust toolchain, compiled with full DWARF and stripped the result after link. Target, Rust 1.90.0, LLVM 20.1.8 and the profile SHA matched across both. LLVM instrumentation PGO uses the function name and a control-flow hash to look up execution counts while compiling. It can optimize inlining, branch layout and register allocation. DWARF provides labels for later analysis. A source edit may invalidate counts for surviving functions or change how their instructions map to resident pages. [LLVM 20.1.8 profile lookup](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/llvm/lib/Transforms/Instrumentation/PGOInstrumentation.cpp#L1431-L1454) · [Rust PGO guide](https://doc.rust-lang.org/rustc/profile-guided-optimization.html)


**The native instrumented-diagnostic rebuild reproduced the archived retail executable byte for byte.** Both SHA-256 checksums are `21f79f2ad53cccbafdc69382114dd0fe20f5a1cdc451c3e1dd7fb5ff74e8f1bf`. This is the optimized retail executable measured in the primary table. The diagnostic switches only requested compiler output and did not change the shipped bytes. LLVM accepted a nonzero role-weighted profile for the sampled live crun log-render function. The application library had zero missing names and zero hash mismatches. The final binary crate reported 12,832 missing records and 2,084 incompatible records, including 352 with nonzero counters. The archived qualification log also recorded 2,084 CFG mismatches. [Native checksum and both compiler summaries](qualification/retail-control-diagnostic-rebuild.txt) · [Accepted block counts from LLVM stderr](qualification/retail-control-hot-probe.txt)

The same missing-name diagnostic rebuilt the initial GNU-host control with exactly its initial checksum and reported 99,362 missing names across the two application crates. Its CRI variant independently showed zero profile-name matches among 4,448 linked litek8s-named Rust text symbols. These checks isolate the namespace mismatch in the earlier build line. [GNU-host diagnostic rebuild](build/gnu-control-diagnostic-rebuild.txt) · [CRI linked symbols](build/gnu-host-cri-linked-symbols.json)

## Same release with PGO switched off

Three fresh trials of the same native source, target, compiler and release flags measured **30.11 MiB idle and 30.43 MiB peak** after removing the profile-use option. The byte-verified retail binary measured **18.95 MiB idle and 19.26 MiB peak**. Effective PGO saved **11.15 MiB idle and 11.17 MiB peak** on this fixture. The unprofiled binary was 50,095,040 bytes with SHA-256 `8ee87919b6568146ed02369c90c5a8af145ac13d5d04cd5c6b077f128a139b12`. [Observed no-PGO compiler arguments](build/retail-no-pgo-compiler.json) · [No-PGO build receipt](build/retail-no-pgo.txt) · [Per-trial and component medians](build/native-pgo-comparison.json)

## Reproducing the native builds

On an ARM64 Linux builder with Docker, export the source at `bf8ac058` with `git archive --format=tar.gz` to `~/retail/source.tgz`. Decompress the qualified five-role profile to `~/spec14.profdata` and verify its SHA-256 is `6a5cff9bbe91f3cc20c6a3e745af60537051c222dbc30457e778a4eb4c86d937`. The compressed profile is tracked in this checkout at `pgo/aarch64-unknown-linux-musl.profdata.gz` after the profile refresh in commit `4300c3ac`. Copy the diagnostic wrapper to `~/retail/diagnose.py` and make it executable. Run the native retail script with `control` or copy a single experimental patch to `~/retail/<variant>.patch` and use its name as the argument. Run the no-PGO script on the same builder for the unprofiled full-feature control. Both scripts use the same pinned ARM64 musl toolchain image and build at `/work` inside the container. [Native retail build](build/native-retail.sh) · [Native no-PGO build](build/native-no-pgo.sh) · [Diagnostic wrapper](build/retail-profile-wrapper.py)

## Compiler diagnostics

The table counts LLVM profile lookup diagnostics emitted during compilation of the litek8s library and binary crates. Missing means LLVM could not find the function name. A mismatch means LLVM discarded a record with an incompatible hash. The discarded-count column sums LLVM’s upper bounds for those records and includes zero-count records. Removed functions generate no lookup. Counts cover application-crate code generation, including monomorphized dependencies. The total input profile also contains dependencies compiled in separate crates, and different lookup counts or discarded counters do not translate directly into resident MiB.

The native retail wrapper additionally requests block-frequency output for the trained `crun::logs::Filter::render` symbol. LLVM emits that output after accepting a nonzero profile for the function. The function’s highest training block count was 265,574,014. A successful probe establishes actual profile use for this function. The GNU-host diagnostic wrapper counts warnings only. [Diagnostic wrapper](build/retail-profile-wrapper.py) · [LLVM profile application](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/llvm/lib/Transforms/Instrumentation/PGOInstrumentation.cpp#L2234-L2277)

### Native retail

| Build | Missing | Hash mismatches | With nonzero counts | Discarded count upper bound | Hot probe accepted |
|---|---:|---:|---:|---:|---|
| [control](build/retail-control.lib.json) | 12,832 | 2,084 | 352 | 856,934,935 | yes |

### Initial GNU-host

| Build | Missing | Hash mismatches | With nonzero counts | Discarded count upper bound | Hot probe accepted |
|---|---:|---:|---:|---:|---|
| [control](build/gnu-host-control-match.lib.json) | 99,362 | 0 | 0 | 0 | — |
| [etcd](build/gnu-host-etcd-match.lib.json) | 96,561 | 0 | 0 | 0 | — |
