# Earlier ARM64 release PGO retests

Each retest pairs an exact-source release configuration with two profiles. The control uses the original verified release-series profile. The reconstruction uses fresh profiles from the shim, worker, follower, standalone server and elected leader. The shipped Public v0.2.26 executable remains the viewer baseline. [Original release study](../2026-12-04-verified-release-resource/README.md) · [Scenario viewer](../2026-12-04-matched-resource/viewer/index.html) · [Release viewer](../2026-12-04-matched-resource/viewer/release.html) · [Spec 14 retest](../2026-12-04-spec14-leader-pgo/README.md)

The historical five-role harness at Spec 14 exercises the shim, worker and follower. The current matched fixture exercises the single-node server and the six-node Raft leader. During leader training, the five peers run the verified control. The harness records the leader's running executable and PID before and after sampling and collects the profile from that PID. The native LLVM merge normalizes input totals with relative priorities of 5, 4, 3, 2 and 1. Retained training executables are checked against their archived receipts before reuse.

Both timed topologies run five same-revision pairs, alternating build order. Each trial uses fresh ARM64 Linux guests with the original pinned image, workload cache and package cache, 1 vCPU, 512 MiB RAM, and 8 GiB OS and data disks per node. The loader publishes a refreshed build after both it and its control have passed all ten trials. Source revisions, build receipts, raw SHA-linked samples and failed attempts are kept per comparison.

Two Spec 12 attempts exited when the first load Deployment poll arrived before the controller had written its status. The driver now interprets absent status as pending and continues polling for the required Ready replicas. It retains the 24-second load window and verifies all 120 requests per node. The round-three retry completed successfully. [Failed attempts and accepted retry](spec12/raw/trials/six/spec12-refresh/round-03/)

## Results

The 60 accepted trials produced 8,610 samples and 25,200 completed requests with zero service restarts or guest OOM kills. Each build had five single-node trials and five six-node trials. The table shows median PSS in MiB, idle / peak. The paired delta is the median of refreshed minus control within each round.

| Refreshed build | Executable MiB | Single-node server | Raft leader | Leader paired Δ | Leader Δ vs shipped Public |
|---|---:|---:|---:|---:|---:|
| [Pre-Spec 12](pre/raw/build/pre-refresh/provenance.json) | 35.59 | 14.18 / 14.25 | 19.23 / 21.04 | −4.25 / −4.28 | −7.43 / −7.01 |
| [Spec 12](spec12/raw/build/spec12-refresh/provenance.json) | 42.15 | 17.09 / 17.58 | 24.83 / 26.82 | −3.93 / −3.84 | −1.83 / −1.23 |
| [Spec 13](spec13/raw/build/spec13-refresh/provenance.json) | 42.65 | 17.77 / 18.12 | 24.86 / 27.25 | −4.32 / −4.00 | −1.80 / −0.80 |

The Pre-Spec 12 follower also fell by 5.45 MiB idle and 5.17 MiB peak by paired median. Its control profile was trained on the worker, single-node server and leader. The refreshed profile adds dedicated follower and shim captures. The profiles for Spec 12 and Spec 13 used all five roles in both arms. [Original compiler and training evidence](../2026-12-04-verified-release-resource/pgo.md)

Byte-identical compiler replays accepted nonzero Raft client-write counts from all three fresh leader captures. Spec 12 and Spec 13 also accepted proposal and leader append-entries counters. There were zero missing or hash-mismatched product lookups in the application library. In the application binary, missing and mismatched product lookups were 278 and 53 for Pre-Spec 12, 433 and 51 for Spec 12, and 461 and 72 for Spec 13. [Pre-Spec 12 leader evidence](pre/raw/build/pre-refresh/leader-profile-use.json) · [Spec 12 leader evidence](spec12/raw/build/spec12-refresh/leader-profile-use.json) · [Spec 13 leader evidence](spec13/raw/build/spec13-refresh/leader-profile-use.json)

## Reproduce

Prepare the native ARM64 Docker builder and caches from the original study and put QEMU 11.1.1 on PATH. Extract the pinned Spec 14 archive to an isolated fixture checkout. Run from this directory with the source archive and retained executables in the paths named by the scripts. Build and measurement steps run in sequence.

```sh
bash train.sh RELEASE SCRATCH FIXTURE_SOURCE
bash build.sh RELEASE SCRATCH BUILDER_WORK FIXTURE_SOURCE
python3 qualify.py RELEASE SCRATCH
python3 run-comparison.py RELEASE SCRATCH
```

Use `pre`, `spec12` or `spec13` for `RELEASE`. Pass absolute scratch and builder paths. The qualifier needs LLVM readers compatible with Rust 1.90's LLVM 20 output. `build.sh` records the merged profile checksums and compiles the optimized artifact and its independent diagnostic replay. Scratch retains the raw training profiles, merged profile and immutable optimized executable. `run-comparison.py` continually writes the summary in the release's result directory and publishes both viewer pages after validating the full matrix.

## Completed retests

- [Pre-Spec 12 paired results](pre/paired.md) · [Measurements](pre/measurements.md) · [Raw trials and build receipts](pre/raw/)
- [Spec 12 paired results](spec12/paired.md) · [Measurements](spec12/measurements.md) · [Raw trials and build receipts](spec12/raw/)
- [Spec 13 paired results](spec13/paired.md) · [Measurements](spec13/measurements.md) · [Raw trials and build receipts](spec13/raw/)
