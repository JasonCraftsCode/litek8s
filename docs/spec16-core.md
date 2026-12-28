# Spec 16 · ARM64 core measurements

On the final ARM64 source, the new link order reduced idle leader PSS by **4.97 MiB** after six bursts. In the longer comparison, both builds averaged 1,260 µs of CPU per write. The final build still exceeded the proposed 30 MiB ceiling in 102 of 119 pauses.

The [summary](../bench/results/2026-12-26-core-arm64/summary.json) links each trial to the release pair by SHA-256. The [control-plane changes](spec16-arm64.md#retained-control-plane-memory) to watch history and the Raft index are in every build. The control and layout rows use identical object files and differ only in link order. The final server also includes the listener, gateway, routing and CRD fixes. The monitor is identical throughout. In two runs per layout on Apple silicon, the earlier source saved an average of 6.17 MiB of idle leader PSS. Executable pages accounted for 6.14 MiB of the difference. CPU per write fell from 921 to 878 µs.

## Resident pages and CPU

Three native Ubuntu ARM64 guests under HVF each have one vCPU, 512 MiB, two 8 GiB disks and no swap. Four writers each issue 40 updates/s for 30 seconds across 128 ConfigMaps. Each burst also starts a Pod in another namespace, checks the latest values, then cleans up. Rest windows last 20 seconds, with 90 seconds at the end. Each six-burst run requires 28,800 writes. Each 120-burst run requires 576,000 writes and at least two hours.

PSS counts the server with its embedded agent once. The executable column counts only executable mappings matching the running file's device and inode. Anonymous PSS and executable PSS leave other file mappings outside those two columns. Idle values are medians over the last window, with CPU as a percentage of one core. Active CPU sums all three servers and monitor cgroups. p99 is the median of the burst p99 API read latencies. The full report includes follower costs and sampled major faults.

| Run | Leader MiB | Code MiB | Anonymous MiB | Idle CPU | µs/write | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [control](../bench/results/2026-12-26-core-arm64/control.json.gz) | 33.61 | 20.52 | 10.03 | 0.14% | 928 | 3.28 |
| [control-repeat](../bench/results/2026-12-26-core-arm64/control-repeat.json.gz) | 33.73 | 20.47 | 10.15 | 0.20% | 914 | 2.64 |
| [layout](../bench/results/2026-12-26-core-arm64/layout.json.gz) | 27.65 | 14.45 | 10.09 | 0.18% | 873 | 2.81 |
| [layout-repeat](../bench/results/2026-12-26-core-arm64/layout-repeat.json.gz) | 27.36 | 14.26 | 10.04 | 0.15% | 884 | 3.07 |
| [final-profile](../bench/results/2026-12-26-core-arm64/final-profile.json.gz) | 35.21 | 22.04 | 10.02 | 0.30% | 1014 | 4.38 |
| [final](../bench/results/2026-12-26-core-arm64/final.json.gz) | 30.24 | 16.79 | 10.29 | 0.17% | 885 | 3.37 |
| [soak](../bench/results/2026-12-26-core-arm64/soak.json.gz) | 31.96 | 15.24 | 14.18 | 0.54% | 1260 | 4.98 |
| [final-soak](../bench/results/2026-12-26-core-arm64/final-soak.json.gz) | 30.60 | 14.25 | 14.04 | 0.59% | 1260 | 5.11 |

The final source was built with the previous order (`final-profile`) and the new order (`final`). After 28,800 writes, the new order reduced executable PSS by 5.25 MiB. Anonymous memory rose by 0.27 MiB and total idle leader PSS fell by 4.97 MiB. CPU per write across all three voters fell from 1,014 to 885 µs in this single pair of runs.

The long comparison includes the link order and the functional changes. Each build ran for about 2 hours 15 minutes. Across all 119 pauses of 20 seconds, median leader PSS was **34.02 MiB** on the control and **30.80 MiB** on the final build. They exceeded 30 MiB in 118 and 102 pauses respectively. The control's executable residency fell from 19.83 MiB to 14.54 MiB after burst 77. File-backed pages can be reclaimed, so the final window alone can understate how much code was resident during the trial. Each build completed 576,000 writes. The median burst p99 read latency rose from 4.98 to 5.11 ms. The two runs overlapped on the same host, so compare their CPU results with each other.

In the final long trial the leader's anonymous PSS grew by 3.45 MiB and executable PSS fell by 0.80 MiB between the median rests after bursts 6–8 and 117–119. The final idle leader was 0.60 MiB above the proposed 30 MiB core ceiling. The 20 MiB goal remains open. Initial attempts with missed writes and a pilot affected by page reclaim were excluded. External applications, test clients, registries, etcd, the gateway and secret stores are excluded from all litek8s process totals.

## Feature trials

Rows include the server or worker plus the litek8s monitors present in that window. Monitor-only rows count just the specified processes. CPU below the resolution of the tick counters can appear as zero. These are different workloads, so their costs cannot be added.

| Workload | Median MiB | CPU | Seconds |
| --- | ---: | ---: | ---: |
| [Two tenants under pressure](../bench/results/2026-12-26-core-arm64/tenants.json.gz) | 30.73 | 0.226% | 83.9 |
| [Healthy revisions and neighbor](../bench/results/2026-12-26-core-arm64/mixed.json.gz) | 28.55 | 0.342% | 90.6 |
| [Rollback under traffic](../bench/results/2026-12-26-core-arm64/mixed.json.gz) | 29.93 | 0.371% | 180.6 |
| [Ordinary Job, idle](../bench/results/2026-12-26-core-arm64/gateway.json.gz) | 29.49 | 0.033% | 60.7 |
| [Guarded Job, idle](../bench/results/2026-12-26-core-arm64/gateway.json.gz) | 32.71 | 0.066% | 60.9 |
| [Gateway requests and revocation](../bench/results/2026-12-26-core-arm64/gateway.json.gz) | 34.92 | 0.195% | 10.3 |
| [Four containers after re-upgrade](../bench/results/2026-12-26-core-arm64/switch.json.gz) | 24.14 | 0.050% | 20.0 |
| [Three standalone monitors only](../bench/results/2026-12-26-core-arm64/monitors.json.gz) | 0.69 | 0.000% | 15.1 |
| [Relay trial, server](../bench/results/2026-12-26-core-arm64/relay.json.gz) | 32.86 | 0.107% | 65.6 |
| [Fixed hubs, server](../bench/results/2026-12-26-core-arm64/hub.json.gz) | 32.80 | 0.191% | 68.0 |

**Pressure and rollout.** Two namespaces used distinct claims with the same name. Each reader was denied the other claim before, during and after pressure. Egress policies blocked cross-namespace traffic. The steady Pod passed 168 HTTP checks without restarting. The BestEffort Pod was evicted after 13.8 s. Memory, PID and disk conditions cleared by 83.9 s. The test constrained the service cgroup and a dedicated tmpfs. It did not exhaust the whole machine. In a separate trial, an application using the 30 s default recovered after rollback. The 45 s application reported insufficient traffic. An uninstrumented neighbor kept serving requests.

**Trusted Jobs.** The shared route used Agentgateway 1.8.1, synthetic HTTP, MCP and chat providers, an attempt-bound token and a permissive NetworkPolicy. Tests checked denial of a second identity, rate limiting, provider-side socket closure after client cancellation, no direct access during gateway loss, a rotated upstream credential, withdrawal on an open connection and sandbox cleanup. A [separate fixed proxy test](../bench/results/2026-12-26-core-arm64/restricted.json.gz) closed the revoked upstream in 0.22 s. Its short window cannot resolve steady CPU. These results do not establish exactly-once effects, persistent external budgets or isolation of untrusted VM traffic.

**Recovery and upgrades.** After fencing the source, [site recovery](../bench/results/2026-12-26-core-arm64/site.json.gz) took 4.42 s to commit a new write on the replacement. The test restored encrypted etcd data, identity, a Secret, two PVCs and an offline SQLite ledger. It rejected a missing volume, a missing policy and a wrong key. Four containers retained their original monitors over upgrade, rollback and re-upgrade. Separately, the three-build monitor test checked adoption, rotation, attach, resize, previous logs, exit, OOM, death and cleanup.

**WireGuard.** Four nodes carried bidirectional HTTP traffic. Switching to a standby hub took 22.5 s, including fresh probes. With both hubs unavailable the spokes withdrew the prefix despite a working direct link. Removing the role labels restored direct routing. Stages sample PSS at each transition and CPU between samples. The longest gap was 23.5 s in the relay test and 27.4 s in the hub test, which includes intentional withdrawal.

## Compatibility and shutdown

The macOS ARM64 default Rust suite passed 1,634 tests with five pre-existing ignored tests. A separate run accepted all 32 Kyverno and Prometheus CRDs. Linux ARM64 passed 101 targeted tests, including the same CRD check and all 11 HA tests. A regression test held a TLS connection open through shutdown. The stopped member previously kept that connection open, which let peers continue sending requests to a stopped Raft core. The listener now owns its peer sessions. Three further Linux leader-kill and partition runs passed the linearizability check.

**132 of 133 default cases passed.** The `helm_kps` install reached readiness with kube-prometheus-stack 96.11.0. During Helm 4.3.0 uninstall, the operator exited while Alertmanager and Prometheus still had its `monitoring.coreos.com/status-cleanup` finalizer. Helm timed out. In a separate clean guest we deleted the two release resources first with the command below. The operator cleared both finalizers, then `helm uninstall kps --wait` and namespace deletion succeeded. The original case remains a failure.

```sh
kubectl -n compat-helm-kps delete alertmanagers.monitoring.coreos.com,prometheuses.monitoring.coreos.com -l release=kps --wait --timeout=90s
```

## Build and replay

All builds used Rust 1.100.1, LLVM 23.1.5, native Linux musl and the existing ARM64 server profile. LLVM warned about changed control flow in some functions. The [link procedure](../bench/PGO.md#function-ordering) leaves compiler weights intact. It uses 291 additional function names from a separate instrumented workload. Changes to a profile or target require separate measurements. The earlier [Fedora results](spec16-amd64.md) apply to watch history and the Raft index.

Use [the fixture instructions](spec16-qualification.md#repeating-a-trial). Supply a new absolute work directory and output path for each invocation. For `switch`, set `PREVIOUS_PAIR` to the control. For `monitors`, use the original ARM64 release as `PREVIOUS_PAIR` and the control as `INTERMEDIATE_PAIR`. Run `compat/run.sh` with the disposable kubeconfig selected separately on a four-vCPU, 12 GiB guest. [Compatibility results](../bench/results/2026-12-26-core-arm64/compatibility.json) cover the full L0–L4 corpus, a 0.2.28 client and recovery checks. The server uses the declared schema size to estimate CEL comparison costs, preserving the rule budget. This corrects a rejected PrometheusAgent rule.

```sh
export LITEK8S_RELEASE=1 CARGO_PROFILE_RELEASE_STRIP=symbols
dev/cargo build --release --locked --bin litek8s
SPEC16_BURSTS=120 bench/spec16-native.sh paced "$PAIR" "$OUT.json.gz"
python3 bench/spec16-core.py paced "$OUT.json.gz" --bursts 120
bench/spec16-native.sh "$GROUP" "$PAIR" "$NEW_OUT.json"
python3 bench/spec16-core.py "$GROUP" "$NEW_OUT.json"
python3 bench/spec16-core.py suite bench/results/2026-12-26-core-arm64
```

Use six bursts for the short comparisons. The other groups are `tenants`, `mixed`, `site`, `monitors`, `switch`, `gateway`, `restricted`, `relay` and `hub`. Disable the workload order with `LITEK8S_PGO_ORDER=profile` and rebuild. For a topology rollback remove spoke labels before hub labels. Drain routed Jobs before removing gateway approval and restarting the single server without its gateway configuration.
