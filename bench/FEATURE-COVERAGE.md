# Feature execution during benchmarks

Use a source-instrumented build to see which parts of CSI, external etcd, CRI, Dynamic Resource Allocation (DRA), HPA, the scale subresource and RolloutPolicy execute. The report covers the lifetime of the API server process, including its controllers and in-process crun node agent. The ordinary benchmark uses the release build.

## Run

Build on Linux for the guest architecture using the same checkout as the analyzer. Install the LLVM tools for the build's Rust toolchain on the analysis host. The build wrapper uses the same release target as the other benchmark builds.

```bash
rustup component add llvm-tools-preview
bench/pgo-build.sh coverage "$PWD/target/feature-coverage"

BENCH_FEATURE_COVERAGE=1 BENCH_CHECK_UNUSED=1 \
  LITEK8S_BIN="$PWD/target/feature-coverage/coverage" \
  OUT="$PWD/target/feature-coverage/nginx" bench/run.sh kube-crun
```

The kube-crun fixture starts with an empty store and runs nginx Deployments directly on crun. It uses one vCPU, 512 MiB of RAM and two 8 GiB disks by default. To measure Helm-driven Argo CD installs, select `argocd-litek8s` and a fresh `OUT`. Set `ARGO_VM_CPUS=1 ARGO_VM_MEM=512 BENCH_DISK=8G BENCH_DATA_DISK=8G` for the small-host fixture. Chart changes can legitimately activate features. Omit `BENCH_CHECK_UNUSED` for exploratory or feature-positive runs.

The runner stops the service to flush LLVM counters, checks the hash of the running executable against the host binary and saves the main process profile. Container shims, separate servers or agents, external plugins and Helm's own process have separate lifetimes. A coverage build changes binary size, timing and memory use. Use the stock build for performance comparisons.

## Read the report

`<phase>.feature-coverage.json` contains distinct executed lines and all LLVM-mapped lines per feature and per file. Each file has inclusive executed line ranges and counters at named function declarations. The totals cover the dedicated implementation files listed in [the analyzer](feature-coverage.py). Shared request routing, generated dependencies and code without a coverage mapping fall outside those totals. A line hit once and a line hit a million times both add one to the numerator. Use the counters to investigate frequency, and a CPU profile to investigate cost.

`--check-unused` requires evidence that both Deployment reconciliation and crun container startup ran. On this particular fixture it rejects execution in normally untouched modules and unexpected mapped function declarations in the modules that handle idle checks. The allowed functions include old-state safety checks, Pod claim/finalizer checks and API-type dispatch. Changing a branch inside an allowed function can still change behavior. Inspect the executed ranges or the full source annotation when reviewing such a change.

For an existing capture, including one from a feature-enabled workload, use the exact executable and source checkout that produced it. Set `LLVM_COV` and `LLVM_PROFDATA` if the matching tools are outside the selected Rust toolchain.

```bash
python3 bench/feature-coverage.py "$binary" "$raw" --output feature-coverage.json
llvm-profdata merge -sparse "$raw" -o run.profdata
llvm-cov show "$binary" -instr-profile=run.profdata src/kube/controllers/dra.rs
```

Passing more than one raw profile reports their union and sums counters. Keep unrelated workloads separate to attribute hits to each run. The build uses Rust source coverage and the existing training-build SIGTERM handler in [main.rs](../src/main.rs). PGO training profiles use a different instrumentation mode. [Rust source-based coverage](https://doc.rust-lang.org/rustc/instrument-coverage.html)

[Measured runs with nginx, Helm, DRA, HPA and RolloutPolicy](results/2026-12-04-feature-coverage/README.md)
