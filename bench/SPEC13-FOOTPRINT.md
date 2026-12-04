# Spec 13 small-host footprint

[Spec 13](../docs/specs/13-kubernetes-1.37-conformance.md#resource-budget-on-small-linux-hosts) qualifies the bundled Linux/crun stack at 512 MiB on both 1 and 2 vCPUs. Run this fixture on an otherwise quiet amd64 Linux/KVM host for the release baseline. An Apple silicon macOS/HVF host can run arm64 trials. Compare results within the same host and architecture.

## Inputs and commands

Use the accepted pre-Spec 13 revision and a Linux release executable built for the guest architecture with the release toolchain, target and flags. Record the build command, toolchain and linker versions, target, optimization settings and any profile data in `build-info.txt`. Keep the fixed baseline revision and executable for later comparisons. The runner checks the staged executable's SHA-256 inside the guest. Pass the actual source revision used to build it.

Supply `BENCH_IMAGE_SHA256` for the exact Ubuntu 24.04 server cloud image used by [vm.sh](vm.sh). To reproduce the run after the upstream image changes, keep a copy of that image at `BENCH_WORK/images/ubuntu-24.04-server-cloudimg-<arch>.img`. Supply a checksum-verified Linux `kubectl` executable for the guest. Match the client across a pair and record its version. The guest installs Ubuntu's `crun` and `iptables` if needed. The comparison checks the recorded OS, kernel, runtime and package versions across all six trials.

```sh
export BENCH_WORK=/absolute/scratch/spec13-vm-cache
export BENCH_VM_ARCH=amd64
export BENCH_IMAGE_SHA256=<pinned-cloud-image-sha256>
export SPEC13_KUBECTL=/absolute/artifacts/kubectl-linux-amd64
base=/absolute/artifacts/litek8s-base
base_rev=<full-pre-spec-13-revision>
build_info=/absolute/artifacts/build-info.txt

# Collect the first headroom observations with a positive discovery floor.
export SPEC13_MEM_FLOOR_MIB=1
bench/spec13-footprint.sh run 1 results/discovery-1cpu "$base" "$base_rev" "$build_info"
bench/spec13-footprint.sh run 2 results/discovery-2cpu "$base" "$base_rev" "$build_info"

# Record and use the measured baseline floor for each shape.
SPEC13_MEM_FLOOR_MIB="$floor_1cpu" bench/spec13-footprint.sh pair 1 \
  results/base-base-1cpu "$base" "$base_rev" "$base" "$base_rev" "$build_info"
SPEC13_MEM_FLOOR_MIB="$floor_2cpu" bench/spec13-footprint.sh pair 2 \
  results/base-base-2cpu "$base" "$base_rev" "$base" "$base_rev" "$build_info"

# Reuse the fixed baseline artifact, per-shape floor and trial settings.
SPEC13_MEM_FLOOR_MIB="$floor_1cpu" bench/spec13-footprint.sh pair 1 \
  results/base-head-1cpu "$base" "$base_rev" "$head" "$head_rev" "$build_info"
```

Create the parent results directory first. Each output directory must be new. Set `floor_1cpu` and `floor_2cpu` to recorded whole-MiB floors below the observed baseline minima with enough margin for measured run-to-run variation. The discovery floor collects observations. The recorded per-shape floor is used for the base-against-base and subsequent comparisons. Repeat the last command with 2 vCPUs and `floor_2cpu` when qualifying the second shape. A pair runs three sequential trials per lane in base/head, head/base, base/head order. Run each pair on a quiet host with a free SSH port. The default is 22453. If needed set `SPEC13_SSH_PORT` before invoking the runner.

Each trial gets a fresh 8 GiB OS disk and a separate 8 GiB virtio data disk formatted as ext4 and mounted at `/var/lib/litek8s`. The WAL, crun image store, and provisioned local volume must all be on that disk. Set `BENCH_DISK=12G` to repeat the previous layout or `BENCH_DATA_DISK=4G` for a smaller data disk trial. The mounted filesystem and the service unit survive the deliberate `systemctl restart` in every cycle. The harness tears down the VM and its two disks after collecting evidence. The shared cache retains the pinned OS image. The guest has no swap and uses the default bundled controllers, policy, networking, StorageClass and observability. The first cycle starts with a cold crun image cache and subsequent cycles reuse it. All Pods use the same pinned BusyBox image. The disk cache mode defaults to `none`.

## Workload and gates

The runner times initial and restart readiness from systemd's monotonic service start timestamp. Idle measurement uses a 10-second settle and a 120-second window with a Node watch. Set `SPEC13_IDLE_SECS` to adjust the window. The guest then runs two lifecycle cycles by default. Set `SPEC13_CYCLES` to repeat more times with fresh claims in the same cluster.

1. Create a web Deployment, ClusterIP Service, client Pod and a claim which selects the default local StorageClass. Wait for the web Pod and current endpoint. Confirm that the bundled provisioner bound the claim on the attached filesystem.
2. Write and sync a cycle-specific HTTP payload once. Read the SHA-256 inside the Pod and directly on the mounted guest disk. From the client Pod, check the DNS answer against the ClusterIP and verify the payload through both ClusterIP and the Service DNS name.
3. Delete the web Pod, wait for a new Ready UID and matching endpoint, then repeat the checksum and Service/DNS checks. Restart the litek8s systemd service, check API readiness and the same Ready Node, then repeat the claim, checksum and Service/DNS checks. Delete the namespace and wait for volume reclamation.

Sample `/proc` and cgroup v2 about once a second from before startup through the last cleanup. Every trial fails if sampled `MemAvailable` reaches or falls below the configured floor, the guest or observed cgroups show any OOM kills, swap is active, or median idle orchestrator PSS exceeds 65 MiB. API/Node polls during convergence and at the probe checkpoints must succeed within their timeouts. The runner replays Node watch events across the workload on either side of every deliberate restart to check readiness between polls. A brief connection refusal or HTTP 503 during a deliberate service start or restart is recorded with startup evidence. Service/DNS probes run in the Ready windows before and after replacement and restart. Replacement intentionally removes the only endpoint, and a single-server restart briefly interrupts the API and DNS. The report measures recovery time for those planned transitions.

## Evidence and comparisons

- `result.json` contains the gates, minimum sampled headroom, idle and peak PSS and cgroup memory, idle CPU as a percentage of one core, startup and restart latencies, cold and warm deployment times, replacement time, and local Pod LIST and Service HTTP p99. Service HTTP latency includes `kubectl exec` and DNS. Local API latency includes the setup of a new authenticated HTTPS connection over loopback. Use the [Spec 12 API and Pod fixtures](PGO.md#what-runs) for sustained API throughput and feature-specific latency measurements.
- `samples.jsonl` and `idle-boundaries.jsonl` retain process PSS, guest memory/OOM counters and relevant cgroup memory, CPU and `memory.events`. Orchestrator PSS includes the systemd service processes and crun shims. The runtime parent cgroup includes shims and workload containers. Idle service CPU uses the service's cumulative cgroup counter. Whole-guest CPU includes OS activity and measurement overhead. Sampled peak PSS and minimum headroom have the resolution of the sampling interval.
- `readiness.jsonl`, `probes.jsonl`, `checksums.jsonl`, `storage.jsonl`, the deployed manifests, and the service and kernel journals retain the validation record. If a functional check fails, the runner returns nonzero and saves the available guest evidence and logs. Guest and host profiles, `build-info.txt`, binary and input hashes, and per-trial host load give context for reproducing the result.
- `comparison.md` reports the median and range for each lane and the median and range of the three matched deltas. Regenerate it with `python3 bench/spec13-footprint-report.py RESULTS`. Use the base-against-base spread for each shape to judge repeatable changes against the fixed baseline. Track progress toward 0.01% idle CPU using matched service cgroup measurements. Evaluate repeatable footprint or latency regressions with the [Spec 12 resource gates](../docs/specs/12-kubernetes-workflow-coverage.md#validation-and-resource-gates).

## Repeat the historical 1 GiB workload

Use the same amd64/KVM host, pinned boot image and equivalent release binaries for the 2-vCPU, 1-GiB historical comparison. [bench/run.sh](run.sh) runs the idle, warm start and five-nginx phases with normal bundled settings. Its memory JSON includes `system.mem_available_kib`. Use a dedicated `BENCH_WORK`, keep the boot image and settings matched, and run these lanes sequentially.

```bash
for round in 1 2 3; do
  if [ "$round" = 2 ]; then lanes=(head base); else lanes=(base head); fi
  for lane in "${lanes[@]}"; do
    if [ "$lane" = base ]; then binary=$base; revision=$base_rev; else binary=$head; revision=$head_rev; fi
    out="results/1g-$lane/r$round-on"
    BENCH_VM_ARCH=amd64 LITEK8S_ARCH=amd64 VM_MEM=1024 VM_CPUS=2 BENCH_DISK=12G BENCH_DATA_DISK=none \
      KUBE_PROBE_URL=http://127.0.0.1:6443 \
      IDLE_SECS=300 SETTLE_SECS=60 TTR_RUNS=5 BENCH_HOST_kubecrun= KEEP_VMS= KUBE_ARGS= \
      OUT="$out" LITEK8S_BIN="$binary" bench/run.sh kube-crun
    printf '%s\n' "$revision" >"$out/revision.txt"
    shasum -a 256 "$binary" >"$out/binary-sha256.txt"
  done
done
for lane in base head; do
  python3 bench/results/2026-10-21-footprint-x86-kvm/summarize.py "results/1g-$lane"
done
```

Set both lanes to the same baseline artifact first to establish repeatability. Keep the raw data for paired analysis. This historical workload uses a fresh guest OS disk and the original benchmark's `nginx:alpine` image selection. Report drift from the published 23.2 MiB idle PSS, 33.5 MiB with five nginx Pods and 631 MiB loaded `MemAvailable` separately from the Spec 13 fixed-baseline comparison. [Historical method and raw results](RESULTS.md#footprint-of-the-v021-release-2026-10-21-x86_64kvm)

## Offline fixture checks

```sh
python3 bench/test-spec13-footprint.py
shellcheck bench/spec13-footprint.sh bench/node/spec13-footprint-guest.sh bench/vm.sh
```
