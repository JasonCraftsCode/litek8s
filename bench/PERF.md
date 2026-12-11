# Speed benchmarks

`bench/run.sh` measures footprint on a small VM (memory, idle CPU, disk). These two
measure **speed** on the local machine, no VM and no Docker:

| bench | what | run |
|---|---|---|
| `benches/micro.rs` | criterion micro-benchmarks: store create/get/update/list, WAL write and replay, watch fan-out, merge/strategic patch, JSON | `dev/cargo bench --bench micro` |
| `benches/api_load.rs` | in-process `apiserver` (WAL on disk, controllers on) under concurrent HTTP/1.1 keep-alive clients: ops/s and p50/p90/p99/p99.9 per scenario | `dev/cargo bench --bench api_load` |

## api_load

Scenarios: `create`, `get`, `get_tls` (`get` over TLS, verified against the cluster CA:
the record layer), `tls_handshake` (8 clients each opening a connection and completing a full
handshake, no resumption: X25519MLKEM768, as kubectl and agents negotiate it), `patch` (merge patch), `list_selector` (labelSelector, 100 of
1000), `list_all` (1000 ConfigMaps), `list_table` (what `kubectl get` asks for),
`watch_latency` (create → watch event), `schedule` (Deployment of 100 replicas → every
Pod created and bound to one of 5 Nodes), `rollout_under_load` (while 32 clients create
ConfigMaps, a new Deployment → its ReplicaSet exists; after `create`, on the store it grew:
how long controllers stop reacting under a burst of writes; judged by its median wait).

```bash
dev/cargo bench --bench api_load                      # compare with bench/perf-baseline.json, exit 1 on regression
dev/cargo bench --bench api_load -- list watch        # only matching scenarios
dev/cargo bench --bench api_load -- --save-baseline   # accept the current numbers
```

Env: `PERF_SECS=3 PERF_RUNS=3 PERF_CONC=32 PERF_OBJECTS=1000 PERF_REPLICAS=100 PERF_TOLERANCE=0.15
PERF_MEMORY=1` (no WAL). Each figure is the median of `PERF_RUNS` runs: a single run on
a laptop varies by ±30 % (patch: 11k–22k ops/s), enough for false alarms. On a loaded
machine (load average above half the CPUs) `api_load` warns: don't save a baseline then. Last run: `target/perf/latest.json`. The baseline is per machine:
save it on the machine you compare on (it is checked in from an Apple Silicon laptop).

## Regressions in CI

`bench/perf-baseline.json` holds one machine's numbers; it catches regressions on that
machine only. CI compares instead: `.github/workflows/perf.yml` runs
`bench/perf-compare.sh <base sha>` on every pull request. In one job, on one runner, the
base commit (a git worktree) runs `api_load -- --save-baseline` into a temporary file
(`PERF_BASELINE`), then the pull request runs against that file. A regression: ops/s down
by more than `PERF_TOLERANCE` (20 % in CI), p99 up by more than twice that (and 0.5 ms), or
any failed request. Each figure is the median of `PERF_RUNS` runs. A regression is measured
again (base, then head) and the job fails only if the same scenario regressed in every
attempt: on a busy machine identical code flagged a different scenario each time. The tables
are in the job summary.

Locally, against any ref:

```bash
bench/perf-compare.sh main
```

A base from before `PERF_BASELINE` existed has nothing to compare with: the script says so
and exits 0.

## Paired API report

```bash
PERF_WORK=bench/.work bench/perf-compare.sh --pairs 3 main
```

`--pairs N` runs exactly `N` pairs (at least 3), even if the first comparison
passes. It uses the same regression thresholds and exits 1 if a scenario
regressed in every pair. An incomplete benchmark or a base without a comparable
benchmark also exits nonzero. `PERF_ATTEMPTS` applies when `--pairs` is absent.

The script prints the results directory (a new `api-pairs.*` directory under
`PERF_WORK`, or a temporary directory if unset). Each `base-N.json` and
`head-N.json` contains that benchmark invocation's measurements, including
request counts and errors. The matching `.txt` files contain command output,
and `regressed-N` lists the scenarios that regressed in the pair. `metadata.txt`
records Git SHAs, whether the head has tracked changes, the host, benchmark
settings, tool versions and commands.

`report.md` gives the median and min–max range across pairs for throughput,
request p99 and write-to-watch latency. It shows the difference between the
base and head medians as well as the median and min–max of the individual pair
deltas, all in the metric's own units. The measurements for each pair already
summarize `PERF_RUNS` runs where the benchmark supports repetitions. To regenerate
the report, run `python3 bench/perf-report.py <results-directory> <pair-count>`.

## micro

Criterion prints the change against the previous run. Named baselines:
`dev/cargo bench --bench micro -- --save-baseline main`, then `-- --baseline main` on a branch.
Quick pass: `-- --warm-up-time 1 --measurement-time 3`.

## Workflow

1. `--save-baseline` on main.
2. Change code; rerun the scenario you target (`dev/cargo bench --bench api_load -- list`).
3. Profile hot spots: `cargo flamegraph --bench api_load -- list_all` or `samply record`.

## Kubernetes PGO

[PGO.md](PGO.md) describes the release-build comparison on a Linux worker,
a single control plane, and the elected leader of a three-node cluster.
It exercises Deployment rollouts, Service traffic, scaling, and recovery
with real Pods.
