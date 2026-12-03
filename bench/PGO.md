# Kubernetes profile-guided optimization benchmark

Compare the current `opt-level=3` release with an equally configured PGO
release. Both binaries serve as a worker, a single control plane with a
local node, and the elected leader of a three-node control plane.

## Repeat the experiment

On a Linux build host, use one revision and Rust toolchain for all three
builds. Install that toolchain's `llvm-tools-preview` component and Python 3. The commands
below assume the build and VM tooling share a host. On macOS, build on a
matching Linux host and copy the binaries to the VM host and the resulting
`raw/` directory back for the optimize step.

```sh
export BENCH_WORK="$(mktemp -d)"
out="$BENCH_WORK/pgo"
rustup component add llvm-tools-preview
bench/pgo-build.sh stock "$out"
bench/pgo-build.sh train "$out"
bench/pgo-run.sh up
bench/pgo-run.sh run "$out" warm leader warm-images
bench/pgo-run.sh train "$out" training
bench/pgo-build.sh optimize "$out"
bench/pgo-run.sh compare "$out" trial
python3 bench/pgo-report.py "$out" trial
bench/pgo-run.sh down
```

The VM runner uses [vm.sh](vm.sh), three disposable Ubuntu Linux guests
(2 vCPUs / 2 GiB each), a private LAN, and a pinned version of kubectl. Use a
dedicated scratch directory. Outputs and raw profiles stay there after
`down`. Each case needs a new tag. Start with a fresh output directory after
a code, target, toolchain, or flag change. `PGO_TARGET` can select a Linux
target matching the guests. For release decisions, use the same target and
linker settings as the shipped build, for example the native Alpine musl
toolchain used by [release.yml](../.github/workflows/release.yml).

## What runs

The warm pass caches a BusyBox image on each node. Every case starts with
fresh data directories and retains the image cache. The runner checks that
Pod network namespaces drain and removes old Pod network interfaces so a
change in a VM's Pod CIDR cannot carry stale routes into the next case.

Training runs in worker, single, leader order.

1. **Worker.** A standalone `litek8s agent` runs all the test Pods. The
   separate API server runs stock with `--no-node` throughout.
2. **Single.** One API server runs WAL storage, the built-in crun node, and
   default networking and controllers.
3. **Leader.** Three Raft voters each have a local node. The initial,
   confirmed leader runs the training build and both followers run stock.
   All three use the same binary in a comparison case.

Guests keep one copy of each binary. The runner checks disk headroom and
rejects a measured case if Kubernetes records a registry image pull.

The workload deploys a replicated HTTP app, verifies traffic to each Pod
through ClusterIP and DNS, rolls the app template to v2 with traffic flowing,
scales it up, and deletes one Pod to check endpoint recovery. It samples
Pod LIST latency on the single server and leader over a reused
client-certificate TLS connection. On Kubernetes v1.37 and later, training
also verifies a stable MutatingAdmissionPolicy annotation on the Deployment
and resizes the running web containers' CPU resources. The training reports
record the policy and Pods exercised. In HA
comparison runs it also kills the confirmed leader, verifies that a write
acknowledged before the kill survives and a watch resumes from the prior
resource version, restarts the original server, and checks the Service
still answers. Scope is Kubernetes
core, with manual scaling, the default controllers, and no external plugins.

The training build handles SIGTERM so it can return normally and write
LLVM counters. The runner saves the measured process's profile by systemd
MainPID. The build merges raw files per role. It then scales the aggregate
counter totals to approximately 3:2:1 for worker, single, and leader,
respectively, using integer LLVM merge weights. This gives the worker the
largest share even when Raft generates more activity per run. The resulting
single profile guides one optimized binary.

The two normal release binaries are compared in alternating order, with
three trials per binary per topology. PSS is for the worker agent or for
the API server with its in-process agent. The report shows a reading after
eight ready seconds, the sampled peak during the workload, and the final
reading before failover. It checks the observed worker < single < leader
ordering for both idle and peak memory. The profile weights steer compiler
decisions. Resident memory depends on the paths and allocations each role uses.
Use the file-backed and anonymous breakdown to distinguish code residency
from allocations. The Service probe counts errors throughout the workload.
Compare rollout, recovery, and tail latency alongside memory before deciding
whether to enable PGO in a release.
