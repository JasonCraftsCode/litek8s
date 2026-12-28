# Kubernetes profile-guided optimization benchmark

Train the Linux release binary with Kubernetes workloads on disposable VMs.
Use the same workload to train profiles for each revision when tracking
resource use across releases.

Train and merge the server profiles on each target architecture using
Rust 1.100.1 and LLVM 23.1.5 in the [pinned Alpine image](../dev/release/rust-musl-image).
Install the matching `llvm-tools-preview` component inside that image.
When changing compilers, start with a clean output directory and remove
any stale decompressed profile from the build checkout. The release
wrapper selects an existing `.profdata` file automatically. Keep the
previous executable and its sibling shim for comparisons.

The release profile sets `opt-level = "s"` and `codegen-units = 1` for both
instrumentation and profile use. No environment overrides are needed. When
testing other settings, apply the same overrides to both builds and keep a
separate output directory and merged profile per target and configuration. [Rust's PGO guide](https://doc.rust-lang.org/rustc/profile-guided-optimization.html)
recommends matching code generation flags. [LLVM checks each function](https://llvm.org/doxygen/PGOInstrumentation_8cpp_source.html)
and can discard counters when the control flow changes. A successful link
with a reused profile does not establish coverage. Compare the reused and
fresh profiles at the same level to isolate the effect of retraining.

## Verify a benchmark binary

Use the [native release records](results/2026-12-28-plugin-pgo/README.md)
and diagnostic replay to check the Rust 1.100.1 binary before launching a VM.

```sh
python3 bench/verify_retail.py target/musl/aarch64-unknown-linux-musl/release/litek8s \
  --receipt bench/results/2026-12-28-plugin-pgo/arm64/receipt.json \
  --revision 3ca9ac3262e73af30bbed2a4c04b6adb9530850c
```

For x86_64, pass `--target x86_64-unknown-linux-musl` and an explicit
receipt with a native compiler host and matching profile in its provenance.
The default target is ARM64. The verifier checks the native compiler,
profile, `opt-level=s` and `codegen-units=1` for the new receipts. It still
accepts historical level 3 records.

```sh
python3 bench/verify_retail.py target/musl/x86_64-unknown-linux-musl/release/litek8s \
  --target x86_64-unknown-linux-musl \
  --receipt bench/results/2026-12-28-plugin-pgo/amd64/receipt.json \
  --revision 3ca9ac3262e73af30bbed2a4c04b6adb9530850c
```

For the historical full-feature Spec 14 ARM64 release, run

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

On the native build host, merge the training data and install both outputs.
Use `merge` and `kubernetes` for ARM64, or `merge-microvm` and
`kubernetes-microvm` for AMD64. Run from the checkout with an absolute
`$out` path and the same toolchain used for training.

```sh
set -eu
target=$(dev/cargo --print-target)
case "$target" in
  aarch64-unknown-linux-musl) mode=merge; name=kubernetes ;;
  x86_64-unknown-linux-musl) mode=merge-microvm; name=kubernetes-microvm ;;
  *) exit 1 ;;
esac
bench/pgo-build.sh "$mode" "$out"
cp "$out/$name.profdata" "pgo/$target.profdata"
(cd pgo && sha256sum "$target.profdata" > "$target.profdata.sha256")
digest=$(cut -d ' ' -f1 "pgo/$target.profdata.sha256")
mkdir -p dev/pgo/roles
cp "$out/$name.roles.gz" "dev/pgo/roles/$digest.gz"
gzip -nc "pgo/$target.profdata" > "pgo/$target.profdata.gz"
```

The release workflow decompresses and verifies the profile. Local
`dev/cargo build --release` and `bench/build-linux.sh` use the decompressed
profile automatically. Explicit profiling flags take precedence. Update
the qualified source and executable checksums after verifying the build.
The merge also creates a separate `shim.profdata` for experiments. Release builds
use a stock monitor because the [trained shim](results/2026-12-15-standalone-pgo/shim.md)
increased PSS. To reproduce the trained arm set
`LITEK8S_SHIM_PROFILE="$out/shim.profdata"` on a release build. Use
`LITEK8S_SHIM_PROFILE=off` for the control. Each stage produces a server
named after the stage and a companion named `<stage>.shim`. For manual
deployment rename these to `litek8s` and `litek8s-shim` in one directory.

For resource tracking, save the server and sibling shim from each revision and use the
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

## Function ordering

For Linux musl releases with a server profile, `dev/cargo` selects the Rust
toolchain's LLD linker. The main binary gets a probe link to find surviving
function sections. The [linker wrapper](../dev/pgo/rust-lld) ranks them by
the highest nonzero block count per function, breaking ties by symbol name.
Exact matches take priority. For legacy Rust names whose trailing hash changed,
a path can match a single surviving implementation. Ambiguous paths are
skipped. The build checks the final link map against the requested order.
An empty match or a layout mismatch fails the build.

Both server profiles ship with a [role map](../dev/pgo/roles) keyed by the
uncompressed profile SHA-256. The linker groups hot functions shared by
workers and servers first, followed by worker functions, follower functions
and the remaining functions. It preserves frequency order within each group.
The `optimize*` modes use the freshly generated map. Use
`LITEK8S_PGO_ROLES=off` to measure frequency ordering alone or set the
variable to an explicit map path.

Older profiles can also have a [list of additional functions](../dev/pgo/coverage)
measured during a paced three-voter run. These hints apply only to the exact
profile used to collect them. Set `LITEK8S_PGO_ORDER=profile` to suppress
those hints independently of the role map.

To refresh the list, use the [native fixture](../docs/spec16-qualification.md#repeating-a-trial)
and a fresh build from `bench/pgo-build.sh train`. Put the instrumented
server and a standalone release monitor in `$training` under their usual
names. Supply a new absolute work directory and an unused capture directory.
Build the list on the training target with its matching LLVM tools.

```sh
SPEC16_TRAINING_DIR="$out/voters" SPEC16_BURSTS=6 \
  bench/spec16-native.sh paced "$training" "$out/training.json.gz"
target=$(rustc -vV | awk '/^host:/ {print $2}')
tools="$(rustc --print sysroot)/lib/rustlib/$target/bin"
python3 dev/pgo/workload.py --llvm-profdata "$tools/llvm-profdata" \
  --profile "pgo/$target.profdata" --output "$out/hints" "$out"/voters/pgo*.profraw
```

The generator refuses to overwrite a list. Compare the new list in a
scratch checkout before replacing the matching file in `dev/pgo/coverage`.
Use a release server for all measurements. Compare executable PSS,
anonymous PSS, faults, CPU per write and tail latency on the same machine.
Exclude any trial with missed writes. Report reclaim separately.

Install Python 3.9+ and the matching Rust LLVM tools. To compare builds on
Linux with the same profile and linker, use separate target directories.

```sh
rustup component add llvm-tools-preview
export LITEK8S_PGO_PROFILE="$out/kubernetes.profdata"
export LITEK8S_RELEASE=1 CARGO_PROFILE_RELEASE_STRIP=symbols
CARGO_TARGET_DIR="$out/ordered" dev/cargo build --release --locked --bin litek8s
LITEK8S_PGO_ORDER=off CARGO_TARGET_DIR="$out/control" \
  LITEK8S_SHIM_RUSTFLAGS="" RUSTFLAGS="-Clinker=rust-lld" \
  dev/cargo build --release --locked --bin litek8s
```

`LITEK8S_PGO_PROFILE` selects a server profile in place of the checkout
default. With `LITEK8S_PGO_ORDER=off`, the wrapper keeps compiler PGO and
leaves linker selection to Cargo. Explicit Rust profiling or coverage flags
continue to bypass automatic profile selection and ordering. Training, the
standalone monitor and the VMM use separate build paths.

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
fresh data directories and retains the image cache. The service bind-mounts
that case's private kubelet directory at `/var/lib/kubelet`. Its plugin
ownership records belong to the matching node directory. Reusing only the
kubelet directory can leave the next agent unable to claim the plugin paths.

Before training, the runner checks the policy and negotiated CSI, DRA and
device plugin capabilities of every Ready node, including peers. Each
training result records `plugin_capabilities` by node name. A missing or
inactive integration fails the case before the runner collects counters.
Use a new output directory when retraining to exclude old raw profiles.

The runner waits for Pod network namespaces to drain and removes old Pod
network interfaces so a change in a VM's Pod CIDR cannot carry stale routes
into the next case.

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
The probe and log reader share the leader guest's clock. The runner uses
timestamped replies from the recovery window to verify DNS and ClusterIP
traffic to all backends. It records whether the probe container restarted.
In that case the replacement's log only covers part of the outage.
Training uses a normal shutdown to write LLVM counters.

The runner collects the measured server profile by systemd MainPID.
The server profile weights worker, Raft follower, single node and Raft
leader counts in the ratio **4:3:2:1**. For shim training, the stock agent
starts instrumented monitors. The eight monitor profiles merge separately
so server and monitor counters never share a profile. Other training roles
use a stock monitor.

The two release binaries are compared in alternating order, with three
trials per binary per topology. The report separates the shim group, the
worker process, and each server role's API process with its local agent.
It reports idle PSS after an eight-second settle and 15-second CPU window,
sampled peak PSS during the workload, and the reading before failover.
Use the file-backed and anonymous breakdown to distinguish code residency
from allocations. The Service probe counts errors throughout the workload.
Track rollout, recovery, and tail latency alongside memory when comparing
PGO releases.

Each API trial warms up with 20 Pod LISTs and measures 200 more with a
10 ms pause after each request. Set `PGO_LIST_SAMPLES=1500` for a longer
tail latency check. The allowed range is 200–10,000. A value above the
default also saves individual timings in `list_pods.paced_ms`. Use the
same count for both builds. The paced samples determine p50 and p99.

Set `PGO_LIST_BATCH=3000` during a comparison to follow the paced Pod
LIST samples with 3,000 requests on the same authenticated TLS connection.
The default is zero and the limit is 100,000. Every response must contain
Pods. The report separates elapsed time from service cgroup CPU time per
request. The latter includes concurrent work by the measured server and
excludes the driver, workload and monitors. For followers it covers only
the local process. The runner checks the cgroup membership at both batch
boundaries, verifies the service executable and records its hash. Keep the
batch size fixed across the comparison. Leave it unset during training.

To measure growth with the number of idle Pods, warm a disposable single
node and stage both binaries with their respective standalone monitors.
Run `bench/pgo-run.sh run "$out" base capacity cap-base-1` and
`bench/pgo-run.sh run "$out" head capacity cap-head-1`. Use a fresh tag
on each repeat. Each case grows from 1 to 5 to 20 sleeping Pods, accounts
for the server and monitors separately over 15 seconds at each step, and
checks the number of Pods in every LIST response. This case defaults to
1,000 unpaced requests per step. It also verifies empty Pod and monitor
lists 15 seconds after deletion and records the remaining server PSS.
Results are in `$out/results/<tag>.json`. These steps measure the specified
workload only. Establish saturation separately.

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

To isolate monitor training, compare `optimize-core` (stock monitor)
with `optimize` (trained monitor). Both use the same four server roles.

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
shows file-backed, anonymous and shared-memory PSS in KiB. The installed
monitor maps file-backed executable pages. All components are already
included in total PSS. Compare like-for-like static PIE builds and verify
the monitor executable via `/proc/<shim-pid>/exe` before comparing runs.
PSS divides resident shared
pages among the processes mapping them, so the eight-shim result measures
the live group directly. Compare both container counts before drawing
conclusions about the cost of adding another container. See the
[standalone monitor comparison](results/2026-12-15-crun-shim/README.md)
for direct OCI measurements against conmon and conmon-rs.

## Bundled microVM guest

The guest PGO stage requires a disposable Linux amd64 outer VM with working
nested KVM. The fixture opens `/dev/kvm`, creates a VM, and checks the running
Pod's `microvm://` identity, the VMM's KVM descriptor, and the guest boot ID
before recording results. Training runs exec and log streams, then deletes the
Pods. The node saves the guest service's profile after guest workload teardown
and before stopping the VMM. The guest profiles are isolated from the host
agent and crun shim profiles.

On the matching Linux build host, build the instrumented executable, the
pinned VMM, and the guest assets from the exact instrumented executable. The
outer VM uses that same executable for its node agent. Use a fresh `BENCH_WORK`
for the fixture.

```sh
export BENCH_WORK="$(mktemp -d)"
export CARGO_PROFILE_RELEASE_STRIP=symbols
out="$BENCH_WORK/pgo"
bench/pgo-build.sh stock "$out"
bench/pgo-build.sh train "$out"
dev/microvm/build-vmm.sh "$out/litek8s-microvm-vmm"
release=$("$out/train" --version | awk '{print $2}')
python3 dev/microvm/guest-assets.py build "$out/microvm-assets/train" --release "$release" --litek8s "$out/train" --shim "$out/stock.shim"
PGO_VM_MEM=2048 bench/pgo-run.sh up
bench/pgo-run.sh warm "$out" warm-images
PGO_MICROVM_MEMORY_LIMIT=512Mi bench/pgo-run.sh train-with-microvm "$out" training
bench/pgo-build.sh optimize "$out"
bench/pgo-build.sh optimize-microvm "$out"
```

For release evidence, use the pinned native musl image and release environment
from the [release workflow](../.github/workflows/release.yml). Extract the
six-role release archive into an empty directory. Compare its executable,
helper and guest manifest byte for byte with the measured six-role files.
A binary built with different strip settings changes both the package size
and the guest root disk.

Each measured VM generation must have a zero helper wait status in
`helper_wait_status`. The runner rejects missing receipts, unexpected VM
generations, nonzero exits and forced kills, even if a guest profile was
collected and all cgroups have emptied.

`merge-microvm` and `optimize-microvm` add the guest service to the server
profile. Their priorities for guest, worker, follower, single node and leader
are **9:8:6:4:2**. Both comparison arms use the same separately trained
monitor. Use `bench/pgo-run.sh run "$out" train
microvm guest-training` to add the guest role to an existing matching training
run. The guest-trained server profile is `$out/kubernetes-microvm.profdata`. The guest
training workload defaults to a 512 MiB memory limit. Comparison workloads
default to 128 MiB. Set `PGO_MICROVM_MEMORY_LIMIT` to use a different limit.

Build assets for both comparison executables. Recreate the outer guests at a
single documented size of at least 2 GiB for both series. For warm trials,
preload the same registry manifest used by the cold trial. An image imported
from an archive can have a different manifest even when its layers match. Choose resource requests and replica counts that fit the outer node
and retain the same settings across the compared roles and builds.

```sh
for build in optimize optimize-microvm; do
  python3 dev/microvm/guest-assets.py build "$out/microvm-assets/$build" \
    --release "$release" --litek8s "$out/$build" --shim "$out/$build.shim"
done
bench/pgo-run.sh down
PGO_VM_CPUS=2 PGO_VM_MEM=2048 bench/pgo-run.sh up single
bench/pgo-run.sh run "$out" warm single compare-warm-images
export PGO_MICROVM_SHARED_CLASS=/path/to/shared-runtimeclass.yaml
for cache in warm cold; do
  for replicas in 1 3; do
    for runtime in crun dedicated shared; do
      tag="$runtime-$cache-$replicas"
      PGO_MICROVM_CACHE="$cache" PGO_MICROVM_REPLICAS="$replicas" \
        bench/pgo-run.sh compare-microvm "$out" "$tag" "$runtime"
      python3 bench/pgo-report.py --microvm "$runtime" "$out" "$tag"
    done
  done
done
bench/pgo-run.sh down
```

Each comparison uses three runs per executable in alternating order. The
benchmark creates a Deployment and ClusterIP Service. After the initial
Pods reach Ready and the idle and exec/log samples finish, it changes the
Deployment template with `maxSurge: 1` and `maxUnavailable: 0`. The three-second
`minReadySeconds` gives the sampler time to observe the old and replacement
Pods Ready together. A cold trial starts with an empty image store for the
initial deployment. The runner rejects pre-existing layers and verifies
the downloaded registry manifest against the running Pods’ image IDs.
It records Kubernetes pull events separately, since the bundled agent
can complete a registry transfer without emitting a Pulling event.
The rollout reuses the image from the initial deployment.

The report gives p50 and p95 times from the initial apply or rollout update to
Pod Ready. It records host agent, host VMM, and guest litek8s PSS separately
during idle and exec/log load, including file-backed and anonymous breakdowns
for both litek8s processes. During rollout, it reports peak sampled host and
VMM working set above the empty baseline and above the pre-rollout steady
workload. The VMM figures use the parent cgroup, whose cumulative CPU counter
includes CPU use by VMMs that have already exited. The raw JSON keeps the
sample timestamps, Ready and VM counts, initial and replacement Pod UIDs,
guest boot evidence, executable and boot asset sizes, and a timestamped
ClusterIP request trace with successes and errors. A valid trial records a
successful Service request during an observed Ready surge and verifies
Service routing to a replacement Pod after the rollout.

Set `PGO_MICROVM_SHARED_CLASS` to a `microvm-shared` RuntimeClass template with
a group sized for the requested replica count plus one surge Pod. The fixture
stamps the disposable namespace UID, sets idle retention to zero between
trials, and adds the protected microVM node selector. At one replica it still
exercises two simultaneous Pod sandboxes during the surge. The benchmark
verifies the shared guest generation and boot ID persist through replacement.

### Shared guest density check

After collecting the matrix above, compare the six-role builds across
runtimes. Set the budget to the memory available to the agent and its
runtime after reserving room for the OS and other node services. For
example, with a 1,536 MiB budget on the 2 GiB fixture, run

```sh
python3 bench/spec15-density.py "$out" --replicas 3 --budget-mib 1536
```

The check requires the paired reports to pass, matching workloads and
kernel inputs, and zero rollout Service errors. It compares the combined
agent and runtime working set before subtracting any baseline. For both
cache states, shared mode must reduce median idle and loaded working set
at the multi-Pod count. Every sampled shared rollout must fit the stated
budget. The table reports the largest rollout sample across three trials.
Guest PSS is already represented in the host working set.

## Train the Dragonball launcher

Use the release workflow's native Linux AMD64 Alpine environment, Rust
1.97.1 and the matching llvm-tools component. The launcher has a different
LLVM version from the server. Keep its raw and indexed profiles separate.
`dev/microvm/build-vmm.sh` sets the same release defaults as the server
inside Kata's workspace. Use `codegen-units = 1` and `opt-level = "s"` for
both instrumentation and profile use. Retrain after changing either setting.
Use a fresh output directory with a stock server, stock shim and matching
guest assets. Supply the authorized shared RuntimeClass template for the
shared run.

```sh
RUSTFLAGS=-Cprofile-generate=/run LITEK8S_VMM_PROFILE=off \
  dev/microvm/build-vmm.sh "$out/litek8s-microvm-vmm"
```

LLVM writes `/run/default_%m.profraw` inside each launcher's jail.
Set `PGO_VMM_PROFILE_NAME` to the expanded basename for that instrumented
build. To find the basename, run the instrumented launcher's `--version`
in a disposable build container with an empty, writable `/run`. Discard that
probe profile. The example below uses the signature from the December 27
build. A different module signature requires a new basename. The trainer holds
the file open across VM cleanup and verifies a zero wait status for every
generation before copying counters. A missing or empty profile fails the run.

```sh
export PGO_VMM_PROFILE_NAME=default_8940069246688611142_0.profraw
bench/pgo-run.sh run "$out" stock microvm vmm-dedicated
bench/pgo-run.sh run "$out" stock microvm-shared vmm-shared
unset PGO_VMM_PROFILE_NAME
target=x86_64-unknown-linux-musl
llvm="$(rustc --print sysroot)/lib/rustlib/$target/bin/llvm-profdata"
profile="pgo/litek8s-microvm-vmm-$target.profdata"
"$llvm" merge -o "$profile" "$out"/vmm-raw/*.profraw
"$llvm" show --counts "$profile"
CARGO_TARGET_DIR=/work/target/dragonball dev/microvm/build-vmm.sh target/litek8s-microvm-vmm
```

Use `LITEK8S_VMM_PROFILE=off` to build the baseline. Keep the host,
guest and workload fixed, and alternate the launcher between paired runs.
[AMD64 VMM qualification](results/2026-12-27-cgu-pgo/README.md#dragonball-launcher)
and [earlier paired measurements](results/2026-12-15-standalone-pgo/vmm.md)
