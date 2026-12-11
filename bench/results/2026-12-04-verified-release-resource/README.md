# Verified ARM64 release resources

[Scenario charts](../2026-12-04-matched-resource/viewer/index.html) · [Charts by release](../2026-12-04-matched-resource/viewer/release.html) · [Trial results](measurements.md) · [Summary data](../2026-12-04-matched-resource/viewer/data.js) · [CSV](summary.csv) · [Raw trials and build receipts](raw/) · [Earlier diagnostic charts](../2026-12-04-matched-resource/viewer/diagnostic-index.html)

Shipped Public v0.2.26 is the baseline. The program's release build, profile evidence and executable identity are recorded by revision. The chart data includes an observation only after the approved host, installed guest and running executable hashes agree and the trial completes teardown.

Each fresh Ubuntu 24.04 ARM64 VM has 1 vCPU, 512 MiB RAM, an 8 GiB OS disk and an 8 GiB data disk. The fixture uses QEMU 11.1.1 with HVF, Linux 6.8.0-147-generic, crun 1.14.1-1 and a preseeded digest-pinned BusyBox image. Each node has one resident Pod. The load phase creates one additional Deployment replica per node and sends 120 HTTP requests to each resident Pod. Single-node runs use WAL and local crun. Six-node runs have three voting Raft servers and three workers. [Fixture and cache checksums](raw/fixture.json)

Idle PSS is the median of 16 one-second samples. Peak PSS is the maximum of 25 samples. CPU reports full-window consumption at idle and the highest sampled one-second rate under load, as a percentage of one core. Service memory uses cgroup v2 `memory.current`. Guest MemAvailable uses the idle median and the load minimum. Each listed range and median aggregates the observations for a single role and phase. Deployment readiness is elapsed time from load onset to all additional replicas becoming Ready.

## Observed release differences

Across five trials, Spec 14's single-node median server PSS was **19.04 MiB idle and 19.17 MiB peak**, both **3.41 MiB below** shipped Public at **22.46 and 22.59 MiB**. All four single-node medians were within 0.11 MiB of their values in the earlier verified comparison. [Trial results](measurements.md) · [Earlier verified measurements](../2026-12-04-feature-ablation/README.md)

In the six-node fixture, Spec 14's Raft leader median was **31.08 / 32.94 MiB**, **4.42 / 4.89 MiB above** Public. Its followers were **2.25 / 1.57 MiB below** Public and its workers were **2.27 / 2.21 MiB below** Public. The first Public six-node attempt recorded an HTTP reachability error. A fresh attempt with the original settings completed all 720 requests. [Failed attempt](raw/trials/six/public/round-01/20261205T004802.233790Z/run.log) · [Retry workload record](raw/trials/six/public/round-01/20261205T004933.415491Z/exercise.json)

## Reproduce

Use `git archive --format=tar.gz <full revision>` for each isolated build input. The original release workflows, independent historical qualifications, profile hashes, replay hashes and full application compiler invocations live in the row's build receipt directory. `native-pgo.sh` runs the native ARM64 musl compile and `pgo-diagnostics.py` observes LLVM profile use with compiler diagnostics. The diagnostic replay has an independent executable checksum. [Native build recipe](native-pgo.sh) · [Diagnostic wrapper](pgo-diagnostics.py)

For a retained profile, place the pinned archive at `WORK/source.tar.gz` and its merged profile at `WORK/results/kubernetes.profdata` on the native builder. Place the diagnostic wrapper alongside `WORK`. Run `bash native-pgo.sh WORK REVISION historic diagnose` for the direct-Cargo workflow or use `retail` for Spec 14. Compare `WORK/evidence/litek8s-diagnose` to the approved SHA. The expected source and profile hashes are in each build receipt. [Compiler checks and exceptions](pgo.md)

For the Pre-Spec 12 training fallback, run the `train` and `stock` modes with the same archive and native toolchain. Copy both binaries to the historical harness output directory. In the exact revision's source tree, bring up disposable guests with `bench/pgo-run.sh up`, run `bench/pgo-run.sh run OUTPUT warm ROLE warm-ROLE` for single, worker and leader, and collect profiles with `bench/pgo-run.sh train OUTPUT training`. Transfer `OUTPUT/raw/` to the builder's `WORK/results/raw/`. The `train-release` mode merges the records and builds the optimized executable. Use `diagnose` to replay that build. Store the original optimized executable and its receipt before using it in a test.

Place the approved artifacts at `BINARIES/<row>/litek8s`. Start with an empty scratch directory containing the pinned cloud image under `images/`, `resource-images.tar.gz` and `runtime-debs.tar.gz`. Put QEMU 11.1.1 on PATH. The verified runner writes new attempts and regenerates the summary after each attempt. `--topology single` selects single-node runs, and `--rounds 1` runs the first round.

```sh
python3 bench/resource-rounds.py \
  bench/results/2026-12-04-verified-release-resource BINARIES SCRATCH --verified
```

## Verification

All **50 trials** passed, with five single-node and five six-node trials per build. The accepted trials include **7,175 one-second samples** and **21,000 completed HTTP requests**, with zero service restarts or guest OOM kills. The host file, the installed guest file and the running server or agent matched the approved SHA-256 on every node. The published chart values and ranges were independently recomputed from the raw samples. Both viewer modes and both diagnostic archives passed DOM tests for filters, chart data and drill-down links.

The Public archive matches the upstream SHA256SUMS and the prescribed extracted executable checksum. Its release workflow names the `rust:1.90-alpine` tag. The historical image digest, exact compiler patch and APK versions could not be established from the signed-out job record. [Public checksum and release receipt](raw/build/public/provenance.json) · [Upstream ARM64 job](https://github.com/jairoFernandez/litek8s/actions/runs/43682009382/job/132714468905)
