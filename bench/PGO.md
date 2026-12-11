# Kubernetes profile-guided optimization benchmark

Train the Linux release binary with Kubernetes workloads on disposable VMs.
Use the same workload to train profiles for each revision when tracking
resource use across releases.

## Verify a benchmark binary

An existing qualification lets you check a candidate locally before launching a VM.
For the full-feature Spec 14 ARM64 release, run

```sh
python3 bench/verify_retail.py target/hpa-pgo/artifacts/release \
  --receipt bench/results/2026-12-04-feature-ablation/qualification/spec14-retail-receipt.json \
  --revision bf8ac05827df3c000d6aebf3bda29e7758b7438f
```

Success prints the approved executable SHA-256. A failed check exits nonzero.
The release workflow checks the qualified executable hash when its source-input
digest matches. On changed inputs it can build with the existing profile, so
each changed executable needs its own qualification for a release comparison.
ARM64 litek8s release phases in `bench/run.sh` and single-node and six-node
resource measurements run this check automatically before provisioning. They
recognize the qualified Spec 14 binary by default. Resource trials also check
the installed and running executable on every guest. For another PGO build,
set `BENCH_RETAIL_PGO_RECEIPT` to its reviewed receipt and
`BENCH_EXPECTED_SOURCE_REVISION` to the full commit, or put its receipt in
`raw/build/<series>/retail-receipt.json` for the release matrix. For the
upstream baseline, select the exact Public v0.2.26 revision with
`BENCH_EXPECTED_SOURCE_REVISION` or `LITEK8S_COMMIT`. Only its pinned
as-shipped executable qualifies for that baseline without PGO.

For a new qualification, review the pinned build recipe, effective optimization
flags, native musl toolchain, and profile digest. Capture LLVM applying nonzero
counts to named hot application code, retain missing and mismatched lookup counts
for both product crates, and record the resulting executable checksum. A replay
used to qualify an existing release must reproduce its checksum. Store the
receipt and evidence with trusted build records. Stripping and the ELF header
alone cannot establish how the compiler optimized the binary.
[Spec 14 compiler evidence](results/2026-12-04-feature-ablation/pgo.md)

## Build and measure releases

Place the merged `kubernetes.profdata` in `pgo/<Rust target>.profdata` in
the checkout. For example, the ARM64 Linux path is
`pgo/aarch64-unknown-linux-musl.profdata`. The Linux release workflow,
`dev/cargo build --release`, and `bench/build-linux.sh` use that profile
automatically. A clean CI checkout needs the profile in its `pgo/` directory
before it builds. An explicit profile generation or usage flag takes
precedence. The `stock` command follows the same release build defaults.
`bench/pgo-build.sh merge "$out"` writes the merged five-role profile
from `"$out/raw"` for use by the release workflow.

For resource tracking, save the PGO binary from each revision and use the
same checkout of the benchmark harness for both runs. Each bundled guest has
1 vCPU, 512 MiB of memory, an 8 GiB OS disk, and an 8 GiB data disk.

```sh
LITEK8S_COMMIT="$base_revision" LITEK8S_BIN="$base_binary" OUT="$results/base" bench/run.sh kube-crun
LITEK8S_COMMIT="$head_revision" LITEK8S_BIN="$head_binary" OUT="$results/head" bench/run.sh kube-crun
```

Keep the toolchain, musl target, release flags, guest image, and workload
settings matched. The raw results record the revision and binary checksum.
Keep each profile checksum alongside the results so PSS, cgroup memory,
guest `MemAvailable`, idle CPU, and Pod readiness can be traced to the build.

## Repeat the experiment

Use one revision and Rust toolchain for all builds, with the matching
`llvm-tools-preview` component and Python 3. With the
[Linux musl build prerequisites](../CONTRIBUTING.md#build), the host can build
the binaries directly. On macOS, use a Linux build VM on the same machine with
the same architecture as the workload guests. Copy `stock` and `train` to
the host's output directory, copy `raw/` back into the build VM for the
optimize step, then copy `optimize` back. Finish compiling before starting
the resource measurements.

```sh
export BENCH_WORK="$(mktemp -d)"
out="$BENCH_WORK/pgo"
rustup component add llvm-tools-preview
bench/pgo-build.sh stock "$out"
bench/pgo-build.sh train "$out"
bench/pgo-run.sh up
bench/pgo-run.sh warm "$out" warm-images
bench/pgo-run.sh train "$out" training
bench/pgo-build.sh optimize "$out"
bench/pgo-run.sh compare "$out" trial
python3 bench/pgo-report.py "$out" trial
bench/pgo-run.sh down
```

The VM runner uses [vm.sh](vm.sh), three disposable Ubuntu Linux guests
with the bundled benchmark profile, a private LAN, and a pinned version of
kubectl. For training-only guests, `PGO_VM_CPUS` and `PGO_VM_MEM` can give the
instrumented binary more headroom. Recreate the guests at the benchmark
profile before measuring release binaries. Use a
dedicated scratch directory. Outputs and raw profiles stay there after
`down`. Each case needs a new tag. Start with a fresh output directory after
a code, target, toolchain, or flag change. `PGO_TARGET` can select a Linux musl
target matching the guests. For release decisions, use the same target and
linker settings as the shipped build, for example the native Alpine musl
toolchain used by [release.yml](../.github/workflows/release.yml).

## What runs

The warm pass caches a BusyBox image on each node. Every case starts with
fresh data directories and retains the image cache. The runner checks that
Pod network namespaces drain and removes old Pod network interfaces so a
change in a VM's Pod CIDR cannot carry stale routes into the next case.

Training and comparison run the same five cases in this order.

1. **crun shim.** One WAL server with a local node launches one, then eight,
   real log-writing containers. The workload verifies stdout, stderr, and
   normal shim exit.
2. **Node worker.** A standalone `litek8s agent` joins an API server that
   also runs Pods. The measured guest runs the standalone agent and sends
   application requests to Service backends on both nodes.
3. **Raft follower.** Three Raft voters each run a local node. The fixture
   sends API requests to the measured follower and checks leadership on
   the first guest before and after the workload.
4. **Single node.** One API server runs WAL storage, the built-in crun node,
   and the default networking and controllers.
5. **Raft leader.** The same three-VM topology as the follower case, with
   the API traffic and measurement on the verified leader.

The selected process runs the instrumented binary during training. The
other guests run stock. During comparisons, all guests in a trial run the
same candidate binary.

Guests keep one copy of each binary. The runner checks disk headroom and
rejects a measured case if Kubernetes records a registry image pull.

The cluster workload deploys a replicated HTTP app and continuously checks
that requests by DNS name and numeric ClusterIP each reach every backend.
It rolls the template to v2, scales up, and deletes one Pod to verify
endpoint recovery. It samples Pod LIST latency on the single node, follower,
and leader over a reused client-certificate TLS connection. The Ubuntu
guests free port 53 by disabling the host resolver's stub listener so
litek8s serves DNS on both the Pod bridge and private LAN. The guest's
upstream resolver remains configured.

On Kubernetes v1.37 and later, cluster-workload training also verifies a
stable MutatingAdmissionPolicy annotation on the Deployment and resizes
the running web containers. It then uses the default built-in HPA to scale
the Deployment by one replica using Pod memory metrics. The training
reports record the policy, resized Pods, and autoscaler status.

The leader comparison runs an additional crash-recovery check after
sampling memory. It kills the leader, verifies a committed write and a
resumed watch, and restarts the server. It waits for API readiness and the
local probe's log stream to recover before checking Service traffic.
Training uses a normal shutdown to write LLVM counters.

The runner saves the measured process's profile by systemd MainPID and
captures the detached shim profiles separately. The build merges raw
profiles per role, then normalizes their total counts to approximately
**5:4:3:2:1** for **crun shim, worker, Raft follower, single node, and
Raft leader**, respectively. The merged profile guides one binary. The
weights prioritize code used by each scenario. The benchmark measures
file-backed PSS to see what the resulting layout keeps resident.

The two release binaries are compared in alternating order, with three
trials per binary per topology. The report separates the shim group, the
worker process, and each server role's API process with its local agent.
It reports idle PSS after an eight-second settle and 15-second CPU window,
sampled peak PSS during the workload, and the reading before failover.
Use the file-backed and anonymous breakdown to distinguish code residency
from allocations. The Service probe counts errors throughout the workload.
Track rollout, recovery, and tail latency alongside memory when comparing
PGO releases.

## Separate build comparisons

Place two existing binaries at `$out/base` and `$out/head` and retain a
`$out/stock` binary for warming. `bench/pgo-run.sh pair-all "$out" trial`
runs the same five measurements with those binaries. Use
`bench/pgo-report.py --paired "$out" trial` for the report. The existing
`pair` command runs only the single-node case.

For stripped benchmark binaries, save the matching executables before
removing symbols. For link-time stripping, keep the Rust build flags and
profile fixed, and replay the same linker call with symbol stripping
omitted to capture the companion. Verify the original linker call produces
the measured executable's checksum. Changing Cargo's strip profile between
builds can also change LLVM profile matching.

Measure the two companion files in bytes and pass the sizes in base, head
order to `bench/pgo-report.py --paired --unstripped-bytes "$base_bytes" "$head_bytes" "$out" trial`.
The report includes both sizes when supplied and uses the measured executable
size for existing runs.

Use the same raw profiles to test the effect of including crun-shim
training. Build `optimize-core` from the four non-shim profiles, then compare
it with the normal five-profile `optimize` binary.

```sh
bench/pgo-run.sh up single
bench/pgo-run.sh run "$out" warm single warm-shim-images
# Run this build step on the matching Linux build host with the raw profiles.
bench/pgo-build.sh optimize-core "$out"
bench/pgo-run.sh compare-shim "$out" shim-trial
python3 bench/pgo-report.py --shim "$out" shim-trial
bench/pgo-run.sh down
```

The report sums PSS across the launched shims at each container count and
shows file-backed and anonymous PSS in KiB. PSS divides resident shared
pages among the processes mapping them, so the eight-shim result measures
the live group directly. Compare both container counts before drawing
conclusions about the cost of adding another container.
