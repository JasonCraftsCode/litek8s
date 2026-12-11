# ARM64 musl PGO verification

The replay uses the source and lockfile for each pinned revision, the retained profile where qualified, and the native Rust 1.90 Alpine release configuration. LLVM emits block-frequency diagnostics after it accepts a compatible, nonzero profile record. The replay counts missing names and CFG hash mismatches for both application crates. The full effective compiler arguments and accepted probes are recorded with the replay checksum. Probe block counts printed by LLVM are its derived block-frequency counts. They can differ from the individual instrumentation counters in the input profile.

The original workflows for Pre-Spec 12, Spec 12 and Spec 13 invoked Cargo directly in `rust:1.90-alpine`. The retained Spec 12 and Spec 13 PGO experiments added the native target explicitly and used a revision-specific five-role profile. Their evidence records the resolved Alpine image digest. Spec 14 used the pinned image and its own `dev/cargo` release wrapper. The shipped Public release uses the upstream archive and no PGO.

The Pre-Spec 12 artifact from the earlier matched-resource dataset was built with a GNU-hosted Rust compiler and full debuginfo before stripping. Its retained profile contains 3,991 direct litek8s Rust function names. None matches the 3,992 direct product names from the native instrumented executable. The same check matched all 5,585 names when comparing native Spec 14 training with its retained profile. For Pre-Spec 12, the old key for API path decoding has a different mangled suffix. Name matching is a prerequisite for LLVM's function-hash lookup. The native reconstruction uses the historical worker, single-node and Raft leader phases in the exact source revision. Standalone shim and follower phases were added to the training harness later. [Earlier build receipt](raw/build/pre/diagnostic-artifact.json) · [Profile namespace check](raw/build/pre/namespace-check.json) · [Native training ELF sections](raw/build/pre/training-sections.txt)

## Archived qualifications

- Spec 12 and Spec 13 have independent historical executable and profile checksums. [Historical five-role comparison](../2026-12-03-spec13-arm64/pgo-before-after/README.md)
- Spec 14 has an independent retail checksum and an earlier byte-identical replay that proves profile use in the crun log renderer. That replay reported zero missing or mismatched library records. The binary crate reported 12,832 missing names and 2,084 incompatible records, of which 352 held nonzero counts. [Retail qualification](raw/build/spec14/historical-release-provenance.txt) · [Earlier replay](raw/build/spec14/historical-replay.txt) · [Accepted shim probe](raw/build/spec14/historical-shim-probe.txt)

## Native replays in this study

| Build | Library missing / CFG mismatches | Binary missing / CFG mismatches | Binary mismatches with nonzero counts | Hot product probes |
|---|---:|---:|---:|---|
| [Pre-Spec 12 reconstruction](raw/build/pre/provenance.json) | 0 / 0 | 8,951 / 839 | 154 | API defaulting, scheduler status, log rendering and HTTP listener |
| [Spec 12](raw/build/spec12/provenance.json) | 0 / 0 | 10,603 / 1,974 | 262 | API request path decoding, controller change observation, log rendering and the Raft listener |
| [Spec 13](raw/build/spec13/provenance.json) | 0 / 0 | 11,858 / 2,850 | 518 | API event handling, controller hashing, log rendering and the Raft listener |
| [Spec 14](raw/build/spec14/provenance.json) | 0 / 0 | 12,830 / 2,083 | 351 | API request path decoding, list handling, HTTP dispatch, HPA reconciliation and log rendering |

Each replay reproduced its executable byte for byte. Pre-Spec 12's checksum identifies the new optimized reconstruction. Spec 12, Spec 13 and Spec 14 reproduced their retained qualifications. The counts here come from the broader probe runs. The earlier Spec 14 narrow-probe diagnostics captured two additional missing-name warnings and one additional mismatch. The observations agree that the application-library lookups passed and that binary-crate coverage is partial. Spec 14's largest discarded upper bound among direct litek8s functions is on `main`, whose CFG includes a training-only profiling branch. Binary lookups also missed or rejected some generated server and agent functions. [Pre-Spec 12 probe counts](raw/build/pre/accepted-probes.txt) · [Spec 12 probe counts](raw/build/spec12/accepted-probes.txt) · [Spec 13 probe counts](raw/build/spec13/accepted-probes.txt) · [Spec 14 probe counts](raw/build/spec14/accepted-probes.txt)

## Raft leader coverage

Each PGO build included a dedicated leader profile collected during a three-voter training run. The harness verified that the profiled node was the elected leader before and after the workload. The resource trial uses three voters plus three workers. The table tracks one `Raft::client_write` instrumentation counter per build through the weighted merge. Each listed counter's merged value equals its leader input times the merge multiplier of 10. LLVM emitted block-frequency output for the matching function in every byte-identical release replay. [Training methodology](../../PGO.md) · [Spec 14 leader training record](../2026-12-04-hpa-pgo-arm64/training/training-leader.json)

| Build | Leader input count | Merged count | Leader share of weighted input counters |
|---|---:|---:|---:|
| [Pre-Spec 12](raw/build/pre/raft-leader-probes.json) | 353 | 3,530 | 16.66% |
| [Spec 12](raw/build/spec12/raft-leader-probes.json) | 275 | 2,750 | 6.68% |
| [Spec 13](raw/build/spec13/raft-leader-probes.json) | 287 | 2,870 | 6.66% |
| [Spec 14](raw/build/spec14/raft-leader-probes.json) | 282 | 2,820 | 6.65% |

In Spec 14, LLVM also accepted the `Cluster::propose_command` record, including a counter contributed by the leader at 564 before weighting and 5,640 after weighting. The binary crate's `LeaderHandler::leader_append_entries` had a CFG hash mismatch. Its discarded-count upper bound was 51,410, all contributed by the leader run. The evidence establishes PGO use in representative leader paths, with partial coverage of the leader's code. [Spec 14 probe and mismatch details](raw/build/spec14/raft-leader-probes.json)

The follow-up captured the profile from the elected leader in the six-node fixture and measured the refreshed build in five pairs against the qualified executable from the same revision. [Spec 14 Raft leader PGO retest](../2026-12-04-spec14-leader-pgo/README.md)
