# Procedure

This is a checkout experiment on one server with an in-process node agent.
It does not replace the [multi-role release qualification](../../PGO.md).
The committed release profiles and defaults are unchanged.

## Inputs

- Baseline `28fdd56c`, candidate `ede75e21`. Both identify as 0.2.29.
  Each row uses the default features. The Docker socket, gateway, external
  image policy, microVM runtime and agent client are inactive during sampling.
- Apple M4 Max, 16 cores and 128 GiB RAM. Each fresh QEMU/HVF guest got
  one ARM64 CPU, 512 MiB RAM, no swap and separate 8 GiB OS and data disks.
  Ubuntu 24.04, kernel 6.8.0-147-generic and crun 1.14.1-1. See
  [fixture hashes](fixture.sha256) and [Rust toolchain](toolchain.txt).
- Pinned BusyBox manifest
  `sha256:bd44eb136a95dcc8dc58995e43abc40a413f2e8e3d4a2aae6bccbe94686acb05`.
  The preloaded image removes registry latency. The local fixture verifies
  the expected SHA-256 of the installed and running server and separately
  checks its sibling shim. It does not accept a release receipt in local
  comparison mode.

## Build and training

Use the same Rust 1.99.0 toolchain for profiling and optimization, Zig 0.15.2
for the native C dependencies and Rust LLD to link the musl target.
Set `LITEK8S_RELEASE=1`, `CARGO_PROFILE_RELEASE_STRIP=symbols` and
`LITEK8S_SHIM_PROFILE=off`. Build the independent shim without the server
instrumentation flags. For the main binary, the essential commands are below.
Use a separate output tree for each profile and run the guest training
workload between instrumentation and merge.

```sh
target=aarch64-unknown-linux-musl
RUSTFLAGS="-Cprofile-generate=/tmp/lk-prof" dev/cargo rustc --locked --release \
  --target "$target" --bin litek8s -- --cfg litek8s_pgo_training
# Copy the server's own raw profile from the training guest after shutdown.
"$LLVM_PROFDATA" merge server.profraw -o indexed.profdata
RUSTFLAGS="-Cprofile-use=$PWD/indexed.profdata" dev/cargo build --locked --release \
  --target "$target" --bin litek8s
```

The first comparison used an equal-weight merge of baseline training and
an intermediate source tree from before review. The second trained each
exact source tree separately with the same workload. Each profile metadata
file records executable and counter hashes, positive LLVM block counts for
a named application function and the number of control-flow mismatch
warnings. LLVM discards counters for mismatched functions. The probes
verify the optimizer received counts, and are not a coverage percentage.
The training pass is excluded from the measured results.

The extra link experiment used [order.py](order.py) to sort symbols with
nonzero counters by their highest observed block count, breaking ties by
symbol name. It used the same optimized objects as the normal PGO build.
Each LLD reproduction archive first had to relink byte-for-byte identically
without reordering. In its extracted directory, the extra link uses

```sh
python3 /path/to/order.py "$LLVM_PROFDATA" "$PROFILE" > hot.txt
"$RUST_LLD" -flavor gnu @response.txt --symbol-ordering-file=hot.txt \
  --no-warn-symbol-ordering -o litek8s
```

A symbol can be inlined, internalized or missing at link time. The count
in the metadata is the number of requested names. Results apply only to
this workload and CPU. Do not promote the ordering to the release without
testing the other roles.

## Sampling

Each condition has three fresh guests. The paired conditions were launched
together, with separate SSH ports, VM directories and data disks. The
three pairs in the first comparison ran concurrently. For the second,
four conditions per group were started together with six seconds between
groups. The trials share a physical host. Differences below the observed
spread need additional independent runs.

After readiness and settling, record 16 samples at one-second intervals
on an empty node and again with one Ready HTTP Pod. Then add one Deployment
replica and send 120 requests over 24 seconds, recording 25 samples. Check
workload readiness and restarts, binary identity, PID and start ticks,
sample cadence, shim presence, service OOM kills, request count and VM
teardown. Restrict sample intervals to 0.8–1.2 seconds. Take median
idle memory and maximum load memory within a trial. Guest available RAM
uses the median for all phases. CPU is service cgroup usage divided by
elapsed monotonic time, as a percent of one vCPU. Process PSS excludes
the standalone shim and workload. Individual peak counters need not occur
at the same instant. Report the median across trials and retain each trial
in the CSV. A paired change is the median of the three within-group
differences.

The sample archives contain per-second counters and identity and completion
evidence. They omit service journals, keys and kubeconfigs. The first also
contains the two independent functional monitor trials. See
[review notes](review.md) for the live functional checks.

## Repeating one measurement

Use a temporary source copy containing the benchmark harness at
`ede75e21`. The [measurement patch](harness.patch) adds the empty-node
phase, separate shim validation and PSS breakdown to the resource-trial
path. Apply it only to that temporary copy. Keep each input set in a new
working directory with the paths from [fixture.sha256](fixture.sha256).
Verify all three hashes there first. Use the server's absolute path and
place the shim beside it. The expected executable hashes must come from
the build, before copying to the VM. Leave remote-host overrides unset.
For example, for one trial on a Mac with QEMU and HVF available, run in
the temporary checkout with these variables set.

```sh
git apply "$REPORT_DIR/harness.patch"
export BENCH_VM_ARCH=arm64 LITEK8S_ARCH=arm64
export BENCH_RESOURCE_TRIAL=1 LOCAL_BUILD_COMPARISON=1
export BENCH_EXPECTED_WORKLOAD_IMAGE=docker.io/library/busybox@sha256:bd44eb136a95dcc8dc58995e43abc40a413f2e8e3d4a2aae6bccbe94686acb05
export BENCH_IMAGE_SHA256=50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e
export BENCH_WORK="$INPUT_DIR" OUT="$NEW_OUTPUT" PORT_KUBECRUN="$UNUSED_PORT"
export LITEK8S_BIN="$SERVER" LITEK8S_COMMIT="$REVISION"
export BENCH_EXPECTED_BINARY_SHA256="$SERVER_SHA" BENCH_EXPECTED_SHIM_SHA256="$SHIM_SHA"
bench/run.sh kube-crun
```

For training only, also export `BENCH_TRAIN_PROFILES` with a new directory
and select the raw profile with the PID in the final running identity
record. The archive includes the profiles of other processes as well.
