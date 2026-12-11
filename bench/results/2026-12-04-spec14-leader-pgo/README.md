# Spec 14 Raft leader PGO retest

This comparison holds the source revision and native ARM64 release configuration fixed. The control is the qualified Spec 14 executable. The second executable uses a profile collected afresh from the same source, `bf8ac05827df3c000d6aebf3bda29e7758b7438f`. The instrumented executable is the retained optimized Spec 14 training build. [Original release study](../2026-12-04-verified-release-resource/README.md) · [Training executable checksums](raw/build/training-inputs.sha256)

## Result

The refreshed build reduced Raft leader PSS in all five pairs. Leader medians were **26.57 MiB idle and 28.69 MiB peak**, compared with **31.10 and 33.07 MiB** for the qualified Spec 14 control. The median within-pair reductions were **4.75 MiB idle** and **4.38 MiB peak**. Shipped Public v0.2.26's previously verified leader medians were **26.66 and 28.05 MiB**. [Paired results](raft-leader.md) · [Leader chart](raft-leader.html) · [All role measurements](measurements.md)

The refreshed single-node server measured **18.45 MiB idle and 18.70 MiB peak** across five trials. The qualified control measured **19.19 MiB idle and 19.42 MiB peak**. All five pairs passed, with 410 one-second samples and 1,200 completed workload requests. [Single-node trials](raw/trials/single/)

All ten six-node trials passed. Those runs produced 2,460 samples and 7,200 successful workload requests, with no service restarts or guest OOM kills. The trial executable hashes and underlying PSS samples reproduce the report. [Raw measurement trials](raw/trials/)

## Profile collection

The pinned revision's historical harness captured the crun shims, cluster worker and Raft follower. It ran warm and train cases with 1 vCPU, 512 MiB RAM, and 8 GiB disks. The matched-resource harness captured the standalone WAL server and the Raft leader in the six-node fixture. In the six-node capture the five peers ran the qualified stock executable. The harness checked the instrumented executable through `/proc/<pid>/exe`, validated the leader and Raft term across sampling, and exported the profile for that same PID after a clean shutdown. [Historical role records](raw/training/historical/) · [Standalone and leader attempts](raw/training/)

The merge uses the qualified recipe's relative priorities of 5 for the shim, 4 for the worker, 3 for the follower, 2 for the standalone server and 1 for the leader. [Merge log](raw/build/merge.log)

## Compiler verification

The optimized refreshed executable and its diagnostic replay both have SHA-256 `4ec312a46c0b1a3e7cbb1add69f10172787b79587ea258a4845aaad165a2240a`. LLVM accepted the refreshed leader's `Raft::client_write` and `Cluster::propose_command` records. The largest verified proposal counter was 359 in the leader-only profile and 3,590 after weighting. The binary crate's `LeaderHandler::leader_append_entries` still reported a CFG mismatch. All 39,800 weighted counters for that rejected record came from the six-node leader. [Refreshed release receipt](raw/build/spec14-refresh/provenance.json) · [Leader probes and rejected lookup](raw/build/spec14-refresh/leader-profile-use.json)

## Reproduce

1. Extract the full pinned source archive to a disposable tree. Prepare the optimized instrumented and qualified stock binaries under `SCRATCH/roles` as `train` and `stock`. Check the recorded hashes. Run the historical `bench/pgo-run.sh up`, then `bench/pgo-run.sh run OUTPUT warm ROLE warm-ROLE` and `bench/pgo-run.sh run OUTPUT train ROLE train-ROLE` for `shim`, `worker` and `follower`, with `OUTPUT` set to `SCRATCH/roles`. Run `bench/pgo-run.sh down` when those profiles have flushed.
2. Put the pinned image and caches under `SCRATCH/trials` with the layout in the original release study. Run `python3 train-matched.py SCRATCH` from this directory to collect the standalone and leader profiles.
3. On the pinned native ARM64 Rust 1.90 Alpine builder, copy the fresh raw profiles into `WORK/results/raw`. Install `llvm-tools-preview` and run the pinned source's `PGO_TARGET=aarch64-unknown-linux-musl bench/pgo-build.sh merge /results` with `WORK/results` mounted at `/results`. Transfer all five role profiles and the combined profile to `SCRATCH/roles`.
4. Run the original study's native build script in `retail optimize` and `retail diagnose` modes with the combined profile. Keep both executables and both logs, along with the compiler evidence under `raw/build/spec14-refresh`. Run `python3 qualify.py SCRATCH` to check the release identity and leader counts. Place the qualified release and refreshed builds at `SCRATCH/bin/spec14/litek8s` and `SCRATCH/bin/spec14-refresh/litek8s`.
5. Run `python3 run-comparison.py SCRATCH`. It runs five single-node and five six-node pairs, alternates build order, and resumes from completed trials. The scenario and release viewers use the refreshed series once both topologies are complete.

[Matched fixture](raw/fixture.json) · [Release build receipts](raw/build/) · [Trial results](measurements.md) · [Raw measurement trials](raw/trials/)
